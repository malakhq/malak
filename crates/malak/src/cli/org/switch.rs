//! Local switch provenance and the old-session explanation; no core changes.

use super::{
    lifecycle::cursor::{Cursor, ramp_key},
    records, seats, typed,
};
use crate::cli::{
    owner, owner_commands,
    participant::{self, Session},
};
use malak::{Error, Kind};
use malak_fs::Directory;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Give an old top lead the friendly explanation after its seat has moved.
/// The owner metadata is consulted only to explain a refusal, never to borrow
/// a participant key or permit a call.
pub(in crate::cli) fn moved(config: Option<PathBuf>) -> Option<Error> {
    let (home, _) = seats::primary_home(config).ok()?;
    let roster = seats::load(&home).ok()??;
    let top = roster
        .top_lead
        .as_ref()
        .filter(|_| crate::cli::board_id::read(&home).is_ok_and(|id| roster.is_top(&id)))?;
    let fingerprint = top["fingerprint"].as_str()?;
    let key = participant::preview_handover(Some(home.clone())).ok()?;
    if !key.id().is_lead() {
        return None;
    }
    let current = malak_transport_unix::local_session_process()?;
    let session = &top["session"];
    let moved_session = session["pid"]
        .as_u64()
        .is_some_and(|pid| pid != u64::from(current.identity.pid))
        || session["start_time"]
            .as_u64()
            .is_some_and(|at| at != current.identity.start_time);
    let moved_key = || {
        let public = malak_proto::KeyPair::public_for(key.private_key()).ok()?;
        let hash: String = Sha256::digest(public)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if hash == fingerprint {
            return Some(false);
        }
        let status = owner_commands::status(&mut owner(Some(home)).ok()?, &[]).ok()?;
        let lead = status["participants"]
            .as_array()?
            .iter()
            .find(|person| person["id"] == "lead")?;
        Some(lead["fingerprint"] != hash)
    };
    (moved_session || moved_key().unwrap_or(false))
        .then(|| Error::refused("your seat moved to the new chief of staff"))
}

