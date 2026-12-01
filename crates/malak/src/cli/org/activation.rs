//! Configurable CLI activation policy; the board's wire authority is unchanged.

use super::seats::{self, Roster};
use crate::cli::{
    board_id,
    config::{Config, io_error},
    output, owner, owner_commands, reader_seats,
};
use malak::{Error, ParticipantId};
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::cli) enum Scope {
    #[default]
    LeadBoard,
    Organisation,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::cli) struct BoardOptions {
    pub sub: Option<usize>,
    pub sub_scope: Option<Scope>,
}

pub(in crate::cli) struct Guard {
    _lock: File,
    state: PathBuf,
    activations: BTreeMap<String, u64>,
    record: bool,
    role: bool,
}

fn metadata(folder: &Directory, filename: &str) -> Result<Option<Value>, Error> {
    match folder.open_file(filename, OFlag::O_RDONLY) {
        Ok(file) => {
            check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
            serde_json::from_reader(file)
                .map(Some)
                .map_err(|error| io_error(error.into()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

fn activations(state: &Path) -> Result<BTreeMap<String, u64>, Error> {
    let folder = Directory::open(state).map_err(io_error)?;
    metadata(&folder, "cli-activations.json")?
        .map(serde_json::from_value)
        .transpose()
        .map(|value| value.unwrap_or_default())
        .map_err(|error| io_error(error.into()))
}

fn report_at(state: &Path, id: &str) -> Result<Option<u64>, Error> {
    let folder = match Directory::open(state).and_then(|root| root.child("launches".as_ref())) {
        Ok(folder) => folder,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    if let Ok(lock) = folder.open_file(&format!("{id}.lock"), OFlag::O_RDONLY)
        && lock.try_lock_shared().is_err()
    {
        return Ok(None);
    }
    let Some(record) = metadata(&folder, &format!("{id}.json"))? else {
        return Ok(None);
    };
    if record["id"] != id || !matches!(record["phase"].as_str(), Some("complete" | "failed")) {
        return Ok(None);
    }
    if record["report_receipt"]["id"].is_string()
        && record["report_receipt"]["creation"].is_string()
        && record["report_receipt"]["position"].is_u64()
    {
        return Ok(record["completed_at_ns"].as_u64());
    }
    Ok(record["report"]["sent_at"][0].as_u64().map(|seconds| {
        seconds
            .saturating_mul(1_000_000_000)
            .saturating_add(record["report"]["sent_at"][1].as_u64().unwrap_or(0))
    }))
}

fn session_ended(person: &Value) -> bool {
    let claim = &person["claim"];
    if claim["state"] != "bound" {
        return false;
    }
    let Some(pid) = claim["session"]["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
    else {
        return false;
    };
    let Some(start) = claim["session"]["start_time"].as_u64() else {
        return false;
    };
    // The board refreshes claim state asynchronously. A dead session cannot
    // keep its active-slot exemption until that next refresh.
    malak_transport_unix::process_identity(pid).is_none_or(|current| current.start_time != start)
}

fn active(
    person: &Value,
    state: &Path,
    issued: &BTreeMap<String, u64>,
    now: u64,
) -> Result<bool, Error> {
    if person["revoked"] == true
        || session_ended(person)
        || owner_commands::grant_end(person).is_some_and(|end| end <= now)
        || matches!(
            person["claim"]["state"].as_str(),
            Some("ended" | "released")
        )
    {
        return Ok(false);
    }
    let id = person["id"]
        .as_str()
        .ok_or_else(|| Error::refused("participant has no ID"))?;
    let activation = issued.get(id).copied().unwrap_or_else(|| {
        person["enrolled_at_ms"]
            .as_u64()
            .unwrap_or(0)
            .saturating_mul(1_000_000)
    });
    Ok(report_at(state, id)?.is_none_or(|at| at < activation))
}

fn roster(config: &Path) -> Result<Option<Roster>, Error> {
    seats::find(config)
}

impl Guard {
    pub fn begin(
        config: Option<PathBuf>,
        target: Option<&ParticipantId>,
        reader: bool,
    ) -> Result<Option<Self>, Error> {
        if target.is_some_and(ParticipantId::is_lead) {
            return Self::lead(config);
        }
        let path = config.map_or_else(crate::cli::config::default_path, Ok)?;
        let path = std::path::absolute(path).map_err(io_error)?;
        let settings = Config::read(Some(path.clone()))?.board;
        let roster = roster(&path)?;
        let (limit, scope) = if let Some(roster) = &roster {
            let scope = match roster.active_limits.sub_scope.as_str() {
                "lead_board" => Scope::LeadBoard,
                "organisation" => Scope::Organisation,
                _ => {
                    return Err(Error::refused(
                        "active_limits.sub_scope must be lead_board or organisation",
                    ));
                }
            };
            if settings
                .active_limits
                .sub
                .is_some_and(|value| value != roster.active_limits.sub)
                || settings
                    .active_limits
                    .sub_scope
                    .is_some_and(|value| value != scope)
            {
                eprintln!(
                    "Warning: organisation roster active_limits.sub={} and sub_scope={} override this board's active_limits settings.",
                    roster.active_limits.sub, roster.active_limits.sub_scope
                );
            }
            (roster.active_limits.sub, scope)
        } else {
            (
                settings.active_limits.sub.unwrap_or(20),
                settings.active_limits.sub_scope.unwrap_or_default(),
            )
        };
        if scope == Scope::Organisation && roster.is_none() {
            return Err(Error::refused(
                "active_limits.sub_scope=organisation requires an organisation roster",
            ));
        }
        // Every org enrol takes the same activation lock, including readers.
        // This always precedes any reader-seats registry lock.
        let lock_state = if let Some(roster) = &roster {
            Config::read(Some(roster.top_config().to_owned()))?
                .board
                .state
        } else {
            settings.state.clone()
        };
        let root = crate::cli::config::private_directory(&lock_state)?;
        let lock = root
            .open_file("active-limits.lock", OFlag::O_RDWR | OFlag::O_CREAT)
            .map_err(io_error)?;
        check_user_permissions(&lock, geteuid().as_raw(), true).map_err(io_error)?;
        lock.lock().map_err(io_error)?;
        let registered_reader = if let Some(id) = target {
            reader_seats::Registry::at(&settings.state)?.contains(id.as_str())
        } else {
            false
        };
        if reader || registered_reader {
            return Ok(Some(Self {
                _lock: lock,
                state: settings.state,
                activations: BTreeMap::new(),
                record: false,
                role: true,
            }));
        }
        let mut boards = vec![path.clone()];
        if scope == Scope::Organisation {
            let roster = roster.as_ref().unwrap();
            boards.push(roster.top_config().to_owned());
            let selected_id = board_id::read(&path)?;
            for lead in roster.leads.values().filter(|lead| lead.active) {
                if lead.board_id.as_deref() == Some(&selected_id) {
                    continue;
                }
                let id = lead
                    .board_id
                    .as_deref()
                    .ok_or_else(|| Error::refused("roster lead has no board ID"))?;
                boards.push(seats::config_for(id, &lead.config)?);
            }
        }
        let mut total = 0;
        let mut existing_active = false;
        let now = output::now_ms();
        let selected_id = board_id::read(&path)?;
        let mut counted = std::collections::BTreeSet::new();
        for board in boards {
            let current_id = board_id::read(&board)?;
            if !counted.insert(current_id.clone()) {
                continue;
            }
            let state = Config::read(Some(board.clone()))?.board.state;
            let readers = reader_seats::Registry::at(&state)?;
            let issued = activations(&state)?;
            let status = owner_commands::status(&mut owner(Some(board.clone()))?, &[])?;
            for person in status["participants"].as_array().into_iter().flatten() {
                let id = person["id"].as_str().unwrap_or("");
                if id == "lead"
                    || readers.contains(id)
                    || roster.as_ref().is_some_and(|roster| {
                        roster.is_top(&current_id)
                            && roster.owner.as_ref().is_some_and(|owner| owner.id == id)
                    })
                {
                    continue;
                }
                let is_active = active(person, &state, &issued, now)?;
                if current_id == selected_id && target.is_some_and(|target| target.as_str() == id) {
                    existing_active = is_active;
                }
                total += usize::from(is_active);
            }
        }
        if !existing_active && total >= limit {
            return Err(Error::refused(format!(
                "active sub limit reached: {total} of {limit} in {} scope (default 20 per lead board)",
                if scope == Scope::Organisation {
                    "organisation"
                } else {
                    "lead_board"
                }
            )));
        }
        Ok(Some(Self {
            _lock: lock,
            state: settings.state.clone(),
            activations: activations(&settings.state)?,
            record: target.is_none() || !existing_active,
            role: false,
        }))
    }

    pub fn record(&mut self, id: &ParticipantId, rekey: bool) -> Result<(), Error> {
        if self.role {
            return Ok(());
        }
        if !self.record && !rekey {
            return Ok(());
        }
        self.activations.insert(
            id.to_string(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Error::unavailable("system clock precedes the epoch"))?
                .as_nanos()
                .try_into()
                .map_err(|_| Error::unavailable("activation timestamp is too large"))?,
        );
        let folder = Directory::open(&self.state).map_err(io_error)?;
        let file = folder
            .open_file("cli-activations.tmp", OFlag::O_WRONLY | OFlag::O_CREAT)
            .map_err(io_error)?;
        file.set_len(0).map_err(io_error)?;
        serde_json::to_writer(&file, &self.activations).map_err(|error| io_error(error.into()))?;
        file.sync_all().map_err(io_error)?;
        folder
            .rename("cli-activations.tmp", "cli-activations.json")
            .map_err(io_error)?;
        folder.sync().map_err(io_error)
    }

    fn lead(config: Option<PathBuf>) -> Result<Option<Self>, Error> {
        let path = std::path::absolute(config.map_or_else(crate::cli::config::default_path, Ok)?)
            .map_err(io_error)?;
        let Some(first) = roster(&path)? else {
            return Ok(None);
        };
        let top_state = Config::read(Some(first.top_config().to_owned()))?
            .board
            .state;
        let folder = crate::cli::config::private_directory(&top_state)?;
        let lock = folder
            .open_file("active-limits.lock", OFlag::O_RDWR | OFlag::O_CREAT)
            .map_err(io_error)?;
        lock.lock().map_err(io_error)?;
        let Some(roster) = roster(&path)? else {
            return Ok(None);
        };
        let active_lead = |config: &Path| -> Result<bool, Error> {
            let status = owner_commands::status(&mut owner(Some(config.to_owned()))?, &[])?;
            Ok(status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|person| {
                    person["id"] == "lead"
                        && person["revoked"] != true
                        && !session_ended(person)
                        && !matches!(
                            person["claim"]["state"].as_str(),
                            Some("ended" | "released")
                        )
                }))
        };
        let top = roster.is_top(&board_id::read(&path)?);
        let limit = if top {
            roster.active_limits.top_lead
        } else {
            roster.active_limits.lead
        };
        let existing = active_lead(&path)?;
        let mut count = usize::from(top && roster.top_lead.is_some() && existing);
        if !top {
            for lead in roster.leads.values().filter(|lead| lead.active) {
                let active = lead
                    .board_id
                    .as_deref()
                    .ok_or_else(|| Error::refused("roster lead has no board ID"))
                    .and_then(|id| seats::config_for(id, &lead.config))
                    .and_then(|config| active_lead(&config));
                count += usize::from(active.unwrap_or(true));
            }
        }
        if limit == 0 || !existing && count >= limit {
            return Err(Error::refused(format!(
                "active {} limit reached: {count} of {limit}",
                if top { "top_lead" } else { "lead" }
            )));
        }
        Ok(Some(Self {
            _lock: lock,
            state: Config::read(Some(path))?.board.state,
            activations: BTreeMap::new(),
            record: false,
            role: true,
        }))
    }
}
