//! Session-bound, read-only owner identities with reusable private slots.

use crate::cli::{
    caller_policy::owner_reader::{Authority, ReaderScope},
    config::{self, Config, io_error},
    owner_commands::{self, Client},
    owner_credential, owner_for_board_quiet,
    participant::Session,
};
use malak::{Error, Grant, Outcome, ParticipantId};
use malak_core::HandoverFile;
use malak_fs::{Directory, check_user_permissions};
use malak_proto::encode_frame;
use nix::{fcntl::OFlag, unistd::geteuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) use crate::cli::caller_policy::owner_reader::CHANNELS;

#[cfg(test)]
use std::process::{Command, Stdio};

pub(in crate::cli) fn manages_file(name: &str) -> bool {
    let Some((slot, extension)) = name
        .strip_prefix("reader-")
        .and_then(|name| name.split_once('.'))
    else {
        return false;
    };
    slot.parse::<usize>()
        .is_ok_and(|number| number > 0 && number.to_string() == slot)
        && ["json", "tmp", "lock", "handover"].contains(&extension)
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::cli) struct Options {
    pub reader_name_prefix: String,
    pub reader_slots: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            reader_name_prefix: "owner-reader".into(),
            reader_slots: 4,
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<(), Error> {
        let name = format!("{}-{}", self.reader_name_prefix, self.reader_slots);
        if self.reader_slots == 0 || !valid_name(&self.reader_name_prefix) || !valid_name(&name) {
            return Err(Error::refused(
                "mailbox.reader_slots must be positive and reader_name_prefix must form names of 1–24 lowercase letters, digits and hyphens, starting with a letter, without double or trailing hyphens",
            ));
        }
        Ok(())
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 24
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.contains("--")
        && !name.ends_with('-')
}

#[derive(Deserialize, Serialize)]
struct Record {
    id: Option<String>,
    name: String,
    board_key: Vec<u8>,
    pid: u32,
    start_time: u64,
}

pub(in crate::cli) struct Reader {
    pub config: PathBuf,
    pub id: ParticipantId,
    handover: PathBuf,
    pid: u32,
    start_time: u64,
    board_key: Vec<u8>,
    owner: Mutex<Client>,
    refused: Mutex<Option<Error>>,
    released: AtomicBool,
    _lease: File,
    scope: ReaderScope,
}

impl Reader {
    pub fn acquire(config: &Path, authority: &Arc<Authority>) -> Result<Self, Error> {
        let result = Self::acquire_record(config, authority);
        authority.audit_open(config, result.as_ref().map(|_| ()))?;
        result
    }

    fn acquire_record(config: &Path, authority: &Arc<Authority>) -> Result<Self, Error> {
        let settings = Config::read(Some(config.to_owned()))?.board;
        settings.mailbox.validate()?;
        let uid = geteuid().as_raw();
        let state = config::owned_directory(&settings.state)?;
        let (mailbox, _) = state
            .child_or_create("mailbox".as_ref())
            .map_err(io_error)?;
        check_user_permissions(mailbox.file(), uid, true).map_err(io_error)?;
        let (directory, _) = mailbox
            .child_or_create("readers".as_ref())
            .map_err(io_error)?;
        check_user_permissions(directory.file(), uid, true).map_err(io_error)?;
        directory.file().lock().map_err(io_error)?;
        if occupied(&directory)? >= settings.mailbox.reader_slots {
            return Err(exhausted(settings.mailbox.reader_slots));
        }
        let (mut owner, _, _) = owner_for_board_quiet(&settings)?;
        let status = owner_commands::status(&mut owner, &[])?;
        let identity = malak_transport_unix::process_identity(std::process::id())
            .ok_or_else(|| Error::unavailable("cannot establish the mailbox process identity"))?;
        let board_key = owner_credential(&settings)?.board_key().to_vec();
        for slot in 1..=settings.mailbox.reader_slots {
            let stem = format!("reader-{slot}");
            let lease = directory
                .open_file(&format!("{stem}.lock"), OFlag::O_RDWR | OFlag::O_CREAT)
                .map_err(io_error)?;
            check_user_permissions(&lease, uid, true).map_err(io_error)?;
            match lease.try_lock() {
                Ok(()) => (),
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Error(error)) => return Err(io_error(error)),
            }
            let path = settings
                .state
                .join("mailbox/readers")
                .join(format!("{stem}.handover"));
            let mut record = match load(&directory, &stem)? {
                Some(record) => record,
                None => {
                    let name = format!("{}-{slot}", settings.mailbox.reader_name_prefix);
                    if people(&status)
                        .any(|person| person["name"] == name && person["revoked"] == false)
                    {
                        return Err(Error::refused(format!(
                            "owner reader name {name} is already in use and is not recorded as ours; set mailbox.reader_name_prefix to another prefix",
                        )));
                    }
                    if path.symlink_metadata().is_ok() {
                        return Err(Error::refused(
                            "owner reader handover exists without its registry record",
                        ));
                    }
                    let record = Record {
                        id: None,
                        name,
                        board_key: board_key.clone(),
                        pid: identity.pid,
                        start_time: identity.start_time,
                    };
                    save(&directory, &stem, &record)?;
                    record
                }
            };
            if record.board_key != board_key || !valid_name(&record.name) {
                return Err(Error::refused(
                    "owner reader registry does not match this board",
                ));
            }
            if record.id.is_none() {
                // A durable intent and its private handover identify an ENROL
                // committed before the previous mailbox could save the reply.
                if let Ok(handover) = HandoverFile::read(&path) {
                    let person =
                        people(&status).find(|person| person["id"] == handover.id().as_str());
                    if person.is_some_and(|person| {
                        person["name"] == record.name
                            && person["claim"]["session"]["pid"] == record.pid
                            && person["claim"]["session"]["start_time"] == record.start_time
                    }) && handover.board_key().as_slice() == record.board_key
                    {
                        record.id = Some(handover.id().to_string());
                        save(&directory, &stem, &record)?;
                    } else {
                        return Err(Error::refused(
                            "cannot reconcile the recorded owner reader enrollment",
                        ));
                    }
                } else if people(&status)
                    .any(|person| person["name"] == record.name && person["revoked"] == false)
                {
                    return Err(Error::refused(
                        "owner reader enrollment is pending without its private handover; reopen after the board settles",
                    ));
                }
            }
            record.pid = identity.pid;
            record.start_time = identity.start_time;
            save(&directory, &stem, &record)?;
            let scope = authority.scope(
                config,
                &settings.state.join("mailbox/readers"),
                &stem,
                &record.name,
            )?;
            let id = match &record.id {
                Some(id) => {
                    let person = people(&status)
                        .find(|person| {
                            person["id"] == *id
                                && person["name"] == record.name
                                && person["revoked"] == false
                        })
                        .ok_or_else(|| {
                            Error::refused(
                                "recorded owner reader is absent or revoked; review its registry",
                            )
                        })?;
                    let id: ParticipantId = id.parse()?;
                    if id.is_lead() {
                        return Err(Error::refused("an owner reader cannot be a lead identity"));
                    }
                    scope.check("grant", Some(&id), &grant())?;
                    owner.replace_grant(&id, &grant())?;
                    let handover_matches = HandoverFile::read(&path).is_ok_and(|handover| {
                        handover.id() == &id && handover.board_key().as_slice() == board_key
                    });
                    if !handover_matches
                        || person["claim"]["state"] != "bound"
                        || person["claim"]["session"]["pid"] != identity.pid
                        || person["claim"]["session"]["start_time"] != identity.start_time
                    {
                        scope.check("rekey", Some(&id), &grant())?;
                        rekey(
                            &mut owner,
                            &id,
                            person["fingerprint"].as_str().ok_or_else(|| {
                                Error::unavailable("owner reader has no key fingerprint")
                            })?,
                            &path,
                            identity.pid,
                        )?;
                    }
                    id
                }
                None => enrol(
                    &mut owner,
                    &scope,
                    config,
                    &record.name,
                    &path,
                    identity.pid,
                )?,
            };
            record.id = Some(id.to_string());
            record.pid = identity.pid;
            record.start_time = identity.start_time;
            save(&directory, &stem, &record)?;
            directory.file().unlock().map_err(io_error)?;
            return Ok(Self {
                config: config.to_owned(),
                id,
                handover: path,
                pid: identity.pid,
                start_time: identity.start_time,
                board_key,
                owner: Mutex::new(owner),
                refused: Mutex::new(None),
                released: AtomicBool::new(false),
                _lease: lease,
                scope,
            });
        }
        Err(exhausted(settings.mailbox.reader_slots))
    }

    pub fn open(&self) -> Result<Session, Error> {
        if self.released.load(Ordering::Acquire) {
            return Err(Error::refused("this mailbox's owner reader was released"));
        }
        let mut refused = self.refused.lock().unwrap();
        if let Some(error) = &*refused {
            return Err(error.clone());
        }
        let result = (|| {
            let handover = HandoverFile::read(&self.handover)?;
            if handover.id() != &self.id {
                return Err(Error::refused("owner reader handover changed identity"));
            }
            Config::read(Some(self.config.clone()))?
                .board
                .check_handover(&self.handover, &handover)?;
            Session::open_mailbox_reader(self.config.clone(), handover)
        })();
        if let Err(error) = &result
            && error.outcome() == Outcome::Refused
        {
            *refused = Some(Error::refused(format!(
                "owner reader refused; stopped retrying: {error}. Reopen the mailbox to repair its own reader seat"
            )));
            return Err(refused.as_ref().unwrap().clone());
        }
        result
    }

    pub fn release(&self) {
        if self.released.swap(true, Ordering::AcqRel) {
            return;
        }
        // Keep the slot locked until RELEASE completes. Never release a seat
        // an explicit owner action has already assigned to another process.
        let mut owner = self.owner.lock().unwrap();
        let owner = &mut *owner;
        let mut status = owner_commands::status(owner, &[("id", self.id.as_str())]);
        if status.is_err()
            && let Ok(settings) = Config::read(Some(self.config.clone()))
            && owner_credential(&settings.board)
                .is_ok_and(|credential| credential.board_key().as_slice() == self.board_key)
            && let Ok((fresh, _, _)) = owner_for_board_quiet(&settings.board)
        {
            *owner = fresh;
            status = owner_commands::status(owner, &[("id", self.id.as_str())]);
        }
        if let Ok(status) = status
            && people(&status).any(|person| {
                person["id"] == self.id.as_str()
                    && person["claim"]["state"] == "bound"
                    && person["claim"]["session"]["pid"] == self.pid
                    && person["claim"]["session"]["start_time"] == self.start_time
            })
        {
            if self
                .scope
                .check("release", Some(&self.id), &grant())
                .is_err()
            {
                return;
            }
            let request = encode_frame(
                1,
                "RELEASE",
                2,
                |out| {
                    out.str("id").unwrap().str(self.id.as_str()).unwrap();
                    out.str("confirmation")
                        .unwrap()
                        .str(self.id.as_str())
                        .unwrap();
                },
                &[],
            );
            if let Ok(request) = request {
                let _ = owner.owner_call(request, 1);
            }
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.release();
    }
}

fn people(status: &Value) -> impl Iterator<Item = &Value> {
    status["participants"].as_array().into_iter().flatten()
}

fn exhausted(slots: usize) -> Error {
    Error::refused(format!(
        "all {slots} owner reader slots are in use; close another mailbox or increase board.mailbox.reader_slots"
    ))
}

fn occupied(directory: &Directory) -> Result<usize, Error> {
    let mut occupied = 0;
    for entry in directory.entries().map_err(io_error)?.into_iter() {
        let entry = entry.map_err(|error| io_error(error.into()))?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if !name
            .strip_prefix("reader-")
            .and_then(|name| name.strip_suffix(".lock"))
            .is_some_and(|slot| slot.parse::<usize>().is_ok_and(|slot| slot > 0))
        {
            continue;
        }
        let lease = directory.open_file(name, OFlag::O_RDWR).map_err(io_error)?;
        check_user_permissions(&lease, geteuid().as_raw(), true).map_err(io_error)?;
        match lease.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => occupied += 1,
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
        }
    }
    Ok(occupied)
}