/// The owner cannot send as another session. The new lead's own first command
/// or watcher publishes this once from the saved current switch fingerprint.
pub(super) fn publish(
    config: &Path,
    session: &mut Session,
    snapshot: &Value,
    cursor: &mut Cursor,
    ramp_limit: usize,
    folder: &Directory,
) -> Result<(), Error> {
    let Some(roster) = seats::load(config)? else {
        return Ok(());
    };
    let Some(top) = roster
        .top_lead
        .as_ref()
        .filter(|_| crate::cli::board_id::read(config).is_ok_and(|id| roster.is_top(&id)))
    else {
        return Ok(());
    };
    let Some(fingerprint) = top["fingerprint"].as_str() else {
        return Ok(());
    };
    if !participant::preview_handover(Some(config.to_owned()))?
        .id()
        .is_lead()
    {
        return Ok(());
    }
    // The lifecycle caller holds rail-published.lock across catch-up and writes.
    let mut status = snapshot.clone();
    if !status["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|person| person["id"] == "lead" && person["fingerprint"] == fingerprint)
    {
        return Ok(());
    }
    let id = format!("top-switch-{fingerprint}");
    let board = seats::home_label(config)?.0;
    let mut ramp_limit = ramp_limit;
    if top.get("retirement").is_some()
        && !cursor
            .switches
            .contains(&format!("top-retired-{fingerprint}"))
    {
        let remaining = cursor.remaining_budget();
        if remaining < 4 {
            return Ok(());
        }
        ramp_limit = ramp_limit.min(remaining.saturating_sub(4) as usize);
        let recent = status["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|channel| channel["name"] == "top/ramp")
            .map_or(0, |channel| {
                channel["head"]
                    .as_u64()
                    .unwrap_or(1)
                    .saturating_sub(channel["floor"].as_u64().unwrap_or(1))
            })
            .min(ramp_limit as u64);
        if !cursor.charge(folder, recent.saturating_add(3))? {
            return Ok(());
        }
    }
    if retirement(
        session,
        top,
        &board,
        fingerprint,
        &status,
        cursor,
        ramp_limit,
    )? {
        status = owner_commands::status(&mut owner(Some(config.to_owned()))?, &[])?;
    }
    if cursor.switches.contains(&id) {
        return Ok(());
    }
    let channel = status["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["name"] == "rail")
        .ok_or_else(|| Error::refused("top board has no rail channel"))?;
    // The switch event is its own fact when no ready report exists. Only this
    // proven new top lead writes it; a candidate never sends on rail.
    let link = json!([board, "rail", channel["creation"], channel["head"]]);
    let body = format!(
        "Type: rail\nEvent: top lead switched\nSubject: {}\nLink: {link}\n",
        top["name"].as_str().unwrap_or("top lead")
    );
    if !cursor.charge(folder, 1)? {
        return Ok(());
    }
    participant::Command::Send {
        channel: "rail".into(),
        id: Some(id.clone()),
        kind: Kind::Note,
        reply_to: Vec::new(),
        content_type: None,
        max_bytes: None,
        trace: None,
        json: true,
        body: None,
    }
    .execute_tool(session, Some(body.into_bytes()))?;
    cursor.switches.push(id);
    Ok(())
}

fn note(session: &mut Session, channel: &str, id: String, body: String) -> Result<Value, Error> {
    participant::Command::Send {
        channel: channel.into(),
        id: Some(id),
        kind: Kind::Note,
        reply_to: Vec::new(),
        content_type: None,
        max_bytes: None,
        trace: None,
        json: true,
        body: None,
    }
    .execute_tool(session, Some(body.into_bytes()))
}

fn retirement(
    session: &mut Session,
    top: &Value,
    board: &str,
    fingerprint: &str,
    status: &Value,
    cursor: &mut Cursor,
    ramp_limit: usize,
) -> Result<bool, Error> {
    let Some(retirement) = top.get("retirement") else {
        return Ok(false);
    };
    let expected = format!("Type: ramp\nStep: interrupted switch superseded\n\n{retirement}");
    let hash = ramp_key(top["ramp_id"].as_str().unwrap_or(""), &expected);
    let id = format!("top-retired-{fingerprint}");
    if cursor.switches.contains(&id) {
        cursor.ramps.remove(&hash);
        return Ok(false);
    }
    let matches = |record: &Value| {
        record["sender"] == top["ramp_id"]
            && record["grade"] == "proven"
            && typed::text(record) == expected
    };
    let mut original = None;
    if let Some(source) = cursor.ramps.get(&hash)
        && let (Some(creation), Some(position)) =
            (source["creation"].as_str(), source["position"].as_u64())
    {
        original = records::at_creation(session, "top/ramp", creation, position)?
            .filter(|record| record["id"] == source["id"] && matches(record));
    }
    if original.is_none()
        && let Some(channel) = status["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|channel| channel["name"] == "top/ramp")
    {
        let head = channel["head"].as_u64().unwrap_or(1);
        let floor = channel["floor"]
            .as_u64()
            .unwrap_or(1)
            .max(head.saturating_sub(ramp_limit as u64));
        if let Some(creation) = channel["creation"].as_str() {
            for position in floor..head {
                let record = records::at_creation(session, "top/ramp", creation, position)?;
                if record.as_ref().is_some_and(matches) {
                    original = record;
                    break;
                }
            }
        }
    }
    let source = if let Some(record) = original {
        json!({"creation":record["creation"],"position":record["position"]})
    } else {
        note(
            session,
            "top/ramp",
            format!("retired-switch-note-{fingerprint}"),
            format!("Interrupted switch superseded\n\n{retirement}"),
        )?
    };
    let link = json!([board, "top/ramp", source["creation"], source["position"]]);
    let body = format!(
        "Type: rail\nEvent: interrupted switch superseded\nSubject: {}\nLink: {link}\nCaller: {}\n\n{retirement}",
        retirement["candidate"].as_str().unwrap_or("candidate"),
        retirement["retired_by"]
    );
    note(session, "rail", id.clone(), body)?;
    cursor.switches.push(id);
    cursor.ramps.remove(&hash);
    Ok(true)
}
