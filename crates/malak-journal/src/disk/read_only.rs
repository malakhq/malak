use super::{Checkpoint, Contents, PREFIX, archive, checked_entry_number, snapshot};
use malak_fs::{Directory, check_acl};
use nix::{fcntl::OFlag, unistd::geteuid};
use std::{
    collections::BTreeMap, fs::Metadata, io, io::Read, num::NonZeroUsize,
    os::unix::fs::MetadataExt, path::Path, time::Duration,
};

/// A complete, read-only journal snapshot with no custody of the board state.
///
/// Inspection never locks, creates, syncs or changes a file. Concurrent writers
/// are not blocked. Changed metadata returns `WouldBlock`; a torn tail or a
/// decode failure is invalid data, not evidence of an empty journal. Even a
/// successful snapshot can be stale by the time it returns; it grants no
/// authority to write or recover.
pub struct ReadOnlyJournal(Contents);

impl ReadOnlyJournal {
    /// Read an existing private state directory without acquiring its lock.
    pub fn inspect(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::inspect_with(path.as_ref(), || {})
    }

    /// Retry changed snapshots, keeping incomplete or invalid data an error.
    ///
    /// `attempts` includes the first read. No lock is acquired between reads.
    pub fn inspect_with_retry(
        path: impl AsRef<Path>,
        attempts: NonZeroUsize,
        delay: Duration,
    ) -> io::Result<Self> {
        retry(
            || Self::inspect(path.as_ref()),
            attempts,
            || std::thread::sleep(delay),
        )
    }

    fn inspect_with(path: &Path, captured: impl FnOnce()) -> io::Result<Self> {
        let directory = Directory::open(path)?;
        let before = directory.file().metadata()?;
        private(&before)?;
        check_acl(directory.file(), true)?;
        let names = inventory(&directory)?;
        if names.contains_key(snapshot::PENDING) {
            return Err(incomplete());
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
        if contents.loaded.tail.is_some() {
            return Err(incomplete());
        }
        if names != inventory(&directory)?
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

fn retry(
    mut inspect: impl FnMut() -> io::Result<ReadOnlyJournal>,
    attempts: NonZeroUsize,
    mut pause: impl FnMut(),
) -> io::Result<ReadOnlyJournal> {
    for attempt in 1..=attempts.get() {
        match inspect() {
            Ok(journal) => return Ok(journal),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if attempt == attempts.get() {
                    let unit = if attempt == 1 { "attempt" } else { "attempts" };
                    return Err(io::Error::new(
                        error.kind(),
                        format!("{error} (after {attempt} {unit})"),
                    ));
                }
                pause();
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("at least one inspection attempt")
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
            let name = std::str::from_utf8(name).map_err(|_| incomplete())?;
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
        io::ErrorKind::WouldBlock,
        "journal snapshot changed during inspection",
    )
}

fn incomplete() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "journal snapshot is incomplete")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Save, StateFolder};
    use malak_testkit::unix_socket::SocketDir;
    use std::{sync::mpsc, time::Duration};

    fn writer(state: &Path) -> crate::Journal {
        StateFolder::acquire(state)
            .unwrap()
            .inspect()
            .unwrap()
            .activate()
            .unwrap()
    }

    #[test]
    fn a_stable_snapshot_returns_without_a_retry_delay() {
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        let mut writer = writer(&state);
        writer.append(b"first", Save::OnDisk).unwrap();
        let mut reads = 0;

        let snapshot = retry(
            || {
                reads += 1;
                ReadOnlyJournal::inspect(&state)
            },
            NonZeroUsize::new(5).unwrap(),
            || panic!("a successful read must not wait"),
        )
        .unwrap();

        assert_eq!(reads, 1);
        assert_eq!(snapshot.accepted_entries().unwrap().count(), 1);
    }

    #[test]
    fn retry_reads_a_fresh_snapshot_after_a_concurrent_append() {
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        let mut writer = writer(&state);
        writer.append(b"first", Save::OnDisk).unwrap();
        let mut reads = 0;

        let snapshot = retry(
            || {
                reads += 1;
                ReadOnlyJournal::inspect_with(&state, || {
                    if reads == 1 {
                        writer
                            .append(b"concurrent publication", Save::OnDisk)
                            .unwrap();
                    }
                })
            },
            NonZeroUsize::new(5).unwrap(),
            || {},
        )
        .unwrap();

        assert_eq!(reads, 2);
        assert_eq!(snapshot.accepted_entries().unwrap().count(), 2);
    }

    #[test]
    fn retry_stops_after_the_configured_number_of_changing_reads() {
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        let mut writer = writer(&state);
        writer.append(b"first", Save::OnDisk).unwrap();
        let mut reads = 0;
        let mut pauses = 0;

        let error = retry(
            || {
                reads += 1;
                ReadOnlyJournal::inspect_with(&state, || {
                    writer.append(b"another change", Save::OnDisk).unwrap();
                })
            },
            NonZeroUsize::new(3).unwrap(),
            || pauses += 1,
        )
        .err()
        .expect("a changing snapshot cannot be accepted");

        assert_eq!(reads, 3);
        assert_eq!(pauses, 2);
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(
            error.to_string(),
            "journal snapshot changed during inspection (after 3 attempts)"
        );
    }

    fn refuses_without_retry(state: &Path, kind: io::ErrorKind) {
        let mut reads = 0;
        let error = retry(
            || {
                reads += 1;
                ReadOnlyJournal::inspect(state)
            },
            NonZeroUsize::new(5).unwrap(),
            || panic!("a permanent error must not delay refusal"),
        )
        .err()
        .expect("invalid state cannot be accepted");
        assert_eq!(reads, 1);
        assert_eq!(error.kind(), kind);
    }

    #[test]
    fn a_truncated_journal_is_refused_on_the_first_read() {
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        let mut writer = writer(&state);
        writer.append(b"first", Save::OnDisk).unwrap();
        drop(writer);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(state.join(super::super::entry_name(1)))
            .unwrap();
        file.set_len(file.metadata().unwrap().len() - 1).unwrap();

        refuses_without_retry(&state, io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_torn_tail_is_refused_on_the_first_read() {
        use std::io::Write;
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        let mut writer = writer(&state);
        writer.append(b"first", Save::OnDisk).unwrap();
        drop(writer);
        std::fs::OpenOptions::new()
            .append(true)
            .open(state.join(super::super::entry_name(1)))
            .unwrap()
            .write_all(b"torn frame")
            .unwrap();

        refuses_without_retry(&state, io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_pending_snapshot_is_refused_on_the_first_read() {
        use std::os::unix::fs::OpenOptionsExt;
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        drop(writer(&state));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(state.join(snapshot::PENDING))
            .unwrap();

        refuses_without_retry(&state, io::ErrorKind::InvalidData);
    }

    #[test]
    fn an_invalid_snapshot_is_refused_on_the_first_read() {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let root = SocketDir::new().unwrap();
        let state = root.path().join("state");
        drop(writer(&state));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(state.join(snapshot::FILE))
            .unwrap()
            .write_all(b"invalid snapshot")
            .unwrap();

        refuses_without_retry(&state, io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_missing_state_is_refused_on_the_first_read() {
        let root = SocketDir::new().unwrap();

        refuses_without_retry(&root.path().join("absent"), io::ErrorKind::NotFound);
    }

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
