//! Each lead publishes only to its own board; retries reuse deterministic IDs.

use super::{
    Context,
    history::{History, Route},
    range, records, reply,
    state::State,
    top_name, trace, typed,
};
use crate::cli::{
    config::Config,
    participant::{Command, Session},
};
use malak::{Error, Kind, Limits};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

#[derive(Default, Deserialize, Serialize)]
struct Received {
    creation: String,
    next: u64,
    pending: BTreeMap<u64, Note>,
}

#[derive(Deserialize, Serialize)]
struct Note {
    sender: String,
    #[serde(default)]
    addressed: Option<String>,
    at: u64,
    first: String,
    trace: Option<String>,
    nudged: bool,
}

pub(super) fn sync(mut context: Context, now: u64, wait: Option<Duration>) -> Result<(), Error> {
    let settings = Config::read(Some(context.home.clone()))?;
    let Some(mut state) = State::<Received>::open(&settings.board.state, "peers-received")? else {
        return Ok(());
    };
    let range = range(&context.top.config)?;
    if state.value.creation != range.creation {
        state.value = Received {
            creation: range.creation.clone(),
            next: range.floor,
            pending: BTreeMap::new(),
        };
    }
    state
        .value
        .pending
        .retain(|position, _| *position >= range.floor);
    let mut home = Session::open_with_wait(Some(context.home.clone()), wait)?;
    let home_id = crate::cli::board_id::read(&context.home)?;
    let mut history = History::open(&context.roster)?;
    let start = state.value.next.max(range.floor);
    let end = range
        .head
        .min(start.saturating_add(settings.board.rail_sync.catchup_batch.get() as u64));
    for position in start..end {
        let Some(record) =
            records::at_creation(&mut context.top.session, "peers", &range.creation, position)?
        else {
            continue;
        };
        if record["kind"] != "note" || record["grade"] != "proven" {
            continue;
        }
        let Some(route) = history.route(&record, &context.roster, &context.leads) else {
            continue;
        };
        if !route.sender.owner
            && route.sender.board == home_id
            && let Some((creation, parent)) = reply(&record)
            && creation == state.value.creation
        {
            state.value.pending.remove(&parent);
        }
        let text = typed::text(&record);
        let addressed = route.addresses(&home_id);
        let answers_us = if let Some((creation, parent)) = reply(&record) {
            records::at_creation(&mut context.top.session, "peers", creation, parent)?
                .and_then(|parent| history.route(&parent, &context.roster, &context.leads))
                .is_some_and(|parent| !parent.sender.owner && parent.sender.board == home_id)
        } else {
            false
        };
        let note = Note {
            sender: format!("{} ({})", route.sender.label, route.sender.id),
            addressed: route
                .addressed
                .iter()
                .find(|identity| identity.board == home_id)
                .map(|identity| identity.label.clone()),
            at: typed::at_ms(&record),
            first: text.lines().next().unwrap_or("").into(),
            trace: trace(&record),
            nudged: false,
        };
        if addressed || answers_us {
            notice(&mut home, &context, &range.creation, position, &note, false)?;
        }
        if addressed && !route.all {
            state.value.pending.insert(position, note);
        }
        state.value.next = position.saturating_add(1);
        // Persist effects before advancing. A crash before this atomic write
        // retries the same notice ID, which the board deduplicates.
        state.save()?;
    }
    history.save()?;
    state.value.next = end;
    // Replies later in the backlog must be processed before deciding a
    // mention is unanswered. Delay nudges until this snapshot is current.
    if end < range.head {
        return state.save();
    }
    for (position, note) in &mut state.value.pending {
        if !note.nudged && now.saturating_sub(note.at) >= context.roster.peers_nudge_after_ms {
            let receipt = notice(&mut home, &context, &range.creation, *position, note, true)?;
            history.reminder(*position, &home_id, &receipt)?;
            note.nudged = true;
        }
    }
    state.save()
}

fn notice(
    home: &mut Session,
    context: &Context,
    creation: &str,
    position: u64,
    note: &Note,
    reminder: bool,
) -> Result<Value, Error> {
    let key = format!(
        "{}:{creation}:{position}:{}",
        context.roster.top_board_id.as_deref().unwrap_or(""),
        crate::cli::board_id::read(&context.home)?
    );
    let hash = super::hex_digest(key);
    let kind = if reminder { "reminder" } else { "notice" };
    let addressed = note
        .addressed
        .as_ref()
        .map(|label| format!(" to @{label}"))
        .unwrap_or_default();
    let text = notice_text(
        &format!(
            "Peer {kind} from {}{addressed} · {} peers #{position}\n",
            note.sender,
            top_name(&context.roster)
        ),
        &note.first,
        Limits::default().body_bytes,
    );
    Command::Send {
        channel: "lead".into(),
        id: Some(format!("peer-{kind}-{hash}")),
        kind: Kind::Note,
        reply_to: vec!["peers".into(), creation.into(), position.to_string()],
        trace: note.trace.clone(),
        content_type: None,
        max_bytes: None,
        json: true,
        body: None,
    }
    .execute_tool(home, Some(text.into_bytes()))
}

fn notice_text(prefix: &str, first: &str, maximum: usize) -> String {
    let available = maximum.saturating_sub(prefix.len());
    if first.len() <= available {
        return format!("{prefix}{first}");
    }
    let mut end = available.saturating_sub("…".len()).min(first.len());
    while !first.is_char_boundary(end) {
        end -= 1;
    }
    format!("{prefix}{}…", &first[..end])
}

/// The chief sees a pending mention only after its recipient has actually
/// published a reminder. A reply by that recipient removes it immediately.
pub(super) fn outstanding(board: &str, notes: &[(Value, Route)], local: &[Value]) -> Vec<Value> {
    notes
        .iter()
        .filter(|(note, route)| {
            if route.all || !route.addresses(board) {
                return false;
            }
            let Some(creation) = note["creation"].as_str() else {
                return false;
            };
            let Some(position) = note["position"].as_u64() else {
                return false;
            };
            route.reminders.contains_key(board)
                || local.iter().any(|notice| {
                    notice["channel"] == "lead"
                        && notice["sender"] == "lead"
                        && notice["grade"] == "proven"
                        && notice["kind"] == "note"
                        && notice["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("peer-reminder-"))
                        && reply(notice) == Some((creation, position))
                        && trace(notice) == trace(note)
                })
        })
        .map(|(note, _)| note.clone())
        .collect()
}

pub(in crate::cli) fn pulse(
    row: &mut Value,
    top: &str,
    board: &str,
    notes: &[(Value, Route)],
    local: &[Value],
) {
    let pending = outstanding(board, notes, local);
    if pending.is_empty() {
        return;
    }
    let positions = pending
        .iter()
        .map(|note| format!("{top} peers #{}", note["position"]))
        .collect::<Vec<_>>()
        .join(", ");
    row["on"] = json!(format!(
        "{}; unanswered peer mentions: {positions}",
        row["on"].as_str().unwrap_or("idle")
    ));
    if row["colour"] == "green" {
        row["colour"] = json!("yellow");
        row["reason"] = json!("unanswered peer mention");
        row["blocker"] = json!([top, "peers", pending[0]["creation"], pending[0]["position"]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_oversized_first_line_is_shortened_at_a_character_boundary() {
        let text = notice_text("Pointer\n", "你好世界你好世界", 22);
        assert!(text.len() <= 22);
        assert!(text.ends_with('…'));
        assert!(text.starts_with("Pointer\n你好世"));
    }
}
