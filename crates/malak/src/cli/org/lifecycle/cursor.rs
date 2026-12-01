//! Private checkpoints for authenticated source references and publication work.

use super::{
    budget::{self, Budget},
    state,
};
use crate::cli::{org::records, participant::Session};
use malak::Error;
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::cli::org) struct Cursor {
    board: String,
    run: String,
    budget: Budget,
    channels: BTreeMap<String, Position>,
    starts: Vec<Value>,
    reports: BTreeMap<String, Vec<Value>>,
    pub(in crate::cli::org) switches: Vec<String>,
    pub(in crate::cli::org) ramps: BTreeMap<String, Value>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Position {
    creation: String,
    next: u64,
}

impl Cursor {
    pub(super) fn load(folder: &Directory, board: String, run: &str, fresh: bool) -> Self {
        let mut budget = Budget::default();
        let raw = (|| {
            let file = folder.open_file("rail-sync.json", OFlag::O_RDONLY).ok()?;
            budget = Budget::blocked();
            check_user_permissions(&file, geteuid().as_raw(), true).ok()?;
            let value: Value = serde_json::from_reader(file).ok()?;
            if value["board"] == board
                && let Ok(saved) = serde_json::from_value(value["budget"].clone())
            {
                budget = saved;
            }
            Some(value)
        })();
        let saved = (|| {
            if fresh {
                return None;
            }
            let saved: Self = serde_json::from_value(raw?).ok()?;
            (saved.board == board
                && saved.channels.values().all(|position| {
                    position.creation.parse::<malak::CreationId>().is_ok() && position.next > 0
                })
                && saved.starts.iter().all(valid_reference)
                && saved.reports.iter().all(|(worker, sources)| {
                    worker.parse::<malak::ParticipantId>().is_ok()
                        && worker != "lead"
                        && sources.iter().all(valid_reference)
                })
                && saved.ramps.iter().all(|(hash, source)| {
                    hash.len() == 64
                        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                        && source["board"] == board
                        && source["channel"] == "top/ramp"
                        && address(source)
                        && source["id"].is_string()
                }))
            .then_some(saved)
        })();
        let mut result = saved.unwrap_or_else(|| Self {
            board,
            budget,
            ..Self::default()
        });
        if result.run != run {
            result.run = run.to_owned();
            result.channels.clear();
            result.starts.clear();
            result.reports.clear();
        }
        result
    }

    fn channels<'a>(&self, status: &'a Value) -> Vec<(&'a Value, u64)> {
        // Rebuild publication memory before considering any lead source. A
        // partial rail scan must never republish a fact whose note lies later.
        ["rail", "lead", "top/ramp"]
            .into_iter()
            .filter_map(|name| {
                let channel = status["channels"]
                    .as_array()?
                    .iter()
                    .find(|channel| channel["name"] == name)?;
                let floor = channel["floor"].as_u64().unwrap_or(1);
                let head = channel["head"].as_u64().unwrap_or(1);
                let next = self
                    .channels
                    .get(name)
                    .filter(|position| {
                        channel["creation"] == position.creation && position.next <= head
                    })
                    .map_or(floor, |position| position.next.max(floor));
                Some((channel, next))
            })
            .collect()
    }

    pub(super) fn reserve_batch(
        &mut self,
        folder: &Directory,
        status: &Value,
        batch: usize,
    ) -> Result<usize, Error> {
        self.reserve_batch_at(folder, status, batch, budget::now(), budget::allowance())
    }

    fn reserve_batch_at(
        &mut self,
        folder: &Directory,
        status: &Value,
        batch: usize,
        now: u64,
        allowance: u64,
    ) -> Result<usize, Error> {
        let pending = self
            .channels(status)
            .iter()
            .fold(0_u64, |total, (channel, next)| {
                total.saturating_add(channel["head"].as_u64().unwrap_or(1).saturating_sub(*next))
            });
        let count = pending
            .min(batch as u64)
            .min(self.budget.remaining(now, allowance) / 2);
        // Each new rail note can require one additional original GET. Reserve
        // before I/O, including failed attempts, using the previous checkpoint.
        if count > 0 {
            self.budget.reserve(now, allowance, count * 2);
            self.save(folder)?;
        }
        Ok(count as usize)
    }

    pub(in crate::cli::org) fn charge(
        &mut self,
        folder: &Directory,
        calls: u64,
    ) -> Result<bool, Error> {
        if !self
            .budget
            .reserve(budget::now(), budget::allowance(), calls)
        {
            return Ok(false);
        }
        self.save(folder)?;
        Ok(true)
    }

    pub(in crate::cli::org) fn remaining_budget(&mut self) -> u64 {
        self.budget.remaining(budget::now(), budget::allowance())
    }

    pub(super) fn read(
        &mut self,
        session: &mut Session,
        status: &Value,
        batch: usize,
    ) -> Result<Vec<Value>, Error> {
        self.read_with(status, batch, |name, creation, position| {
            records::at_creation(session, name, creation, position)
        })
    }

    fn read_with(
        &mut self,
        status: &Value,
        mut batch: usize,
        mut read: impl FnMut(&str, &str, u64) -> Result<Option<Value>, Error>,
    ) -> Result<Vec<Value>, Error> {
        let mut messages = Vec::new();
        for (channel, next) in self.channels(status) {
            let name = channel["name"].as_str().unwrap();
            let creation = channel["creation"]
                .as_str()
                .ok_or_else(|| Error::unavailable("channel has no creation"))?;
            let head = channel["head"].as_u64().unwrap_or(1);
            if name == "top/ramp" {
                self.ramps
                    .retain(|_, source| source["creation"] == creation);
            }
            let end = head.min(next.saturating_add(batch as u64));
            for position in next..end {
                if let Some(message) = read(name, creation, position)? {
                    messages.push(message);
                }
                batch -= 1;
            }
            self.channels.insert(
                name.to_owned(),
                Position {
                    creation: creation.to_owned(),
                    next: end,
                },
            );
        }
        Ok(messages)
    }

    pub(super) fn processed(&self, fact: &Value) -> bool {
        fact["channel"]
            .as_str()
            .and_then(|name| self.channels.get(name))
            .is_some_and(|position| {
                fact["creation"] == position.creation
                    && fact["position"]
                        .as_u64()
                        .is_some_and(|at| at < position.next)
            })
    }

    pub(super) fn rail_ready(&self, status: &Value) -> bool {
        self.channels(status)
            .iter()
            .filter(|(channel, _)| channel["name"] == "rail")
            .all(|(channel, next)| *next == channel["head"].as_u64().unwrap_or(1))
    }

    pub(super) fn remember_switches(&mut self, messages: &[Value]) {
        for record in messages.iter().filter(|record| record["channel"] == "rail") {
            if crate::cli::org::typed::fields(record, "rail", "lead").is_some()
                && let Some(id) = record["id"]
                    .as_str()
                    .filter(|id| id.starts_with("top-switch-") || id.starts_with("top-retired-"))
                && !self.switches.iter().any(|previous| previous == id)
            {
                self.switches.push(id.to_owned());
            }
        }
    }

    // Source labels are authenticated once at ingestion. Keep only references,
    // classified here after the proven sender/kind checks, for launcher evidence
    // that may arrive after the read position. Core history is immutable while
    // the same board run, channel creation and retained address still exist.
    pub(super) fn remember_sources(&mut self, messages: &[Value]) {
        for fact in messages
            .iter()
            .filter(|fact| fact["channel"] == "lead" && fact["grade"] == "proven")
        {
            let destination = if super::accepted_worker(fact).is_some() {
                &mut self.starts
            } else if fact["kind"] == "report"
                && let Some(sender) = fact["sender"].as_str().filter(|sender| {
                    *sender != "lead" && sender.parse::<malak::ParticipantId>().is_ok()
                })
            {
                self.reports.entry(sender.to_owned()).or_default()
            } else {
                continue;
            };
            let source = reference(fact);
            if !destination.contains(&source) {
                destination.push(source);
            }
        }
    }

    pub(super) fn pending_sources(
        &mut self,
        status: &Value,
        board: &str,
        published: &state::State,
    ) -> Vec<Value> {
        let retained = |source: &Value| {
            status["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|channel| {
                    channel["name"] == "lead"
                        && channel["creation"] == source["creation"]
                        && source["position"].as_u64().is_some_and(|position| {
                            position >= channel["floor"].as_u64().unwrap_or(1)
                                && position < channel["head"].as_u64().unwrap_or(1)
                        })
                })
        };
        let pending = |event: &str, source: &Value| {
            retained(source)
                && !published.contains(
                    event,
                    &serde_json::json!([board, "lead", source["creation"], source["position"]]),
                )
        };
        self.starts.retain(|source| pending("started", source));
        for sources in self.reports.values_mut() {
            sources.retain(|source| pending("finished", source));
        }
        self.reports.retain(|_, sources| !sources.is_empty());
        let fact = |source: &Value, sender: &str, kind: &str| {
            let mut fact = source.clone();
            fact["sender"] = serde_json::json!(sender);
            fact["kind"] = serde_json::json!(kind);
            fact["grade"] = serde_json::json!("proven");
            fact["headers"] = serde_json::json!({"trace":source["trace"]});
            fact
        };
        self.starts
            .iter()
            .map(|source| fact(source, "malakowner", "note"))
            .chain(self.reports.iter().flat_map(|(worker, sources)| {
                sources.iter().map(|source| fact(source, worker, "report"))
            }))
            .collect()
    }

    pub(super) fn remember_ramps(&mut self, messages: &[Value], limit: usize) {
        for record in messages
            .iter()
            .filter(|record| record["channel"] == "top/ramp" && record["grade"] == "proven")
        {
            let text = crate::cli::org::typed::text(record);
            if !text.starts_with("Type: ramp\nStep: interrupted switch superseded\n") {
                continue;
            }
            let Some(sender) = record["sender"].as_str() else {
                continue;
            };
            self.ramps.entry(ramp_key(sender, &text)).or_insert_with(|| serde_json::json!({
                "board":self.board, "channel":"top/ramp", "creation":record["creation"], "position":record["position"], "id":record["id"]
            }));
        }
        while self.ramps.len() > limit {
            let oldest = self
                .ramps
                .iter()
                .min_by_key(|(_, source)| source["position"].as_u64())
                .map(|(hash, _)| hash.clone())
                .unwrap();
            self.ramps.remove(&oldest);
        }
    }

    pub(super) fn save(&self, folder: &Directory) -> Result<(), Error> {
        super::super::state::write(folder, "rail-sync.json", "rail-sync.tmp", self)
    }
}

