//! Participant selection shares the owner caller policy, never a current-seat file.
use super::*;
use std::sync::OnceLock;

static EXPLICIT: OnceLock<Option<PathBuf>> = OnceLock::new();

pub(in crate::cli) fn reject_legacy_seat(argv: &[std::ffi::OsString]) -> Result<(), Error> {
    if std::env::var_os("MALAK_HANDOVER").is_some() {
        return Err(Error::refused(
            "MALAK_HANDOVER was renamed; use MALAK_SEAT; rename the file to .seat or pass it with --seat",
        ));
    }
    if let Some(old) = argv
        .iter()
        .skip(1)
        .take_while(|arg| *arg != "--")
        .find(|arg| {
            arg.to_str().is_some_and(|arg| {
                arg == "--handover"
                    || arg.starts_with("--handover=")
                    || arg == "--lead-handover"
                    || arg.starts_with("--lead-handover=")
            })
        })
    {
        let replacement = if old.to_string_lossy().starts_with("--lead-") {
            "--lead-seat"
        } else {
            "--seat"
        };
        return Err(Error::refused(format!(
            "{} was renamed; use {replacement}; rename the file to .seat or pass it with --seat",
            old.to_string_lossy()
        )));
    }
    Ok(())
}

pub(in crate::cli) fn configure_seat(path: Option<PathBuf>) {
    let _ = EXPLICIT.set(path);
}

pub(in crate::cli) fn selected_seat() -> Option<PathBuf> {
    EXPLICIT
        .get()
        .cloned()
        .flatten()
        .or_else(|| std::env::var_os("MALAK_SEAT").map(PathBuf::from))
}

/// Resolve home identity for a foreign read without selecting another participant.
pub(in crate::cli) fn identity_seat(config: Option<PathBuf>) -> Result<PathBuf, Error> {
    resolve(config, true)
}

pub(in crate::cli) fn seat_path(config: Option<PathBuf>) -> Result<PathBuf, Error> {
    resolve(config, false)
}

fn resolve(config: Option<PathBuf>, foreign_read: bool) -> Result<PathBuf, Error> {
    if let Some(path) = selected_seat() {
        if path
            .symlink_metadata()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(Error::refused(format!(
                "no seat file at {}; check that --seat or MALAK_SEAT names your seat file",
                path.display()
            )));
        }
        return Ok(path);
    }
    let target = config.map_or_else(super::super::config::default_path, Ok)?;
    let caller = capture(&target, None, std::env::args().collect())?;
    if let Actor::Lead { home, bound: true } = caller.actor
        && (foreign_read || same_board(&home, &target))
    {
        return Ok(Config::read(Some(home))?.board.lead_seat());
    }
    Err(Error::refused("which seat are you? use --seat"))
}
