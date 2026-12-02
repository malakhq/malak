//! Top-board notices come only from the caller's owner-written org roster.

use super::seats::Reader;
use crate::cli::{
    board_id, board_names, config,
    mailbox::REFRESH,
    participant::{InboxRecord, Session, preview_seat},
};
use malak::{ChannelName, CreationId, Error, ParticipantId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
pub(in crate::cli) struct Shown(BTreeMap<String, (String, u64)>);

impl Shown {
    pub fn is_new(&self, inbox: &str, creation: &str, position: u64) -> bool {
        self.0
            .get(inbox)
            .is_none_or(|(key, through)| key != creation || position > *through)
    }

    pub fn advance(&mut self, inbox: &str, creation: &str, position: u64) {
        self.0
            .insert(inbox.to_owned(), (creation.to_owned(), position));
    }
}

pub(in crate::cli) struct Inbox {
    home: PathBuf,
    pub board: String,
    board_id: String,
    id: ParticipantId,
    attach_wait: Option<Duration>,
}

impl Inbox {
    pub fn key(&self) -> String {
        format!("{}/{}", self.board_id, self.id.inbox())
    }

    fn attach(&self) -> Result<Session, Error> {
        let seat = open_reader(Some(self.home.clone()), self.attach_wait)?
            .open_board(Some(&self.board))?;
        if seat.id != self.id || board_id::read(&seat.config)? != self.board_id {
            return Err(Error::refused("organisation inbox changed identity"));
        }
        Ok(seat.session)
    }

    fn channels(&self) -> [ChannelName; 4] {
        [
            self.id.inbox(),
            "top/leads".parse().unwrap(),
            "cos/ramp".parse().unwrap(),
            "top/ramp".parse().unwrap(),
        ]
    }

    pub fn read(&self, limit: Option<u64>) -> Vec<InboxRecord> {
        let Ok(mut session) = self.attach() else {
            return Vec::new();
        };
        let mut records = Vec::new();
        for channel in self.channels() {
            let remaining = limit.map(|limit| limit.saturating_sub(records.len() as u64));
            if remaining == Some(0) {
                break;
            }
            records.extend(
                session
                    .read_inbox(channel.as_str(), remaining, REFRESH)
                    .unwrap_or_default(),
            );
        }
        for record in &mut records {
            record
                .label
                .insert("board".into(), Value::String(self.board.clone()));
            record
                .label
                .insert("presentation".into(), Value::String("information".into()));
        }
        records
    }

    pub fn for_creation(&self, creation: CreationId) -> Option<(Session, ChannelName)> {
        let mut session = self.attach().ok()?;
        for channel in self.channels() {
            if session.creation_within(channel.clone(), REFRESH).ok() == Some(creation) {
                return Some((session, channel));
            }
        }
        None
    }

    pub fn acknowledge(&self, creation: &str, position: u64, feedback: bool) -> Result<(), Error> {
        let (mut session, channel) = self
            .for_creation(creation.parse()?)
            .ok_or_else(|| Error::refused("organisation channel creation changed"))?;
        session.ack_printed(
            vec![(channel.to_string(), creation.to_owned(), position)],
            feedback,
        )
    }
}

pub(in crate::cli) fn for_lead(config: &Option<PathBuf>) -> Vec<Inbox> {
    find(config, None).into_iter().collect()
}

pub(in crate::cli) fn for_snapshot(config: &Option<PathBuf>, wait: Duration) -> Vec<Inbox> {
    find(config, Some(wait)).into_iter().collect()
}

fn open_reader(config: Option<PathBuf>, wait: Option<Duration>) -> Result<Reader, Error> {
    if wait.is_some() {
        Reader::open_metadata_with_wait(config, wait)
    } else {
        Reader::open(config)
    }
}

fn find(config: &Option<PathBuf>, wait: Option<Duration>) -> Option<Inbox> {
    let reader = open_reader(config.clone(), wait).ok()?;
    if !preview_seat(Some(reader.home.clone())).ok()?.id().is_lead() {
        return None;
    }
    let roster = reader.roster.as_ref()?;
    let home_id = board_id::read(&reader.home).ok()?;
    if !roster.lead(&home_id).is_some_and(|(_, lead)| lead.active) {
        return None;
    }
    let seat = roster
        .seats
        .get(&reader.seat_key)?
        .iter()
        .find(|seat| seat.top && seat.board_id.as_ref() == roster.top_board_id.as_ref())?;
    Some(Inbox {
        home: reader.home,
        board: seat.board.clone(),
        board_id: seat.board_id.clone()?,
        id: seat.id.parse().ok()?,
        attach_wait: wait,
    })
}

pub(in crate::cli) fn for_board(board: &config::Board) -> Vec<Inbox> {
    board_names::list_quiet()
        .unwrap_or_default()
        .into_iter()
        .find(|entry| {
            entry
                .board
                .as_ref()
                .is_ok_and(|settings| settings.state == board.state)
        })
        .map(|entry| for_lead(&Some(entry.path)))
        .unwrap_or_default()
}
