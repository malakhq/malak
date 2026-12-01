//! Bounded, resumable pulse projection; cache pointers, never note bodies.

use super::{
    ReadSeat, Roster,
    history::{History, Route},
    mentions, records, reply, retained_range,
    state::State,
};
use crate::cli::config::Config;
use malak::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    creation: String,
    next: u64,
    pending: BTreeMap<u64, (Value, Route)>,
}

pub(in crate::cli) struct Projection {
    pub(super) notes: Vec<(Value, Route)>,
    pub(super) catching_up: bool,
}

pub(super) fn load(roster: &Roster, top: &mut ReadSeat) -> Result<Projection, Error> {
    let Some(range) = retained_range(&top.config)? else {
        return Ok(Projection {
            notes: Vec::new(),
            catching_up: false,
        });
    };
    let settings = Config::read(Some(top.config.clone()))?;
    let Some(mut state) = State::<Cursor>::open(&settings.board.state, "peers-pulse")? else {
        return Err(Error::unavailable("peer pulse projection is busy; retry"));
    };
    if state.value.creation != range.creation {
        state.value = Cursor {
            creation: range.creation.clone(),
            next: range.floor,
            pending: BTreeMap::new(),
        };
    }
    state
        .value
        .pending
        .retain(|position, _| *position >= range.floor);
    let start = state.value.next.max(range.floor);
    let end = range
        .head
        .min(start.saturating_add(settings.board.rail_sync.catchup_batch.get() as u64));
    let leads = mentions::leads(roster)?;
    let mut history = History::open(roster)?;
    for position in start..end {
        let Some(note) =
            records::at_creation(&mut top.session, "peers", &range.creation, position)?
        else {
            continue;
        };
        let Some(route) = history.route(&note, roster, &leads) else {
            continue;
        };
        if !route.sender.owner
            && let Some((creation, parent)) = reply(&note)
            && creation == range.creation
            && let Some((_, original)) = state.value.pending.get_mut(&parent)
        {
            original
                .addressed
                .retain(|recipient| recipient.board != route.sender.board);
        }
        state
            .value
            .pending
            .retain(|_, (_, route)| !route.addressed.is_empty());
        if !route.all && !route.addressed.is_empty() {
            let pointer = json!({"creation":range.creation,"position":position,"headers":{"trace":note["headers"]["trace"]}});
            state.value.pending.insert(position, (pointer, route));
        }
    }
    for (position, (_, route)) in &mut state.value.pending {
        if let Some(reminders) = history.reminders(*position) {
            route.reminders.extend(reminders.clone());
        }
    }
    history.save()?;
    state.value.next = end;
    state.save()?;
    Ok(Projection {
        notes: state.value.pending.into_values().collect(),
        catching_up: end < range.head,
    })
}
