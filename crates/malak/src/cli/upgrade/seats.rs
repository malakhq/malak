//! Upgrade only Malak's recorded client files. Credential bytes are never read.
use super::{board_names, config};
use malak::Error;
use malak_fs::{Directory, check_user_permissions, trusted_parent};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) fn pending(explicit: Option<PathBuf>) -> Result<bool, Error> {
    Ok(!plan(explicit)?.is_empty())
}

pub(super) fn run(explicit: Option<PathBuf>) -> Result<(), Error> {
    let mut changes = plan(explicit)?;
    let changed = !changes.is_empty();
    // Every path is renamed before a registry starts referring to it.
    changes.sort_by_key(|change| matches!(change, Change::Json(..)));
    for change in changes {
        change.apply()?;
    }
    if changed {
        crate::cli::output::result(
            "Renamed participant handover files and recorded paths to seat files.",
        )?;
    }
    Ok(())
}

enum Change {
    Rename(PathBuf, PathBuf),
    Json(PathBuf, Vec<u8>, Value),
}

impl Change {
    fn apply(self) -> Result<(), Error> {
        match self {
            Self::Rename(from, to) => {
                let (parent, name) =
                    trusted_parent(&from, geteuid().as_raw()).map_err(config::io_error)?;
                // Opening with O_PATH is not portable; stat through the checked parent.
                let file = parent
                    .open_file(
                        name.to_str()
                            .ok_or_else(|| Error::refused("invalid seat filename"))?,
                        OFlag::O_RDONLY | OFlag::O_NONBLOCK,
                    )
                    .map_err(config::io_error)?;
                if !file.metadata().map_err(config::io_error)?.is_file() {
                    return Err(Error::refused("seat upgrade requires a regular file"));
                }
                // The credential policy also permits its one declared reader.
                // Validate that policy without reading or rewriting credential bytes.
                let _credential = malak_fs::open_credential(&from, geteuid().as_raw())
                    .map_err(config::io_error)?;
                parent
                    .rename_to_new(
                        name.to_str().unwrap(),
                        to.file_name().unwrap().to_str().unwrap(),
                    )
                    .map_err(config::io_error)?;
                parent.sync().map_err(config::io_error)
            }
            Self::Json(path, before, value) => {
                let (parent, name) =
                    trusted_parent(&path, geteuid().as_raw()).map_err(config::io_error)?;
                let name = name
                    .to_str()
                    .ok_or_else(|| Error::refused("invalid metadata filename"))?;
                if read(&parent, name, true)? != before {
                    return Err(Error::refused(
                        "seat metadata changed during upgrade; retry malak upgrade",
                    ));
                }
                let temp = format!(".seat-upgrade-{}", crate::cli::participant::random_id()?);
                let mut file = parent
                    .open_file(&temp, OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL)
                    .map_err(config::io_error)?;
                let result = (|| {
                    serde_json::to_writer(&mut file, &value)
                        .map_err(|error| config::io_error(error.into()))?;
                    file.sync_all().map_err(config::io_error)?;
                    parent.rename(&temp, name).map_err(config::io_error)?;
                    parent.sync().map_err(config::io_error)
                })();
                if result.is_err() {
                    let _ = parent.remove(&temp);
                }
                result
            }
        }
    }
}

fn plan(explicit: Option<PathBuf>) -> Result<Vec<Change>, Error> {
    let mut changes = Vec::new();
    let mut renamed = BTreeSet::new();
    let mut states = BTreeSet::new();
    let mut configs: Vec<_> = explicit.into_iter().collect();
    configs.extend(
        board_names::list_quiet()?
            .into_iter()
            .map(|entry| entry.path),
    );
    agent_files(&mut renamed, &mut changes)?;
    for path in configs {
        let board = config::Config::read(Some(path))?.board;
        if states.insert(board.state.clone()) {
            walk(&board.state, 0, &mut renamed, &mut changes)?;
        }
    }
    Ok(changes)
}