fn grant() -> Grant {
    crate::cli::caller_policy::owner_reader::grant()
}

fn enrol(
    owner: &mut Client,
    scope: &ReaderScope,
    config: &Path,
    name: &str,
    path: &Path,
    pid: u32,
) -> Result<ParticipantId, Error> {
    // Use the same activation -> classification lock order as CLI ENROL.
    let _activation =
        crate::cli::org::activation::Guard::begin(Some(config.to_owned()), None, true)?;
    let mut registry = crate::cli::reader_seats::Registry::open(Some(config.to_owned()))?;
    scope.check("enrol", None, &grant())?;
    if people(&owner_commands::status(owner, &[])?)
        .any(|person| person["name"] == name && person["revoked"] == false)
    {
        return Err(Error::refused(
            "fresh owner reader enrol requires an unused name",
        ));
    }
    let path = path
        .to_str()
        .ok_or_else(|| Error::refused("owner reader path must be UTF-8"))?;
    let (id, _) = owner.enrol_starting_session(name, &grant(), path, None, None, (pid, "malak"))?;
    if let Err(error) = registry.register(&id) {
        owner_commands::revoke(owner, id.as_str())?;
        return Err(error);
    }
    Ok(id)
}

fn rekey(
    owner: &mut Client,
    id: &ParticipantId,
    fingerprint: &str,
    path: &Path,
    pid: u32,
) -> Result<(), Error> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::refused("owner reader handover path is not UTF-8"))?;
    let frame = encode_frame(
        1,
        "REKEY",
        5,
        |out| {
            out.str("id").unwrap().str(id.as_str()).unwrap();
            out.str("fingerprint").unwrap().str(fingerprint).unwrap();
            out.str("path").unwrap().str(path).unwrap();
            out.str("session").unwrap().u32(pid).unwrap();
            out.str("launch_program").unwrap().str("malak").unwrap();
        },
        &[],
    )
    .map_err(|_| Error::refused("owner reader rekey does not fit"))?;
    owner.owner_call(frame, 1).map(drop)
}

fn load(directory: &Directory, stem: &str) -> Result<Option<Record>, Error> {
    match directory.open_file(&format!("{stem}.json"), OFlag::O_RDONLY) {
        Ok(file) => {
            check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
            serde_json::from_reader(file)
                .map(Some)
                .map_err(|error| io_error(error.into()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

fn save(directory: &Directory, stem: &str, record: &Record) -> Result<(), Error> {
    let temporary = format!("{stem}.tmp");
    let file = directory
        .open_file(&temporary, OFlag::O_WRONLY | OFlag::O_CREAT)
        .map_err(io_error)?;
    check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
    file.set_len(0).map_err(io_error)?;
    serde_json::to_writer(&file, record).map_err(|error| io_error(error.into()))?;
    malak_fs::sync(&file).map_err(io_error)?;
    directory
        .rename(&temporary, &format!("{stem}.json"))
        .map_err(io_error)?;
    directory.sync().map_err(io_error)
}

#[cfg(test)]
#[path = "reader/tests.rs"]
mod tests;
