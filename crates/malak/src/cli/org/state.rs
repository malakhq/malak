//! Atomic private JSON checkpoints shared by organisation clients.

use crate::cli::config::io_error;
use malak::Error;
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};

pub(in crate::cli::org) fn write(
    folder: &Directory,
    name: &str,
    temporary: &str,
    value: &impl serde::Serialize,
) -> Result<(), Error> {
    let mut staged = folder
        .open_file(temporary, OFlag::O_WRONLY | OFlag::O_CREAT)
        .map_err(io_error)?;
    check_user_permissions(&staged, geteuid().as_raw(), true).map_err(io_error)?;
    staged.set_len(0).map_err(io_error)?;
    serde_json::to_writer(&mut staged, value).map_err(|error| io_error(error.into()))?;
    malak_fs::sync(&staged).map_err(io_error)?;
    folder.rename(temporary, name).map_err(io_error)?;
    folder.sync().map_err(io_error)
}
