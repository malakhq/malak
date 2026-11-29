//! Caller provenance joined from local owner-only launch records.
//! This explains an existing proven fact; it grants no authority.

use super::{board_names, config::Config};
use malak_core::HandoverFile;
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub(super) fn source(key: &HandoverFile) -> Option<PathBuf> {
    board_names::list_quiet()
        .ok()?
        .into_iter()
        .find_map(|entry| {
            Config::read(Some(entry.path.clone()))
                .ok()?
                .board
                .check_handover(&entry.path, key)
                .ok()?;
            Some(entry.path)
        })
}

pub(super) fn enrich(config: Option<&Path>, label: &mut Map<String, Value>) {
    let Some(config) = config else { return };
    if label.get("grade").and_then(Value::as_str) != Some("proven")
        || label.get("channel").and_then(Value::as_str) != Some("lead")
    {
        return;
    }
    let Some(sender) = label.get("sender").and_then(Value::as_str) else {
        return;
    };
    let notice = label.get("id").and_then(Value::as_str).unwrap_or("");
    let claim_notice = notice.strip_prefix("malak:").unwrap_or(notice);
    let owner_notice = sender == "malakowner"
        && claim_notice.starts_with("claim-")
        && claim_notice.ends_with("-accepted");
    let id = if owner_notice {
        claim_notice
            .strip_prefix("claim-")
            .and_then(|part| part.strip_suffix("-accepted"))
            .and_then(|part| part.rsplit_once('-'))
            .map(|(id, _)| id)
    } else {
        Some(sender)
    };
    let Some(id) = id.filter(|id| id.parse::<malak::ParticipantId>().is_ok() && *id != "lead")
    else {
        return;
    };
    let joined = (|| {
        let board = Config::read(Some(config.to_owned())).ok()?.board;
        let pin: String = super::owner_credential(&board)
            .ok()?
            .board_key()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let root = Directory::open(&board.state)
            .ok()?
            .child("launches".as_ref())
            .ok()?;
        let file = root
            .open_file(&format!("{id}.json"), OFlag::O_RDONLY)
            .ok()?;
        check_user_permissions(&file, geteuid().as_raw(), true).ok()?;
        let record: Value = serde_json::from_reader(file).ok()?;
        if record["id"] != id || record["board"] != pin {
            return None;
        }
        let caller = if owner_notice {
            record["caller_notices"].get(notice)?.clone()
        } else if record["caller_notices"]
            .as_object()
            .is_none_or(|notices| notices.is_empty())
        {
            record["caller"].clone()
        } else {
            return None;
        };
        (caller.is_object()
            && caller["session"]["pid"].is_u64()
            && caller["session"]["start_time"].is_u64())
        .then_some(caller)
    })();
    if let Some(caller) = joined {
        label.insert("caller".into(), caller);
        label.insert(
            "caller_source".into(),
            Value::String("local owner-only launch record".into()),
        );
    }
}