fn agent_files(renamed: &mut BTreeSet<PathBuf>, changes: &mut Vec<Change>) -> Result<(), Error> {
    let root = crate::cli::board_list::directory()?;
    let manifest = root.join("agents.json");
    if !manifest.try_exists().map_err(config::io_error)? {
        return Ok(());
    }
    let source = recorded_file(&manifest, true)?;
    let plan: Value =
        serde_json::from_slice(&source).map_err(|error| config::io_error(error.into()))?;
    for change in plan["mcp"].as_array().into_iter().flatten() {
        let Some(path) = change["path"].as_str().map(Path::new) else {
            continue;
        };
        if !path.try_exists().map_err(config::io_error)? {
            continue;
        }
        let source = recorded_file(path, false)?;
        let entry = if let Some(expected) = change.get("entry") {
            let Ok(current) = serde_json::from_slice::<Value>(&source) else {
                continue;
            };
            if current["mcpServers"]["malak"] != *expected {
                continue;
            }
            expected.clone()
        } else if let Some(added) = change["added"].as_str() {
            let text = std::str::from_utf8(&source)
                .map_err(|_| Error::refused("invalid generated agent configuration"))?;
            if added.is_empty() || text.matches(added).count() != 1 {
                continue;
            }
            let current: toml::Value = toml::from_str(added)
                .map_err(|_| Error::refused("invalid generated agent configuration"))?;
            serde_json::to_value(&current).map_err(|error| config::io_error(error.into()))?["mcp_servers"]["malak"].clone()
        } else {
            continue;
        };
        for variable in ["MALAK_HANDOVER", "MALAK_SEAT"] {
            if let Some(path) = entry["env"][variable].as_str() {
                add_rename(Path::new(path), renamed, changes)?;
            }
        }
        let args = entry["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        for (index, arg) in args.iter().enumerate() {
            for flag in ["--handover", "--seat", "--lead-handover", "--lead-seat"] {
                if *arg == flag
                    && let Some(path) = args.get(index + 1)
                {
                    add_rename(Path::new(path), renamed, changes)?;
                }
                if let Some(path) = arg.strip_prefix(&format!("{flag}=")) {
                    add_rename(Path::new(path), renamed, changes)?;
                }
            }
        }
    }
    Ok(())
}

fn recorded_file(path: &Path, private: bool) -> Result<Vec<u8>, Error> {
    let (parent, name) = trusted_parent(path, geteuid().as_raw()).map_err(config::io_error)?;
    let name = name
        .to_str()
        .ok_or_else(|| Error::refused("invalid recorded path"))?;
    read(&parent, name, private)
}

fn read(parent: &Directory, name: &str, private: bool) -> Result<Vec<u8>, Error> {
    let mut file = parent
        .open_file(name, OFlag::O_RDONLY | OFlag::O_NONBLOCK)
        .map_err(config::io_error)?;
    check_user_permissions(&file, geteuid().as_raw(), private).map_err(config::io_error)?;
    if !file.metadata().map_err(config::io_error)?.is_file() {
        return Err(Error::refused("seat metadata must be a regular file"));
    }
    let mut data = Vec::new();
    file.read_to_end(&mut data).map_err(config::io_error)?;
    Ok(data)
}