pub(super) fn reference(fact: &Value) -> Value {
    serde_json::json!({"channel":fact["channel"],"creation":fact["creation"],
        "position":fact["position"],"id":fact["id"],"sent_at":fact["sent_at"],
        "trace":fact["headers"]["trace"]})
}

fn valid_reference(value: &Value) -> bool {
    value["channel"] == "lead"
        && address(value)
        && value["id"].is_string()
        && value["sent_at"].is_array()
}

fn address(value: &Value) -> bool {
    value["creation"]
        .as_str()
        .is_some_and(|creation| creation.parse::<malak::CreationId>().is_ok())
        && value["position"]
            .as_u64()
            .is_some_and(|position| position > 0)
}

pub(in crate::cli::org) fn ramp_key(sender: &str, text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(sender.as_bytes());
    digest.update([0]);
    digest.update(text.as_bytes());
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn oversized_history_resumes_durable_batches_within_half_the_minute_allowance() {
        let root = malak_testkit::unix_socket::SocketDir::new().unwrap();
        let state = match state::State::open(root.path(), 1).unwrap() {
            state::Open::Ready(state) => state,
            _ => panic!("private checkpoint lock"),
        };
        let history = malak::Limits::default().lead_calls_per_minute as u64 + 17;
        let status = serde_json::json!({"channels":[
            {"name":"rail","creation":"a".repeat(32),"floor":1,"head":1},
            {"name":"lead","creation":"c".repeat(32),"floor":1,"head":history+1}
        ]});
        let allowance = budget::allowance();
        let mut now = budget::now();
        let mut seen = BTreeSet::new();
        let mut windows = 1;
        let mut calls = 0_u64;
        let mut failed = false;
        let mut attempts = 0;
        while seen.len() < history as usize {
            attempts += 1;
            assert!(attempts < 100, "cold recovery stopped making progress");
            let mut cursor = Cursor::load(state.folder(), "b".repeat(64), "run", false);
            let batch = cursor
                .reserve_batch_at(state.folder(), &status, 200, now, allowance)
                .unwrap();
            if batch == 0 {
                assert!(calls <= allowance);
                calls = 0;
                now += 60_000;
                windows += 1;
                continue;
            }
            if seen.len() == 200 && !failed {
                assert!(
                    cursor
                        .read_with(&status, batch, |_, _, position| {
                            calls += 1;
                            assert_eq!(position, 201);
                            Err(Error::unavailable("dropped GET"))
                        })
                        .is_err()
                );
                failed = true;
                continue;
            }
            let messages = cursor
                .read_with(&status, batch, |_, _, position| {
                    calls += 1;
                    assert!(
                        seen.insert(position),
                        "a completed prefix was fetched again"
                    );
                    Ok(Some(serde_json::json!({"position":position})))
                })
                .unwrap();
            assert!(messages.len() <= 200);
            cursor.save(state.folder()).unwrap();
        }
        assert!(calls <= allowance);
        assert!(failed);
        assert!(windows > 1);
        assert_eq!(seen.len(), history as usize);
    }
}
