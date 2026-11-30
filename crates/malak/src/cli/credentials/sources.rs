//! Import only paths named by Malak's existing private registries.

use super::super::{board_id, config, managed_seats};
use malak::Error;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Evidence {
    pub paths: BTreeSet<PathBuf>,
    pub references: BTreeSet<PathBuf>,
    pub role: Option<&'static str>,
    pub owner_reader: Option<Value>,
    pub launch: Option<Value>,
    pub demo_started: bool,
    pub holder_roles: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct Sources {
    pub people: BTreeMap<(String, String), Evidence>,
    pub agent_references: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    pub role_labels: BTreeMap<String, String>,
    pub role_sessions: BTreeMap<String, (u64, u64)>,
}

impl Sources {
    fn add(
        &mut self,
        board: &str,
        id: &str,
        path: &Path,
        reference: &Path,
        role: &'static str,
    ) -> &mut Evidence {
        let item = self.people.entry((board.into(), id.into())).or_default();
        item.paths.insert(path.into());
        item.references.insert(reference.into());
        item.role = Some(role);
        item
    }

    pub fn board(&mut self, board: &config::Board, pin: &str) -> Result<(), Error> {
        let state = &board.state;
        self.add(pin, "lead", &board.lead_seat(), state, "lead");
        self.add(
            pin,
            "lead",
            &board.lead_seat().with_extension("handover"),
            state,
            "lead",
        );
        for path in json_files(&state.join("launches"))? {
            let Some(record) = managed_seats::read::<Value>(&path)? else {
                continue;
            };
            let (Some(id), Some(directory)) = (record["id"].as_str(), record["directory"].as_str())
            else {
                continue;
            };
            if record["board"] != pin || path.file_stem().and_then(|name| name.to_str()) != Some(id)
            {
                continue;
            }
            self.add(
                pin,
                id,
                &Path::new(directory).join("handover"),
                &path,
                "worker",
            );
            let evidence = self.add(pin, id, &Path::new(directory).join("seat"), &path, "worker");
            evidence.launch = Some(record);
        }
        for path in json_files(&state.join("mailbox/readers"))? {
            let Some(record) = managed_seats::read::<Value>(&path)? else {
                continue;
            };
            let Some(id) = record["id"].as_str() else {
                continue;
            };
            if public_pin(&record["board_key"]).as_deref() != Some(pin) {
                continue;
            }
            self.add(
                pin,
                id,
                &path.with_extension("handover"),
                &path,
                "owner reader",
            );
            let evidence = self.add(pin, id, &path.with_extension("seat"), &path, "owner reader");
            evidence.owner_reader = Some(record);
        }
        let roster_path = state.join("org/roster.json");
        if let Some(roster) = managed_seats::read::<Value>(&roster_path)? {
            let top = record_pin(&roster, "top_board_id", "top")?;
            for (role, seats) in roster["seats"].as_object().into_iter().flatten() {
                let key = format!("{top}/{role}");
                self.role_labels.insert(key.clone(), role.clone());
                for seat in seats.as_array().into_iter().flatten() {
                    let (Some(id), Some(path)) = (
                        seat["id"].as_str(),
                        seat["seat"].as_str().or_else(|| seat["handover"].as_str()),
                    ) else {
                        continue;
                    };
                    let target = record_pin(seat, "board_id", "config")?;
                    self.add(&target, id, Path::new(path), &roster_path, "reader")
                        .holder_roles
                        .insert(key.clone());
                }
            }
            for (name, lead) in roster["leads"].as_object().into_iter().flatten() {
                if lead["active"] != true {
                    continue;
                }
                let target = record_pin(lead, "board_id", "config")?;
                let role = format!("lead:{name}");
                let key = format!("{top}/{role}");
                self.role_labels.insert(key.clone(), role);
                self.people
                    .entry((target, "lead".into()))
                    .or_default()
                    .holder_roles
                    .insert(key);
            }
            for (field, prefix) in [
                ("top_lead", "top"),
                ("chief_of_staff", "chief_of_staff"),
                ("candidate", "candidate"),
            ] {
                let holder = &roster[field];
                let Some(name) = holder["name"].as_str() else {
                    continue;
                };
                let role = format!("{prefix}:{name}");
                let key = format!("{top}/{role}");
                self.role_labels.insert(key.clone(), role);
                if let Some(session) = super::links::session(&holder["session"]) {
                    self.role_sessions.insert(key.clone(), session);
                }
                let id = if field == "candidate" {
                    holder["id"].as_str()
                } else {
                    Some("lead")
                };
                if let Some(id) = id {
                    self.people
                        .entry((top.clone(), id.into()))
                        .or_default()
                        .holder_roles
                        .insert(key);
                }
            }
        }

        let guest_path = state.join("guest-inboxes/inboxes.json");
        if let Some(guests) = managed_seats::read::<Vec<Value>>(&guest_path)? {
            for guest in guests {
                let (Some(target), Some(id), Some(path)) = (
                    public_pin(&guest["pin"]),
                    guest["inbox"]
                        .as_str()
                        .and_then(|inbox| inbox.strip_prefix("to/")),
                    guest["seat"]
                        .as_str()
                        .or_else(|| guest["handover"].as_str()),
                ) else {
                    continue;
                };
                self.add(&target, id, Path::new(path), &guest_path, "guest");
            }
        }
        Ok(())
    }

    pub fn agents(&mut self, root: &Path) -> Result<(), Error> {
        for (run_path, run) in super::tokens::controls(root)? {
            let Some(target) = run["config"]
                .as_str()
                .and_then(|path| board_id::read(Path::new(path)).ok())
            else {
                continue;
            };
            for (role, person) in run["enrolled"]
                .as_object()
                .into_iter()
                .flat_map(|people| people.iter())
            {
                let (Some(id), Some(path)) = (
                    person["id"].as_str(),
                    person["seat"]
                        .as_str()
                        .or_else(|| person["handover"].as_str()),
                ) else {
                    continue;
                };
                let started = run["launches"][role]
                    .as_str()
                    .map(Path::new)
                    .map(managed_seats::read::<Value>)
                    .transpose()?
                    .flatten()
                    .is_some_and(|ticket| ticket["used"] == true);
                self.add(
                    &target,
                    id,
                    Path::new(path),
                    &run_path,
                    if person["reader"] == true {
                        "demo reader"
                    } else {
                        "demo agent"
                    },
                )
                .demo_started = started;
            }
        }
        for (file, paths) in managed_seats::agent_paths(root)? {
            for path in paths {
                self.agent_references
                    .entry(path)
                    .or_default()
                    .insert(file.clone());
            }
        }
        Ok(())
    }
}

pub(super) fn json_files(path: &Path) -> Result<Vec<PathBuf>, Error> {
    let Some(directory) = config::open_owned_directory(path, true).map_err(config::io_error)?
    else {
        return Ok(Vec::new());
    };
    let mut paths = Vec::new();
    for entry in directory.entries().map_err(config::io_error)? {
        let entry = entry.map_err(|error| config::io_error(error.into()))?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name.ends_with(".json") && name != "attempts.jsonl" {
            paths.push(path.join(name));
        }
    }
    paths.sort();
    Ok(paths)
}

fn public_pin(value: &Value) -> Option<String> {
    let bytes: Vec<u8> = value
        .as_array()?
        .iter()
        .map(|byte| u8::try_from(byte.as_u64()?).ok())
        .collect::<Option<_>>()?;
    (bytes.len() == 32).then(|| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn record_pin(value: &Value, id: &str, path: &str) -> Result<String, Error> {
    value[id]
        .as_str()
        .filter(|pin| board_id::valid(pin))
        .map(str::to_owned)
        .or_else(|| {
            value[path]
                .as_str()
                .and_then(|path| board_id::read(Path::new(path)).ok())
        })
        .ok_or_else(|| Error::refused("roster role has no verifiable board identity"))
}
