//! Expand an explicitly targeted revocation through proven holder links.

use super::{plan::Board, sources::Sources, tokens};
use crate::cli::board_id;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

type Identity = (u64, u64);
pub(super) fn session(value: &Value) -> Option<Identity> {
    Some((value["pid"].as_u64()?, value["start_time"].as_u64()?))
}

pub(super) fn select(boards: &mut [Board], sources: &Sources, target: &str) {
    let mut chosen = BTreeMap::<(usize, usize), Vec<String>>::new();
    let mut sessions = BTreeMap::<Identity, String>::new();
    let mut roles = BTreeSet::<String>::new();
    for (b, board) in boards.iter().enumerate() {
        for (c, person) in board.credentials.iter().enumerate() {
            if person.id == target || person.name == target && !person.revoked {
                chosen.insert((b, c), vec![format!("exact name or ID {target}")]);
            }
        }
    }
    loop {
        let before = (chosen.len(), sessions.len(), roles.len());
        for &(b, c) in chosen.keys() {
            let board = &boards[b];
            let person = &board.credentials[c];
            if let Some(identity) = session(&person.claim["session"]) {
                sessions
                    .entry(identity)
                    .or_insert_with(|| format!("{} / {}", board.name, person.name));
            }
            if let Some(evidence) = board
                .board_id
                .as_ref()
                .and_then(|pin| sources.people.get(&(pin.clone(), person.id.clone())))
            {
                roles.extend(evidence.holder_roles.iter().cloned());
            }
        }
        for (role, identity) in &sources.role_sessions {
            if sessions.contains_key(identity) {
                roles.insert(role.clone());
            }
            if roles.contains(role) {
                sessions
                    .entry(*identity)
                    .or_insert_with(|| format!("roster role {}", sources.role_labels[role]));
            }
        }
        for (b, board) in boards.iter().enumerate() {
            for (c, person) in board.credentials.iter().enumerate() {
                if chosen.contains_key(&(b, c)) {
                    continue;
                }
                let mut reasons = Vec::new();
                if let Some(origin) =
                    session(&person.claim["session"]).and_then(|identity| sessions.get(&identity))
                {
                    reasons.push(format!("same session as {origin}"));
                }
                if let Some(evidence) = board
                    .board_id
                    .as_ref()
                    .and_then(|pin| sources.people.get(&(pin.clone(), person.id.clone())))
                {
                    reasons.extend(
                        evidence
                            .holder_roles
                            .intersection(&roles)
                            .map(|role| format!("roster role {}", sources.role_labels[role])),
                    );
                }
                if !reasons.is_empty() {
                    chosen.insert((b, c), reasons);
                }
            }
        }
        if before == (chosen.len(), sessions.len(), roles.len()) {
            break;
        }
    }
    let mut ids = BTreeMap::<String, BTreeSet<String>>::new();
    for &(b, c) in chosen.keys() {
        if let Some(pin) = &boards[b].board_id {
            ids.entry(pin.clone())
                .or_default()
                .insert(boards[b].credentials[c].id.clone());
        }
    }
    for (b, board) in boards.iter_mut().enumerate() {
        for (c, person) in board.credentials.iter_mut().enumerate() {
            person.included_because = chosen.get(&(b, c)).cloned().unwrap_or_default();
        }
        board
            .credentials
            .retain(|person| !person.included_because.is_empty());
        for token in &mut board.permits {
            let record = &token.record;
            if tokens::matches_target(record, target) {
                token
                    .included_because
                    .push(format!("exact name or ID {target}"));
            }
            for field in [
                &record["session"],
                &record["caller"]["session"],
                &record["delegate"],
            ] {
                if let Some(origin) = session(field).and_then(|identity| sessions.get(&identity)) {
                    token
                        .included_because
                        .push(format!("same session as {origin}"));
                }
            }
            let role = record["role"]
                .as_str()
                .or_else(|| record["role"]["role"].as_str());
            for selected in &roles {
                if role == sources.role_labels.get(selected).map(String::as_str)
                    && record["issuer_board_id"].as_str()
                        == selected.split_once('/').map(|(pin, _)| pin)
                {
                    token
                        .included_because
                        .push(format!("roster role {}", sources.role_labels[selected]));
                }
            }
            if references_selected(record, board.board_id.as_deref(), &ids) {
                token
                    .included_because
                    .push("authorises an included participant ID".into());
            }
            token.included_because.sort();
            token.included_because.dedup();
        }
        board
            .permits
            .retain(|token| !token.included_because.is_empty());
    }
}

fn selected(ids: &BTreeMap<String, BTreeSet<String>>, pin: Option<&str>, id: &Value) -> bool {
    pin.zip(id.as_str())
        .is_some_and(|(pin, id)| ids.get(pin).is_some_and(|people| people.contains(id)))
}
fn pin_for(path: &Value) -> Option<String> {
    board_id::read(Path::new(path.as_str()?)).ok()
}
fn references_selected(
    record: &Value,
    local: Option<&str>,
    ids: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    if selected(ids, local, &record["id"])
        || selected(
            ids,
            record["caller"]["home_board_id"].as_str(),
            &record["caller"]["participant"],
        )
    {
        return true;
    }
    if selected(
        ids,
        pin_for(&record["action"]["config"]).as_deref(),
        &record["action"]["participant"],
    ) {
        return true;
    }
    for field in ["used", "issued_ids"] {
        for (config, id) in record[field].as_object().into_iter().flatten() {
            let pin = record["board_ids"][config]
                .as_str()
                .map(str::to_owned)
                .or_else(|| board_id::read(Path::new(config)).ok());
            if selected(ids, pin.as_deref(), id) {
                return true;
            }
        }
    }
    let pin = pin_for(&record["config"]);
    record["enrolled"]
        .as_object()
        .into_iter()
        .flat_map(|people| people.values())
        .any(|person| selected(ids, pin.as_deref(), &person["id"]))
}
