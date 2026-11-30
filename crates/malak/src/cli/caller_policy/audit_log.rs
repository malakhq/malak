//! Append-only caller evidence; the flock covers only local file I/O.

use super::{Config, Error, Options, Request, Value, io_error, json, new_board};
use crate::cli::config;
use malak_fs::check_user_permissions;
use nix::{fcntl::OFlag, unistd::geteuid};
use std::{
    fs::{File, TryLockError},
    io::Write,
    os::unix::fs::FileExt,
    path::Path,
    time::{Duration, Instant},
};

pub(in crate::cli) fn append(
    request: &Request,
    caller: &Value,
    allowed: bool,
    reason: &str,
) -> Result<(), Error> {
    let settings = Config::read(Some(request.config.clone())).ok();
    let timeout = Duration::from_millis(
        settings
            .as_ref()
            .map(|settings| &settings.board.caller_policy)
            .map_or_else(
                || Options::default().audit_lock_timeout_ms,
                |options| options.audit_lock_timeout_ms,
            ),
    );
    let global = if let Some(root) = &request.audit_root {
        Some(root.clone())
    } else if new_board(&request.config) || settings.is_none() {
        Some(crate::cli::board_list::directory()?.join("launches"))
    } else {
        None
    };
    let (folder, path) = if let Some(root) = global {
        config::ensure_folder(&root)?;
        (
            config::private_directory(&root)?,
            root.join("attempts.jsonl"),
        )
    } else if let Some(settings) = settings {
        let root = config::private_directory(&settings.board.state)?;
        let folder = root
            .child_or_create("launches".as_ref())
            .map_err(io_error)?
            .0;
        (folder, settings.board.state.join("launches/attempts.jsonl"))
    } else {
        return Err(Error::refused("cannot locate caller audit directory"));
    };
    check_user_permissions(folder.file(), geteuid().as_raw(), true).map_err(io_error)?;
    let entry = json!({"name":request.participant,"recipe":request.operation,"target_config":request.config,"target_board_id":crate::cli::board_id::read(&request.config).ok(),"caller":caller,"allowed":allowed,"reason":reason,"at_ms":crate::cli::output::now_ms()});
    let mut bytes =
        serde_json::to_vec(&entry).map_err(|error| Error::unavailable(error.to_string()))?;
    bytes.push(b'\n');
    let mut file = folder
        .open_file(
            "attempts.jsonl",
            OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_APPEND,
        )
        .map_err(io_error)?;
    check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
    lock(&file, &path, timeout)?;
    // A killed writer can leave a fragment. Keep it as a damaged line, so
    // the next complete record stays independently readable. Never truncate.
    let length = file.metadata().map_err(io_error)?.len();
    if length > 0 {
        let mut last = [0];
        file.read_exact_at(&mut last, length - 1)
            .map_err(io_error)?;
        if last[0] != b'\n' {
            file.write_all(b"\n").map_err(io_error)?;
        }
    }
    file.write_all(&bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    file.unlock().map_err(io_error)
}

fn lock(file: &File, path: &Path, timeout: Duration) -> Result<(), Error> {
    let started = Instant::now();
    loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            let holder = holder_pid(file)
                .map(|pid| format!(" (held by PID {pid})"))
                .unwrap_or_default();
            return Err(Error::unavailable(format!(
                "audit record busy{holder}: {}; try again or stop that process",
                path.display()
            )));
        }
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(error)) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
            Err(TryLockError::WouldBlock) => {}
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

#[cfg(target_os = "macos")]
fn holder_pid(_: &File) -> Option<u32> {
    // Darwin's flock interface does not expose its holder PID.
    None
}

#[cfg(target_os = "linux")]
fn holder_pid(file: &File) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().ok()?;
    let device = metadata.dev();
    let locks = std::fs::read_to_string("/proc/locks").ok()?;
    pid_from_locks(
        &locks,
        nix::sys::stat::major(device),
        nix::sys::stat::minor(device),
        metadata.ino(),
    )
}

#[cfg(any(target_os = "linux", test))]
fn pid_from_locks(locks: &str, major: u64, minor: u64, inode: u64) -> Option<u32> {
    locks.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        fields.next()?;
        if fields.next()? != "FLOCK" {
            return None;
        }
        fields.next()?;
        fields.next()?;
        let pid = fields.next()?.parse::<u32>().ok().filter(|pid| *pid > 0)?;
        let mut identity = fields.next()?.split(':');
        let matches = u64::from_str_radix(identity.next()?, 16).ok()? == major
            && u64::from_str_radix(identity.next()?, 16).ok()? == minor
            && identity.next()?.parse::<u64>().ok()? == inode;
        matches.then_some(pid)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holder_pid_matches_the_device_and_inode_without_naming_waiters() {
        let locks = "1: -> FLOCK ADVISORY WRITE 17 08:01:123 0 EOF\n2: FLOCK ADVISORY WRITE 18 08:02:123 0 EOF\n3: FLOCK ADVISORY WRITE 19 08:01:123 0 EOF\n";
        assert_eq!(pid_from_locks(locks, 8, 1, 123), Some(19));
    }

    #[test]
    fn the_audit_lock_timeout_defaults_to_three_seconds() {
        let options: Options = toml::from_str("").unwrap();
        assert_eq!(options.audit_lock_timeout_ms, 3000);
    }

    #[test]
    fn the_audit_lock_timeout_accepts_the_configured_range() {
        for value in [1, 60000] {
            let options: Options =
                toml::from_str(&format!("audit_lock_timeout_ms = {value}")).unwrap();
            options.validate().unwrap();
        }
    }

    #[test]
    fn the_audit_lock_timeout_rejects_values_outside_the_configured_range() {
        for value in [0, 60001] {
            let options: Options =
                toml::from_str(&format!("audit_lock_timeout_ms = {value}")).unwrap();
            assert!(
                options
                    .validate()
                    .unwrap_err()
                    .to_string()
                    .contains("caller_policy.audit_lock_timeout_ms")
            );
        }
    }
}
