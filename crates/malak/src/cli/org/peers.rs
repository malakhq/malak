//! Peer notes use ordinary top-board messages and recipient-owned local notices.
//! This client convention grants no access and changes no core/wire contract.

use super::{
    records,
    seats::{ReadSeat, Roster},
    typed,
};
use crate::cli::{
    board_names, output,
    participant::{self, Command},
};
use malak::{Error, Kind};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

mod access;
mod history;
mod mentions;
mod projection;
mod rate;
mod receive;
mod state;
use access::{Context, context};
pub(in crate::cli) use access::{check_read, selected_top};

pub(in crate::cli) fn manages_file(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, suffix)| {
        [
            "peers-history",
            "peers-rate",
            "peers-received",
            "peers-pulse",
        ]
        .contains(&stem)
            && ["json", "tmp", "lock"].contains(&suffix)
    })
}

pub(in crate::cli) fn projection(
    roster: &Roster,
    top: &mut ReadSeat,
) -> Result<projection::Projection, Error> {
    projection::load(roster, top)
}

/// The owner reader already has GET access to qualified message links.
pub(in crate::cli) fn owner_replies(roster: &Roster, status: &Value) -> Result<Vec<Value>, Error> {
    if !status["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|channel| channel["name"] == "peers")
    {
        return Ok(Vec::new());
    }
    let board = roster
        .top_board_id
        .as_deref()
        .ok_or_else(|| Error::refused("peer owner replies have no top board ID"))?;
    Ok(history::History::open(roster)?.owner_replies(board))
}

pub(in crate::cli) fn pulse(
    row: &mut Value,
    top: &str,
    roster: &Roster,
    name: &str,
    peers: &projection::Projection,
    local: &[Value],
) -> Result<(), Error> {
    let board = roster
        .leads
        .get(name)
        .and_then(|lead| lead.board_id.as_deref())
        .or(roster.top_board_id.as_deref())
        .ok_or_else(|| Error::refused("peer pulse has no board ID"))?;
    receive::pulse(row, top, board, &peers.notes, local);
    if peers.catching_up {
        row["on"] = Value::String(format!(
            "{}; peers catching up",
            row["on"].as_str().unwrap_or("idle")
        ));
    }
    Ok(())
}

pub(super) fn max_per_hour() -> usize {
    20
}
pub(super) fn nudge_after_ms() -> u64 {
    7_200_000
}

fn top_name(roster: &Roster) -> String {
    board_names::name(&crate::cli::board_group::Entry::read(roster.top.clone()))
}

/// Route only this client's own top-board seat. No lead borrows another's key.
pub(in crate::cli) fn send(mut command: Command, config: Option<PathBuf>) -> Result<(), Error> {
    let Command::Send {
        id,
        kind,
        body,
        max_bytes,
        reply_to,
        trace: requested_trace,
        ..
    } = &mut command
    else {
        unreachable!()
    };
    if *kind != Kind::Note {
        return Err(Error::refused("peers messages must be notes"));
    }
    let bytes = participant::read_body(body.as_deref(), *max_bytes)?;
    if bytes.is_empty() {
        return Err(Error::refused(participant::EMPTY_BODY));
    }
    let mut context = context(config)?;
    mentions::resolve(&String::from_utf8_lossy(&bytes), &context.leads)?;
    let id = id.get_or_insert(participant::random_id()?).clone();
    let mut parent_trace = None;
    if !reply_to.is_empty() {
        let [channel, creation, position] = reply_to.as_slice() else {
            return Err(Error::refused("invalid peer reply address"));
        };
        let position = position
            .parse()
            .map_err(|_| Error::refused("invalid peer reply position"))?;
        if channel != "peers" {
            return Err(Error::refused(
                "a peer reply must link to a retained peer note",
            ));
        }
        let parent = records::at_creation(&mut context.top.session, channel, creation, position)?;
        if parent
            .as_ref()
            .is_none_or(|record| record["kind"] != "note" || record["grade"] != "proven")
        {
            return Err(Error::refused(
                "a peer reply must link to a retained peer note",
            ));
        }
        parent_trace = parent.as_ref().and_then(trace);
    }
    if requested_trace.as_ref().is_none_or(String::is_empty) {
        *requested_trace = parent_trace.or_else(|| {
            Some(hex_digest(format!(
                "{}:{}:{id}",
                context.roster.top_board_id.as_deref().unwrap_or(""),
                context.top.id
            )))
        });
    }
    let now = output::now_ms();
    let mut rate = if context.owner {
        None
    } else {
        let rate = rate::Guard::open(&mut context, now)?;
        rate.check(&id, context.roster.peers_max_per_hour, now)?;
        Some(rate)
    };
    let mut history = history::prepare(&context, &id, &String::from_utf8_lossy(&bytes), reply_to)?;
    let sender = context.top.id.to_string();
    let result = command.execute_on(&mut context.top.session, bytes, |receipt| {
        history.accept(&sender, &id, receipt)?;
        if let Some(rate) = &mut rate {
            rate.accept(&id, receipt, output::now_ms())?;
        }
        Ok(())
    });
    if result
        .as_ref()
        .is_err_and(|error| error.outcome() == malak::Outcome::Refused)
    {
        history.refused(&sender, &id)?;
    }
    result
}

/// Recipient reconciliation is retried on reads, hook polls and watcher ticks.
pub(in crate::cli) fn on_command(config: Option<PathBuf>) -> Option<String> {
    on_command_with_wait(config, None)
}

pub(in crate::cli) fn on_command_with_wait(
    config: Option<PathBuf>,
    wait: Option<Duration>,
) -> Option<String> {
    // Workers and boards without a roster never create bookkeeping files.
    if !participant::preview_seat(config.clone())
        .ok()?
        .id()
        .is_lead()
    {
        return None;
    }
    let (home, _) = super::seats::primary_home(config.clone()).ok()?;
    super::seats::find(&home).ok()??;
    if !crate::cli::caller_policy::bound_lead(&home).ok()? {
        return None;
    }
    let context = access::context_with_wait(config, wait).ok()?;
    receive::sync(context, output::now_ms(), wait)
        .err()
        .map(|error| {
            let notice = format!(
                "Peer notices pending: {error}. The next home read or watcher tick will retry."
            );
            eprintln!("{notice}");
            notice
        })
}

struct Range {
    creation: String,
    floor: u64,
    head: u64,
}

fn range(config: &Path) -> Result<Range, Error> {
    retained_range(config)?
        .ok_or_else(|| Error::refused("top board has no peers channel; run org reseat"))
}

fn retained_range(config: &Path) -> Result<Option<Range>, Error> {
    let status =
        crate::cli::owner_commands::status(&mut crate::cli::owner(Some(config.to_owned()))?, &[])?;
    let Some(channel) = status["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["name"] == "peers")
    else {
        return Ok(None);
    };
    Ok(Some(Range {
        creation: channel["creation"]
            .as_str()
            .ok_or_else(|| Error::unavailable("peers has no creation"))?
            .into(),
        floor: channel["floor"].as_u64().unwrap_or(1),
        head: channel["head"].as_u64().unwrap_or(1),
    }))
}

fn reply(record: &Value) -> Option<(&str, u64)> {
    let reply = &record["headers"]["reply_to"];
    (reply[0] == "peers")
        .then(|| Some((reply[1].as_str()?, reply[2].as_u64()?)))
        .flatten()
}

fn trace(record: &Value) -> Option<String> {
    record["headers"]["trace"].as_str().map(str::to_owned)
}

fn hex_digest(value: impl AsRef<[u8]>) -> String {
    Sha256::digest(value)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn receipt_position(receipt: &Map<String, Value>) -> Result<(String, u64), Error> {
    Ok((
        receipt
            .get("creation")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::unavailable("no peer receipt creation"))?
            .into(),
        receipt
            .get("position")
            .and_then(Value::as_u64)
            .ok_or_else(|| Error::unavailable("no peer receipt position"))?,
    ))
}
