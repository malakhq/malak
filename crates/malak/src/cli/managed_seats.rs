//! Paths written by Malak, with public fingerprints and no credential bytes.

use super::config::{self, Config};
use malak::{Error, ParticipantId};
use malak_fs::{check_user_permissions, trusted_parent};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

const FILE: &str = "managed-seats.json";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Seat {
    pub id: String,
    pub path: PathBuf,
    pub fingerprint: String,
}

pub(super) fn load(state: &Path) -> Result<Vec<Seat>, Error> {
    let seats: Vec<Seat> = read(&state.join(FILE))?.unwrap_or_default();
    for seat in &seats {
        if seat.id.parse::<ParticipantId>().is_err()
            || !seat.path.is_absolute()
            || seat
                .path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
            || seat.fingerprint.len() != 64
            || !seat
                .fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(Error::refused("invalid managed seat registry"));
        }
    }
    Ok(seats)
}

pub(super) fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    let (parent, name) = match trusted_parent(path, geteuid().as_raw()) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(config::io_error(error)),
    };
    let name = name
        .to_str()
        .ok_or_else(|| Error::refused("invalid metadata filename"))?;
    let file = match parent.open_file(name, OFlag::O_RDONLY | OFlag::O_NONBLOCK) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(config::io_error(error)),
    };
    check_user_permissions(&file, geteuid().as_raw(), true).map_err(config::io_error)?;
    if !file.metadata().map_err(config::io_error)?.is_file() {
        return Err(Error::refused("credential metadata must be a regular file"));
    }
    serde_json::from_reader(file)
        .map(Some)
        .map_err(|_| Error::refused("invalid credential metadata"))
}

pub(super) fn write(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let (parent, name) = trusted_parent(path, geteuid().as_raw()).map_err(config::io_error)?;
    let name = name
        .to_str()
        .ok_or_else(|| Error::refused("invalid metadata filename"))?;
    let temp = format!(".credential-metadata-{}", super::participant::random_id()?);
    let mut file = parent
        .open_file(&temp, OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL)
        .map_err(config::io_error)?;
    let result = (|| {
        serde_json::to_writer(&mut file, value).map_err(|error| config::io_error(error.into()))?;
        file.sync_all().map_err(config::io_error)?;
        parent.rename(&temp, name).map_err(config::io_error)?;
        parent.sync().map_err(config::io_error)
    })();
    if result.is_err() {
        let _ = parent.remove(&temp);
    }
    result
}

/// Serialize CLI issuance and path registration, independently of core saves.
pub(super) struct Registry {
    state: PathBuf,
    _lock: File,
}

impl Registry {
    pub fn open(config: Option<PathBuf>) -> Result<Self, Error> {
        let state = Config::read(config)?.board.state;
        Self::for_state(&state)
    }

    pub fn for_state(state: &Path) -> Result<Self, Error> {
        let directory = config::private_directory(state)?;
        let lock = directory
            .open_file("managed-seats.lock", OFlag::O_RDWR | OFlag::O_CREAT)
            .map_err(config::io_error)?;
        check_user_permissions(&lock, geteuid().as_raw(), true).map_err(config::io_error)?;
        lock.lock().map_err(config::io_error)?;
        // Refuse damaged metadata before issuing anything.
        load(state)?;
        Ok(Self {
            state: state.into(),
            _lock: lock,
        })
    }

    pub fn record(&self, id: &ParticipantId, path: &Path) -> Result<(), Error> {
        // This is the result of this CLI's issuance, never an inventory scan.
        // Derive the public fingerprint from that exact output file: another
        // owner could have replaced/revoked its key before a STATUS reply.
        let seat = malak_core::HandoverFile::read(path)?;
        if seat.id() != id {
            return Err(Error::refused("issued seat changed participant identity"));
        }
        self.record_fingerprint(
            id.as_str(),
            path,
            &super::participant::seat_fingerprint(&seat)?,
        )
    }

    pub fn record_fingerprint(
        &self,
        id: &str,
        path: &Path,
        fingerprint: &str,
    ) -> Result<(), Error> {
        let path = std::path::absolute(path).map_err(config::io_error)?;
        let mut seats = load(&self.state)?;
        seats.retain(|seat| seat.path != path);
        seats.push(Seat {
            id: id.into(),
            path,
            fingerprint: fingerprint.into(),
        });
        seats.sort_by(|a, b| a.path.cmp(&b.path));
        write(&self.state.join(FILE), &seats)
    }
}

/// Only references still matching the exact Malak-generated agent entry.
/// The files named by these references are never opened here.
pub(super) fn agent_paths(root: &Path) -> Result<Vec<(PathBuf, Vec<PathBuf>)>, Error> {
    use serde_json::Value;
    use std::io::Read;
    let Some(plan) = read::<Value>(&root.join("agents.json"))? else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for change in plan["mcp"].as_array().into_iter().flatten() {
        let Some(path) = change["path"].as_str().map(Path::new) else {
            continue;
        };
        let (parent, name) = match trusted_parent(path, geteuid().as_raw()) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(config::io_error(error)),
        };
        let mut file = match parent.open_file(
            name.to_str()
                .ok_or_else(|| Error::refused("invalid agent filename"))?,
            OFlag::O_RDONLY | OFlag::O_NONBLOCK,
        ) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(config::io_error(error)),
        };
        check_user_permissions(&file, geteuid().as_raw(), false).map_err(config::io_error)?;
        if !file.metadata().map_err(config::io_error)?.is_file() {
            return Err(Error::refused("agent configuration must be a regular file"));
        }
        let mut source = String::new();
        file.read_to_string(&mut source).map_err(config::io_error)?;
        let entry = if let Some(expected) = change.get("entry") {
            let Ok(current) = serde_json::from_str::<Value>(&source) else {
                continue;
            };
            if current["mcpServers"]["malak"] != *expected {
                continue;
            }
            expected.clone()
        } else if let Some(added) = change["added"].as_str() {
            if added.is_empty() || source.matches(added).count() != 1 {
                continue;
            }
            let current: toml::Value = toml::from_str(added)
                .map_err(|_| Error::refused("invalid generated agent configuration"))?;
            serde_json::to_value(current).map_err(|error| config::io_error(error.into()))?["mcp_servers"]["malak"].clone()
        } else {
            continue;
        };
        let mut paths = Vec::new();
        for variable in ["MALAK_HANDOVER", "MALAK_SEAT"] {
            if let Some(path) = entry["env"][variable].as_str() {
                paths.push(PathBuf::from(path));
            }
        }
        let args: Vec<_> = entry["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for (index, arg) in args.iter().enumerate() {
            for flag in ["--handover", "--seat", "--lead-handover", "--lead-seat"] {
                if *arg == flag
                    && let Some(path) = args.get(index + 1)
                {
                    paths.push(PathBuf::from(path));
                }
                if let Some(path) = arg.strip_prefix(&format!("{flag}=")) {
                    paths.push(PathBuf::from(path));
                }
            }
        }
        result.push((path.to_owned(), paths));
    }
    Ok(result)
}

pub(super) fn manages_temporary(name: &str) -> bool {
    name.strip_prefix(".credential-metadata-")
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}