fn walk(
    path: &Path,
    depth: usize,
    renamed: &mut BTreeSet<PathBuf>,
    changes: &mut Vec<Change>,
) -> Result<(), Error> {
    let Some(parent) = config::open_owned_directory(path, true).map_err(config::io_error)? else {
        return Ok(());
    };
    for entry in parent.entries().map_err(config::io_error)? {
        let entry = entry.map_err(|error| config::io_error(error.into()))?;
        let Ok(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let file = path.join(&name);
        if name.ends_with(".handover") || depth == 1 && name == "handover" {
            add_rename(&file, renamed, changes)?;
        } else if depth == 0
            && ["org", "guest-inboxes", "launches", "mailbox"].contains(&name.as_str())
            || depth == 0 && (name.starts_with("worker.") || name.starts_with("adopt."))
            || depth == 1 && path.ends_with("mailbox") && name == "readers"
        {
            walk(&file, depth + 1, renamed, changes)?;
        } else if metadata(path, &name) {
            let before = read(&parent, &name, true)?;
            let mut value: Value =
                serde_json::from_slice(&before).map_err(|error| config::io_error(error.into()))?;
            if update(&mut value, renamed, changes)? {
                changes.push(Change::Json(file, before, value));
            }
        }
    }
    Ok(())
}

fn destination(path: &Path) -> PathBuf {
    if path.extension().is_some_and(|ext| ext == "handover") {
        path.with_extension("seat")
    } else if path.file_name().is_some_and(|name| name == "handover") {
        path.with_file_name("seat")
    } else {
        path.to_owned()
    }
}

fn add_rename(
    path: &Path,
    renamed: &mut BTreeSet<PathBuf>,
    changes: &mut Vec<Change>,
) -> Result<(), Error> {
    let to = destination(path);
    if to != path
        && renamed.insert(path.to_owned())
        && path.try_exists().map_err(config::io_error)?
    {
        if to.symlink_metadata().is_ok() {
            return Err(Error::refused(format!(
                "cannot rename seat {}: {} already exists",
                path.display(),
                to.display()
            )));
        }
        changes.push(Change::Rename(path.to_owned(), to));
    }
    Ok(())
}

fn update(
    value: &mut Value,
    renamed: &mut BTreeSet<PathBuf>,
    changes: &mut Vec<Change>,
) -> Result<bool, Error> {
    let mut changed = false;
    match value {
        Value::Object(fields) => {
            for old in [
                "handover",
                "lead_handover",
                "new_handover",
                "switch_handover",
            ] {
                if let Some(path) = fields.remove(old) {
                    let new = old.replace("handover", "seat");
                    if fields.contains_key(&new) {
                        return Err(Error::refused("conflicting old and new seat metadata"));
                    }
                    fields.insert(new, path);
                    changed = true;
                }
            }
            for (name, value) in fields {
                if ["seat", "lead_seat", "new_seat", "switch_seat"].contains(&name.as_str())
                    && let Some(text) = value.as_str()
                {
                    let path = Path::new(text);
                    let to = destination(path);
                    if to != path {
                        add_rename(path, renamed, changes)?;
                        *value = Value::String(to.to_string_lossy().into_owned());
                        changed = true;
                    }
                } else if ![
                    "body",
                    "text",
                    "caller",
                    "caller_notices",
                    "report",
                    "last_report",
                ]
                .contains(&name.as_str())
                {
                    changed |= update(value, renamed, changes)?;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                changed |= update(item, renamed, changes)?;
            }
        }
        _ => (),
    }
    Ok(changed)
}

fn metadata(parent: &Path, name: &str) -> bool {
    parent.ends_with("org") && ["roster.json", "switch.json"].contains(&name)
        || parent.ends_with("guest-inboxes") && name == "inboxes.json"
        || parent.ends_with("launches")
            && name
                .strip_suffix(".json")
                .is_some_and(|id| id.parse::<malak::ParticipantId>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_testkit::unix_socket::SocketDir;
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    fn private(path: &Path, data: &[u8]) {
        fs::write(path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn changes(root: &Path) -> Vec<Change> {
        let mut changes = Vec::new();
        walk(root, 0, &mut BTreeSet::new(), &mut changes).unwrap();
        changes
    }

    #[test]
    fn old_seat_files_are_renamed_without_rewriting_them() {
        let root = SocketDir::new().unwrap();
        let old = root.path().join("lead.handover");
        private(&old, b"synthetic credential");
        let inode = old.metadata().unwrap().ino();
        for change in changes(root.path()) {
            change.apply().unwrap();
        }
        assert!(!old.exists());
        assert_eq!(
            root.path().join("lead.seat").metadata().unwrap().ino(),
            inode
        );
    }

    #[test]
    fn a_named_readers_credential_acl_survives_the_rename() {
        let root = SocketDir::new().unwrap();
        let old = root.path().join("lead.handover");
        private(&old, b"synthetic credential");
        let owner = geteuid().as_raw();
        let reader = nix::unistd::User::from_name("nobody")
            .unwrap()
            .unwrap()
            .uid
            .as_raw();
        let file = fs::File::open(&old).unwrap();
        malak_fs::share_with(&file, reader, malak_fs::AccountAccess::Read).unwrap();
        let inode = file.metadata().unwrap().ino();

        for change in changes(root.path()) {
            change.apply().unwrap();
        }

        let renamed = fs::File::open(root.path().join("lead.seat")).unwrap();
        assert_eq!(renamed.metadata().unwrap().ino(), inode);
        malak_fs::check_credential(&renamed, owner, reader).unwrap();
    }

    #[test]
    fn a_second_seat_upgrade_has_no_changes() {
        let root = SocketDir::new().unwrap();
        private(&root.path().join("lead.handover"), b"synthetic credential");
        for change in changes(root.path()) {
            change.apply().unwrap();
        }
        assert!(changes(root.path()).is_empty());
    }

    #[test]
    fn roster_paths_follow_the_renamed_seat() {
        let root = SocketDir::new().unwrap();
        let org = root.path().join("org");
        fs::create_dir(&org).unwrap();
        fs::set_permissions(&org, fs::Permissions::from_mode(0o700)).unwrap();
        let old = org.join("reader.handover");
        private(&old, b"synthetic credential");
        private(
            &org.join("roster.json"),
            serde_json::json!({"seats":{"lead:a":[{"handover":old}]}})
                .to_string()
                .as_bytes(),
        );
        for change in changes(root.path()) {
            change.apply().unwrap();
        }
        let value: Value =
            serde_json::from_slice(&fs::read(org.join("roster.json")).unwrap()).unwrap();
        assert_eq!(
            value["seats"]["lead:a"][0]["seat"],
            org.join("reader.seat").to_str().unwrap()
        );
        assert!(changes(root.path()).is_empty());
    }

    #[test]
    fn an_existing_new_seat_is_never_overwritten() {
        let root = SocketDir::new().unwrap();
        private(&root.path().join("lead.handover"), b"old");
        private(&root.path().join("lead.seat"), b"keep");
        let result = walk(root.path(), 0, &mut BTreeSet::new(), &mut Vec::new());
        assert!(result.unwrap_err().to_string().contains("already exists"));
        assert_eq!(fs::read(root.path().join("lead.seat")).unwrap(), b"keep");
    }

    #[test]
    fn unrelated_configuration_is_untouched() {
        let root = SocketDir::new().unwrap();
        let org = root.path().join("org");
        fs::create_dir(&org).unwrap();
        fs::set_permissions(&org, fs::Permissions::from_mode(0o700)).unwrap();
        private(&org.join("user.json"), br#"{"handover":"mine.handover"}"#);
        assert!(changes(root.path()).is_empty());
    }
}
