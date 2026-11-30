use super::{Checkpoint, Contents, PREFIX, archive, checked_entry_number, snapshot};
use malak_fs::{Directory, check_acl};
use nix::{fcntl::OFlag, unistd::geteuid};
use std::{
    collections::BTreeMap, fs::Metadata, io, io::Read, os::unix::fs::MetadataExt, path::Path,
};

/// A complete, read-only journal snapshot with no custody of the board state.
///
/// Inspection never locks, creates, syncs or changes a file. Concurrent writers
/// are not blocked. Changed metadata, a torn tail or a decode failure is an
/// error, not evidence of an empty journal. Even a successful snapshot can be
/// stale by the time it returns; it grants no authority to write or recover.
pub struct ReadOnlyJournal(Contents);

impl ReadOnlyJournal {
    /// Read an existing private state directory without acquiring its lock.
    pub fn inspect(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::inspect_with(path.as_ref(), || {})
    }

    fn inspect_with(path: &Path, captured: impl FnOnce()) -> io::Result<Self> {
        let directory = Directory::open(path)?;
        let before = directory.file().metadata()?;
        private(&before)?;
        check_acl(directory.file(), true)?;
        let names = inventory(&directory)?;
        if names.contains_key(snapshot::PENDING) {
            return Err(changed());
        }
        captured();
        let files = names
            .keys()
            .filter(|name| name.as_bytes().starts_with(PREFIX.as_bytes()))
            .map(|name| checked_entry_number(name.as_bytes()))
            .collect::<io::Result<Vec<_>>>()?;
        let contents = Contents::read(files, |name| {
            let mut file = directory.open_file(name, OFlag::O_RDONLY)?;
            let metadata = file.metadata()?;
            private(&metadata)?;
            check_acl(&file, true)?;
            if names.get(name) != Some(&Stamp::of(&metadata)) {
                return Err(changed());
            }
            let mut bytes = Vec::new();
            // Bound the read to the captured length, even if a writer appends.
            (&mut file)
                .take(metadata.len().saturating_add(1))
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 != metadata.len()
                || Stamp::of(&file.metadata()?) != Stamp::of(&metadata)
            {
                return Err(changed());
            }
            Ok(bytes)
        })?;
        if contents.loaded.tail.is_some()
            || names != inventory(&directory)?
            || Stamp::of(&before) != Stamp::of(&directory.file().metadata()?)
            || Stamp::of(&before) != Stamp::of(&Directory::open(path)?.file().metadata()?)
        {
            return Err(changed());
        }
        Ok(Self(contents))
    }

    /// Visit the complete journal, including its decoded replay archive.
    pub fn accepted_entries(&self) -> io::Result<impl Iterator<Item = (Checkpoint, &[u8])>> {
        let archived = self
            .0
            .snapshot
            .as_ref()
            .map(|snapshot| archive::decode(snapshot.checkpoint, snapshot.payload()))
            .transpose()?
            .unwrap_or_default();
        Ok(archived.into_iter().chain(
            self.0
                .entries
                .iter()
                .map(|(at, bytes)| (*at, bytes.as_slice())),
        ))
    }
}

#[derive(Eq, PartialEq)]
struct Stamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    mode: u32,
    uid: u32,
    links: u64,
}

impl Stamp {
    fn of(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            mode: meta.mode(),
            uid: meta.uid(),
            links: meta.nlink(),
        }
    }
}

fn private(meta: &Metadata) -> io::Result<()> {
    if meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "journal state is not private",
        ));
    }
    Ok(())
}

fn inventory(directory: &Directory) -> io::Result<BTreeMap<String, Stamp>> {
    let mut files = BTreeMap::new();
    for entry in directory.entries()?.iter() {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name == snapshot::FILE.as_bytes()
            || name == snapshot::PENDING.as_bytes()
            || name.starts_with(PREFIX.as_bytes())
        {
            if name.starts_with(PREFIX.as_bytes()) {
                checked_entry_number(name)?;
            }
            let name = std::str::from_utf8(name).map_err(|_| changed())?;
            let file = directory.open_file(name, OFlag::O_RDONLY)?;
            let metadata = file.metadata()?;
            private(&metadata)?;
            check_acl(&file, true)?;
            files.insert(name.to_owned(), Stamp::of(&metadata));
        }
    }
    Ok(files)
}

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "journal snapshot is incomplete or changed during inspection",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Save, StateFolder};
    use malak_testkit::unix_socket::SocketDir;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn concurrent_start_acquires_custody_while_inspection_is_paused() {
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        let mut journal = StateFolder::acquire(&state)
            .unwrap()
            .inspect()
            .unwrap()
            .activate()
            .unwrap();
        journal.append(b"first", Save::OnDisk).unwrap();
        drop(journal);
        let (captured, ready) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();

        std::thread::scope(|scope| {
            let inspect_state = &state;
            let inspection = scope.spawn(move || {
                ReadOnlyJournal::inspect_with(inspect_state, || {
                    captured.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(5)).unwrap();
                })
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            // Startup/recovery's nonblocking state lock succeeds while the
            // reader is still inside inspection, before we let it proceed.
            let mut writer = StateFolder::acquire_existing(&state)
                .unwrap()
                .inspect()
                .unwrap()
                .activate()
                .unwrap();
            writer.append(b"second", Save::OnDisk).unwrap();
            resume.send(()).unwrap();
            assert!(inspection.join().unwrap().is_err());
        });
    }

    #[test]
    fn an_existing_writer_does_not_prevent_read_only_inspection() {
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        let mut writer = StateFolder::acquire(&state)
            .unwrap()
            .inspect()
            .unwrap()
            .activate()
            .unwrap();
        writer.append(b"first", Save::OnDisk).unwrap();

        let snapshot = ReadOnlyJournal::inspect(&state).unwrap();

        assert_eq!(snapshot.accepted_entries().unwrap().count(), 1);
        writer.append(b"second", Save::OnDisk).unwrap();
    }
}
