//! Retained routing facts explain old IDs; they never authorise a new send.

use super::{Context, Roster, mentions, range, receipt_position, state::State, typed};
use crate::cli::config::Config;
use malak::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Identity {
    pub id: String,
    pub label: String,
    pub board: String,
    #[serde(default)]
    pub owner: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Route {
    pub id: String,
    digest: String,
    pub sender: Identity,
    pub addressed: Vec<Identity>,
    pub all: bool,
    #[serde(default)]
    pub reply_to: Option<(String, u64)>,
    #[serde(default)]
    pub reminders: BTreeMap<String, Value>,
}

impl Route {
    pub fn make(
        roster: &Roster,
        leads: &mentions::Leads,
        sender: &str,
        id: &str,
        text: &str,
        owner: bool,
    ) -> Result<Self, Error> {
        let targets = mentions::resolve(text, leads)?;
        let identity = |label: &str| -> Result<Identity, Error> {
            let board = if leads.get(label).is_some_and(|id| id.is_lead()) {
                roster.top_board_id.clone()
            } else {
                roster
                    .leads
                    .get(label)
                    .and_then(|lead| lead.board_id.clone())
            }
            .ok_or_else(|| Error::refused("peer identity has no pinned board"))?;
            Ok(Identity {
                id: leads[label].to_string(),
                label: label.into(),
                board,
                owner: false,
            })
        };
        let sender = if owner {
            Identity {
                id: sender.into(),
                label: "owner".into(),
                board: roster
                    .top_board_id
                    .clone()
                    .ok_or_else(|| Error::refused("peer owner has no pinned top board"))?,
                owner: true,
            }
        } else {
            let label = mentions::label(leads, sender)
                .ok_or_else(|| Error::refused("peer writer is not on the roster"))?;
            identity(label)?
        };
        Ok(Self {
            id: id.into(),
            digest: super::hex_digest(text),
            sender,
            addressed: targets
                .names
                .iter()
                .map(|label| identity(label))
                .collect::<Result<_, _>>()?,
            all: targets.all,
            reply_to: None,
            reminders: BTreeMap::new(),
        })
    }

    fn matches(&self, note: &Value) -> bool {
        note["id"] == self.id
            && note["sender"] == self.sender.id
            && self.digest == super::hex_digest(typed::text(note))
    }
    pub fn addresses(&self, board: &str) -> bool {
        self.addressed
            .iter()
            .any(|identity| identity.board == board)
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Archive {
    creation: String,
    routes: BTreeMap<u64, Route>,
    pending: BTreeMap<String, Route>,
}

pub(super) struct History {
    state: State<Archive>,
}

fn key(sender: &str, id: &str) -> String {
    format!("{sender}/{id}")
}

impl History {
    pub fn open(roster: &Roster) -> Result<Self, Error> {
        let config = roster.top_config();
        let settings = Config::read(Some(config.to_owned()))?;
        let mut state = State::<Archive>::open(&settings.board.state, "peers-history")?
            .ok_or_else(|| Error::unavailable("peer routing history is busy; retry"))?;
        let range = range(config)?;
        if state.value.creation != range.creation {
            state.value = Archive {
                creation: range.creation,
                ..Archive::default()
            };
        }
        state
            .value
            .routes
            .retain(|position, _| *position >= range.floor && *position < range.head);
        Ok(Self { state })
    }

    pub fn prepare(&mut self, route: Route) -> Result<(), Error> {
        // Preserve the original intent on an exact-ID retry. The board still
        // checks that all actual headers and bytes agree with the original.
        let key = key(&route.sender.id, &route.id);
        if self
            .state
            .value
            .pending
            .get(&key)
            .is_some_and(|prior| prior.digest != route.digest)
        {
            return Err(Error::refused(
                "peer send ID has an unresolved attempt with different bytes; retry the original or use a new ID",
            ));
        }
        if !self
            .state
            .value
            .routes
            .values()
            .any(|prior| prior.sender.id == route.sender.id && prior.id == route.id)
        {
            self.state.value.pending.entry(key).or_insert(route);
        }
        self.state.save()
    }

    pub fn refused(&mut self, sender: &str, id: &str) -> Result<(), Error> {
        self.state.value.pending.remove(&key(sender, id));
        self.state.save()
    }

    pub fn accept(
        &mut self,
        sender: &str,
        id: &str,
        receipt: &Map<String, Value>,
    ) -> Result<(), Error> {
        let (creation, position) = receipt_position(receipt)?;
        if creation != self.state.value.creation {
            return Err(Error::unavailable("peer creation changed during send"));
        }
        if let Some(route) = self.state.value.pending.remove(&key(sender, id)) {
            self.state.value.routes.entry(position).or_insert(route);
        }
        self.state.save()
    }

    pub fn route(
        &mut self,
        note: &Value,
        roster: &Roster,
        leads: &mentions::Leads,
    ) -> Option<Route> {
        if note["grade"] != "proven"
            || note["kind"] != "note"
            || note["creation"] != self.state.value.creation
        {
            return None;
        }
        let position = note["position"].as_u64()?;
        if let Some(route) = self
            .state
            .value
            .routes
            .get(&position)
            .filter(|route| route.matches(note))
        {
            return Some(route.clone());
        }
        let sender = note["sender"].as_str()?;
        let id = note["id"].as_str()?;
        let mut route = self
            .state
            .value
            .pending
            .remove(&key(sender, id))
            .filter(|route| route.matches(note))
            .or_else(|| Route::make(roster, leads, sender, id, &typed::text(note), false).ok())?;
        route.reply_to = super::reply(note).map(|(creation, position)| (creation.into(), position));
        self.state.value.routes.insert(position, route.clone());
        Some(route)
    }

    pub fn save(&self) -> Result<(), Error> {
        self.state.save()
    }

    pub fn reminder(&mut self, position: u64, board: &str, receipt: &Value) -> Result<(), Error> {
        let header = receipt
            .as_object()
            .ok_or_else(|| Error::unavailable("invalid reminder receipt"))?;
        let (creation, inbox_position) = receipt_position(header)?;
        let route = self
            .state
            .value
            .routes
            .get_mut(&position)
            .filter(|route| !route.all && route.addresses(board))
            .ok_or_else(|| Error::unavailable("reminder has no retained peer route"))?;
        route.reminders.insert(
            board.into(),
            serde_json::json!([board, "lead", creation, inbox_position]),
        );
        self.state.save()
    }

    pub fn reminders(&self, position: u64) -> Option<&BTreeMap<String, Value>> {
        self.state
            .value
            .routes
            .get(&position)
            .map(|route| &route.reminders)
    }

    /// Qualified links only: the existing owner reader need not enumerate peers.
    pub fn owner_replies(&self, board: &str) -> Vec<Value> {
        self.state
            .value
            .routes
            .iter()
            .filter(|(_, route)| !route.sender.owner)
            .filter(|(_, route)| {
                route.reply_to.as_ref().is_some_and(|(creation, parent)| {
                    creation == &self.state.value.creation
                        && self
                            .state
                            .value
                            .routes
                            .get(parent)
                            .is_some_and(|original| original.sender.owner)
                })
            })
            .map(|(position, route)| {
                serde_json::json!({
                    "link": [board, "peers", self.state.value.creation, position],
                    "sender": format!("{} ({})", route.sender.label, route.sender.id),
                })
            })
            .collect()
    }
}

pub(super) fn prepare(
    context: &Context,
    id: &str,
    text: &str,
    reply_to: &[String],
) -> Result<History, Error> {
    let mut history = History::open(&context.roster)?;
    let mut route = Route::make(
        &context.roster,
        &context.leads,
        context.top.id.as_str(),
        id,
        text,
        context.owner,
    )?;
    if let [channel, creation, position] = reply_to
        && channel == "peers"
    {
        route.reply_to = Some((
            creation.clone(),
            position
                .parse()
                .map_err(|_| Error::refused("invalid peer reply position"))?,
        ));
    }
    history.prepare(route)?;
    Ok(history)
}
