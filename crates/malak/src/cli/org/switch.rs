//! Local switch provenance and the old-session explanation; no core changes.

use super::{records, seats, typed};
use crate::cli::{
    config::{Config, io_error},
    owner, owner_commands,
    participant::{self, Session},
};
use malak::{Error, Kind};
use malak_fs::Directory;
use nix::fcntl::OFlag;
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
pub(in crate::cli) fn publish(config: &Path, session: &mut Session) -> Result<(), Error> {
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
    let settings = Config::read(Some(config.to_owned()))?.board;
    let folder = Directory::open(&settings.state)
        .and_then(|root| root.child("org".as_ref()))
        .map_err(io_error)?;
    let lock = folder
        .open_file("switch-rail.lock", OFlag::O_RDWR | OFlag::O_CREAT)
        .map_err(io_error)?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let mut status = owner_commands::status(&mut owner(Some(config.to_owned()))?, &[])?;
    if !status["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|person| person["id"] == "lead" && person["fingerprint"] == fingerprint)
    {
        return Ok(());
    }
    let id = format!("top-switch-{fingerprint}");
    let messages = records::retained(config, session, &["rail"])?;
    let board = seats::home_label(config)?.0;
    if retirement(config, session, top, &board, fingerprint, &messages)? {
        status = owner_commands::status(&mut owner(Some(config.to_owned()))?, &[])?;
    }
    if messages
        .iter()
        .any(|record| record["id"] == id && typed::fields(record, "rail", "lead").is_some())
    {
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
    participant::Command::Send {
        channel: "rail".into(),
        id: Some(id),
        kind: Kind::Note,
        reply_to: Vec::new(),
        content_type: None,
        max_bytes: None,
        trace: None,
        json: true,
        body: None,
    }
    .execute_tool(session, Some(body.into_bytes()))?;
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
    config: &Path,
    session: &mut Session,
    top: &Value,
    board: &str,
    fingerprint: &str,
    rail: &[Value],
) -> Result<bool, Error> {
    let Some(retirement) = top.get("retirement") else {
        return Ok(false);
    };
    let id = format!("top-retired-{fingerprint}");
    if rail
        .iter()
        .any(|record| record["id"] == id && typed::fields(record, "rail", "lead").is_some())
    {
        return Ok(false);
    }
    let expected = format!("Type: ramp\nStep: interrupted switch superseded\n\n{retirement}");
    let ramp = records::retained(config, session, &["top/ramp"])?;
    let source = if let Some(record) = ramp.iter().find(|record| {
        record["sender"] == top["ramp_id"]
            && record["grade"] == "proven"
            && typed::text(record) == expected
    }) {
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
    note(session, "rail", id, body)?;
    Ok(true)
}
