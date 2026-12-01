//! Private client bookkeeping; original notes remain ordinary board messages.

use crate::cli::config::{io_error, private_directory};
use malak::Error;
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{File, TryLockError},
    io,
    path::Path,
};

pub(super) struct State<T> {
    folder: Directory,
    _lock: File,
    name: &'static str,
    pub value: T,
}

impl<T: Default + DeserializeOwned + Serialize> State<T> {
    pub fn open(state: &Path, name: &'static str) -> Result<Option<Self>, Error> {
        let root = private_directory(state)?;
        let (folder, created) = root.child_or_create("org".as_ref()).map_err(io_error)?;
        check_user_permissions(folder.file(), geteuid().as_raw(), true).map_err(io_error)?;
        if created {
            root.sync().map_err(io_error)?;
        }
        let lock = folder
            .open_file(&format!("{name}.lock"), OFlag::O_RDWR | OFlag::O_CREAT)
            .map_err(io_error)?;
        check_user_permissions(&lock, geteuid().as_raw(), true).map_err(io_error)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
        }
        let value = match folder.open_file(&format!("{name}.json"), OFlag::O_RDONLY) {
            Ok(file) => {
                check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
                serde_json::from_reader(file).map_err(|error| io_error(error.into()))?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => T::default(),
            Err(error) => return Err(io_error(error)),
        };
        Ok(Some(Self {
            folder,
            _lock: lock,
            name,
            value,
        }))
    }

    pub fn save(&self) -> Result<(), Error> {
        super::super::state::write(
            &self.folder,
            &format!("{}.json", self.name),
            &format!("{}.tmp", self.name),
            &self.value,
        )
    }
}
