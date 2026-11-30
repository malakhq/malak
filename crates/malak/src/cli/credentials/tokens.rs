//! Short-lived local authorisations have path/session binding, not seat keys.

use super::{Mode, sources::json_files};
use crate::cli::{
    board_id,
    config::{self, Config},
    managed_seats,
};
use malak::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Token {
    pub path: PathBuf,
    pub kind: String,
    pub action: String,
    pub included_because: Vec<String>,
    #[serde(skip)]
    pub record: Value,
}

pub(super) fn controls(root: &Path) -> Result<Vec<(PathBuf, Value)>, Error> {
    let Some(directory) = config::open_owned_directory(root, true).map_err(config::io_error)?
    else {
        return Ok(Vec::new());
    };
    let mut runs = Vec::new();
    for entry in directory.entries().map_err(config::io_error)? {
        let entry = entry.map_err(|error| config::io_error(error.into()))?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if !name
            .strip_prefix(".caller-")
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            continue;
        }
        let path = root.join(name).join("run.json");
        if let Some(run) = managed_seats::read::<Value>(&path)?
            && run["kind"] == "planned-demo"
            && run["path"] == path.to_string_lossy().as_ref()
        {
            runs.push((path, run));
        }
    }
    Ok(runs)
}

pub(super) fn collect(
    root: &Path,
    config: &Path,
    pin: &str,
    target: Option<&str>,
    mode: Mode,
) -> Result<Vec<Token>, Error> {
    let settings = Config::read(Some(config.into()))?.board;
    let mut paths = json_files(&settings.state.join("caller-permits"))?;
    paths.extend(json_files(&root.join("launches/caller-permits"))?);
    let mut tokens = Vec::new();
    for path in paths {
        let Some(record) = managed_seats::read::<Value>(&path)? else {
            continue;
        };
        if record["path"] != path.to_string_lossy().as_ref() {
            continue;
        }
        let issued_here = record["issuer_board_id"] == pin
            || record["issuer_board_id"].is_null()
                && (record["board_id"] == pin
                    || record["action"]["config"]
                        .as_str()
                        .is_some_and(|target| board_id::same(Path::new(target), config)));
        if !issued_here || target.is_some_and(|target| !matches_target(&record, target)) {
            continue;
        }
        tokens.push(Token {
            kind: record["kind"].as_str().unwrap_or("reader permit").into(),
            path,
            action: if mode == Mode::Rekey {
                "kept"
            } else {
                "removed"
            }
            .into(),
            record,
            included_because: Vec::new(),
        });
    }
    for (run_path, run) in controls(root)? {
        if !run["config"]
            .as_str()
            .is_some_and(|path| board_id::same(Path::new(path), config))
        {
            continue;
        }
        let selected_roles: Vec<_> = run["enrolled"]
            .as_object()
            .into_iter()
            .flat_map(|people| people.iter())
            .filter(|(role, person)| {
                target.is_none_or(|target| person["id"] == target || **role == target)
            })
            .map(|(role, _)| role.clone())
            .collect();
        for path in json_files(run_path.parent().unwrap())? {
            let Some(record) = managed_seats::read::<Value>(&path)? else {
                continue;
            };
            if record["path"] != path.to_string_lossy().as_ref() {
                continue;
            }
            if target.is_some()
                && !record["role"]
                    .as_str()
                    .is_some_and(|role| selected_roles.iter().any(|selected| selected == role))
                && !target.is_some_and(|target| record["id"] == target)
            {
                continue;
            }
            tokens.push(Token {
                kind: record["kind"]
                    .as_str()
                    .unwrap_or("demo authorization")
                    .into(),
                path,
                action: if mode == Mode::Rekey {
                    "kept"
                } else {
                    "removed"
                }
                .into(),
                record,
                included_because: Vec::new(),
            });
        }
    }
    tokens.sort_by(|a, b| a.path.cmp(&b.path));
    tokens.dedup_by(|a, b| a.path == b.path);
    Ok(tokens)
}

pub(super) fn matches_target(record: &Value, target: &str) -> bool {
    record["id"] == target
        || record["name"] == target
        || record["role"]["name"] == target
        || record["action"]["participant"] == target
        || record["caller"]["participant"] == target
        || ["issued_ids", "used"].iter().any(|field| {
            record[*field]
                .as_object()
                .is_some_and(|ids| ids.values().any(|id| id == target))
        })
}

pub(super) fn remove(tokens: &[Token]) -> Result<(), Error> {
    for token in tokens {
        let current = managed_seats::read::<Value>(&token.path)?;
        if current.is_none() {
            continue;
        }
        if current.as_ref() != Some(&token.record) {
            return Err(Error::refused(format!(
                "permit changed after the plan: {}",
                token.path.display()
            )));
        }
        let (parent, name) = malak_fs::trusted_parent(&token.path, nix::unistd::geteuid().as_raw())
            .map_err(config::io_error)?;
        parent
            .remove(
                name.to_str()
                    .ok_or_else(|| Error::refused("invalid permit filename"))?,
            )
            .map_err(config::io_error)?;
        parent.sync().map_err(config::io_error)?;
        crate::cli::output::result(&format!("Removed {}: {}", token.kind, token.path.display()))?;
    }
    Ok(())
}
