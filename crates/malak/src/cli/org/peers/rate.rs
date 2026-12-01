//! A locked rolling-hour ledger survives trimming and reader-seat replacement.

use super::{Context, range, receipt_position, records, state::State, typed};
use malak::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const HOUR: u64 = 3_600_000;

mod cursor;

#[derive(Default, Deserialize, Serialize)]
struct Ledger {
    posts: BTreeMap<String, Vec<Post>>,
    cursor: cursor::Cursor,
}

impl Ledger {
    fn expire(&mut self, now: u64) {
        for posts in self.posts.values_mut() {
            posts.retain(|post| now.saturating_sub(post.at) < HOUR);
        }
        self.posts.retain(|_, posts| !posts.is_empty());
    }
}

#[derive(Deserialize, Serialize)]
struct Post {
    id: String,
    sender: String,
    at: u64,
    creation: String,
    position: u64,
}

pub(super) struct Guard {
    state: State<Ledger>,
    sender: String,
    participant: String,
    retry_at: Option<u64>,
    creation: String,
}

impl Guard {
    pub fn open(context: &mut Context, now: u64) -> Result<Self, Error> {
        let settings = crate::cli::config::Config::read(Some(context.top.config.clone()))?;
        let mut state = State::<Ledger>::open(&settings.board.state, "peers-rate")?
            .ok_or_else(|| Error::refused("another peer post is in progress; retry"))?;
        state.value.expire(now);
        let sender = crate::cli::board_id::read(&context.home)?;
        // One shared cursor recovers every sender's accepted slots. Advancing
        // only the current sender would hide another lead's interrupted write.
        let range = range(&context.top.config)?;
        let mut history = super::history::History::open(&context.roster)?;
        let notes = state.value.cursor.catch_up(
            &range,
            settings.board.rail_sync.catchup_batch.get(),
            now,
            |position| {
                records::at_creation(&mut context.top.session, "peers", &range.creation, position)
            },
        )?;
        for record in notes {
            let at = typed::at_ms(&record);
            if let Some(route) = history.route(&record, &context.roster, &context.leads)
                && !route.sender.owner
            {
                let posts = state.value.posts.entry(route.sender.board).or_default();
                let id = record["id"]
                    .as_str()
                    .ok_or_else(|| Error::unavailable("peer note has no id"))?;
                let author = record["sender"].as_str().unwrap_or("");
                if !posts.iter().any(|post| {
                    post.creation == range.creation
                        && post.position == record["position"].as_u64().unwrap_or(0)
                }) {
                    posts.push(Post {
                        id: id.into(),
                        sender: author.into(),
                        at,
                        creation: range.creation.clone(),
                        position: record["position"]
                            .as_u64()
                            .ok_or_else(|| Error::unavailable("peer note has no position"))?,
                    });
                }
            }
        }
        history.save()?;
        state.save()?;
        let retry_at = state.value.cursor.retry_at(&range);
        Ok(Self {
            state,
            sender,
            participant: context.top.id.to_string(),
            retry_at,
            creation: range.creation,
        })
    }

    pub fn check(&self, id: &str, maximum: usize, now: u64) -> Result<(), Error> {
        let posts = self
            .state
            .value
            .posts
            .get(&self.sender)
            .map_or(&[][..], Vec::as_slice);
        if posts.iter().any(|post| {
            post.id == id && post.sender == self.participant && post.creation == self.creation
        }) {
            return Ok(());
        }
        if let Some(position) = self.retry_at {
            return Err(Error::refused(format!(
                "peers catching up; retry now to continue at peers #{position}"
            )));
        }
        if posts.len() >= maximum {
            let mut times = posts.iter().map(|post| post.at).collect::<Vec<_>>();
            times.sort_unstable();
            let again = times
                .get(posts.len().saturating_sub(maximum))
                .copied()
                .unwrap_or(now)
                .saturating_add(HOUR);
            let at = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(again) * 1_000_000)
                .map_err(|_| Error::unavailable("peer posting time is out of range"))?;
            return Err(Error::refused(format!(
                "peer posting limit reached ({maximum} per hour); may post again {at}"
            )));
        }
        Ok(())
    }

    pub fn accept(
        &mut self,
        id: &str,
        receipt: &Map<String, Value>,
        now: u64,
    ) -> Result<(), Error> {
        let (creation, position) = receipt_position(receipt)?;
        if receipt.get("duplicate").and_then(Value::as_bool) == Some(true) {
            return self.state.save();
        }
        let posts = self
            .state
            .value
            .posts
            .entry(self.sender.clone())
            .or_default();
        if !posts
            .iter()
            .any(|post| post.creation == creation && post.position == position)
        {
            posts.push(Post {
                id: id.into(),
                sender: self.participant.clone(),
                at: now,
                creation,
                position,
            });
        }
        self.state.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_testkit::unix_socket::SocketDir;

    fn guard(count: usize, now: u64) -> (SocketDir, Guard) {
        let root = SocketDir::new().unwrap();
        let mut state = State::<Ledger>::open(root.path(), "peers-rate")
            .unwrap()
            .unwrap();
        state.value.posts.insert(
            "board".into(),
            (0..count)
                .map(|position| Post {
                    id: format!("post-{position}"),
                    sender: "lead".into(),
                    at: 1000,
                    creation: "creation".into(),
                    position: position as u64 + 1,
                })
                .collect(),
        );
        state.value.expire(now);
        (
            root,
            Guard {
                state,
                sender: "board".into(),
                participant: "lead".into(),
                retry_at: None,
                creation: "creation".into(),
            },
        )
    }

    #[test]
    fn the_twenty_first_new_post_is_refused() {
        let (_root, guard) = guard(20, 1001);
        assert!(
            guard
                .check("post-21", 20, 1001)
                .unwrap_err()
                .to_string()
                .contains("20 per hour")
        );
    }

    #[test]
    fn the_oldest_slot_expires_at_the_hour_boundary() {
        let (_root, guard) = guard(20, 1000 + HOUR);
        assert!(guard.check("post-21", 20, 1000 + HOUR).is_ok());
    }

    #[test]
    fn reusing_a_message_id_on_a_replacement_participant_is_a_new_post() {
        let (_root, mut guard) = guard(20, 1001);
        guard.participant = "replacement".into();
        assert!(guard.check("post-0", 20, 1001).is_err());
    }

    #[test]
    fn retrying_an_expired_accepted_post_does_not_take_a_new_slot() {
        let now = 1000 + HOUR;
        let (_root, mut guard) = guard(20, now);
        let receipt = serde_json::json!({
            "creation": "creation",
            "position": 1,
            "duplicate": true,
        });
        guard
            .accept("post-0", receipt.as_object().unwrap(), now)
            .unwrap();
        assert!(guard.check("new-post", 1, now).is_ok());
    }
}
