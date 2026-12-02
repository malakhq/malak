use super::{Mode, Selection, processes, sources::Sources, tokens};
use crate::cli::{
    board_group, board_id, board_list, board_names, config, managed_seats, output, owner_commands,
    owner_for_board_quiet,
};
use malak::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Plan {
    pub operation: Mode,
    pub boards: Vec<Board>,
    pub stop_sessions: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Board {
    pub name: String,
    pub config: PathBuf,
    pub board_id: Option<String>,
    pub running: bool,
    pub unknown: Option<String>,
    pub credentials: Vec<Credential>,
    pub permits: Vec<tokens::Token>,
    #[serde(skip)]
    pub state: PathBuf,
    #[serde(skip)]
    pub grace_ms: u64,
    #[serde(skip)]
    pub complete_inventory: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Credential {
    pub id: String,
    pub name: String,
    pub role: String,
    pub fingerprint: Option<String>,
    pub revoked: bool,
    pub claim: Value,
    pub connections: u64,
    pub managed_files: Vec<PathBuf>,
    pub unsafe_files: Vec<PathBuf>,
    pub references: Vec<PathBuf>,
    pub action: String,
    pub unknown_holders: String,
    pub processes: Vec<processes::Process>,
    pub repair: Option<Repair>,
    pub restore_session: Option<processes::Process>,
    pub included_because: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Repair {
    pub expected_fingerprint: String,
    pub current_fingerprint: String,
    pub pending_paths: Vec<PathBuf>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Progress {
    pub board_id: String,
    pub participant_id: String,
    pub expected_fingerprint: String,
    pub managed_paths: Vec<PathBuf>,
}

impl Plan {
    pub fn has_changes(&self) -> bool {
        self.boards.iter().any(|board| {
            board.unknown.is_none() && (!board.credentials.is_empty() || !board.permits.is_empty())
        })
    }

    pub fn collect(
        operation: Mode,
        selection: &Selection,
        stop_sessions: bool,
    ) -> Result<Self, Error> {
        Self::collect_inner(operation, selection, stop_sessions, false)
    }

    pub fn collect_for_upgrade(selection: &Selection) -> Result<Self, Error> {
        Self::collect_inner(Mode::Rekey, selection, false, true)
    }

    fn collect_inner(
        operation: Mode,
        selection: &Selection,
        stop_sessions: bool,
        upgrading: bool,
    ) -> Result<Self, Error> {
        let expand =
            operation == Mode::Revoke && selection.everywhere && selection.target.is_some();
        let root = board_list::directory()?;
        let selected = selection
            .config
            .clone()
            .map_or_else(config::default_path, Ok)?;
        let groups = board_names::discover(&root, Some(selected.clone()));
        let mut sources = Sources::default();
        let mut source_errors = Vec::new();
        for group in &groups {
            // A local revoke does not follow foreign roster roles. Unrelated
            // unstarted boards must not block a recipe's single-board cleanup.
            if operation == Mode::Revoke
                && !selection.everywhere
                && !group
                    .configs()
                    .any(|entry| entry.path == selected || board_id::same(&entry.path, &selected))
            {
                continue;
            }
            let entry = group.primary();
            if let Ok(settings) = &entry.board {
                match board_id::from_board(settings).and_then(|pin| sources.board(settings, &pin)) {
                    Ok(()) => (),
                    Err(error) => {
                        source_errors.push(format!("{}: {error}", board_names::name(entry)))
                    }
                }
            }
        }
        if let Err(error) = sources.agents(&root) {
            source_errors.push(error.to_string());
        }
        let mut boards = Vec::new();
        for group in groups {
            if !selection.everywhere
                && !group
                    .configs()
                    .any(|entry| entry.path == selected || board_id::same(&entry.path, &selected))
            {
                continue;
            }
            let entry = group.primary();
            let mut board = Board {
                name: board_names::name(entry),
                config: entry.path.clone(),
                board_id: None,
                running: false,
                unknown: None,
                credentials: Vec::new(),
                permits: Vec::new(),
                state: PathBuf::new(),
                grace_ms: 10000,
                complete_inventory: selection.target.is_none(),
            };
            let collected = (|| {
                let settings = entry.board.as_ref().map_err(Clone::clone)?;
                board.state = settings.state.clone();
                board.grace_ms = settings.caller_policy.stop_sessions_grace_ms;
                let pin = board_id::from_board(settings)?;
                board.board_id = Some(pin.clone());
                board.running = board_group::is_running(settings)?;
                if !source_errors.is_empty() {
                    return Err(Error::unavailable(format!(
                        "managed-source inventory unknown: {}",
                        source_errors.join("; ")
                    )));
                }
                let status = if board.running {
                    owner_commands::status(&mut owner_for_board_quiet(settings)?.0, &[])?
                } else {
                    offline_status(settings, upgrading)?
                };
                if board.running && !upgrading && status["credential_notice_supported"] != true {
                    board.unknown = Some("older board: rotate after it is upgraded".into());
                }
                let managed = managed_seats::load(&settings.state)?;
                let progress =
                    managed_seats::read::<Progress>(&settings.state.join("rekey-progress.json"))?;
                if progress
                    .as_ref()
                    .is_some_and(|progress| progress.board_id != pin)
                {
                    return Err(Error::refused("pending rekey belongs to a different board"));
                }
                let readers: BTreeSet<String> =
                    managed_seats::read(&settings.state.join("reader-seats.json"))?
                        .unwrap_or_default();
                for person in status["participants"]
                    .as_array()
                    .ok_or_else(|| Error::unavailable("participant inventory unavailable"))?
                {
                    let id = person["id"]
                        .as_str()
                        .ok_or_else(|| Error::unavailable("participant ID unavailable"))?;
                    let name = person["name"]
                        .as_str()
                        .ok_or_else(|| Error::unavailable("participant name unavailable"))?;
                    if !expand
                        && selection.target.as_ref().is_some_and(|target| {
                            target != id && (target != name || person["revoked"] == true)
                        })
                    {
                        continue;
                    }
                    let evidence = sources.people.get(&(pin.clone(), id.into()));
                    let fingerprint = person["fingerprint"].as_str().map(str::to_owned);
                    if selection
                        .fingerprint
                        .as_ref()
                        .is_some_and(|expected| Some(expected) != fingerprint.as_ref())
                    {
                        return Err(Error::refused(
                            "participant fingerprint differs from the requested fingerprint",
                        ));
                    }
                    let ended = matches!(
                        person["claim"]["state"].as_str(),
                        Some("released" | "ended")
                    );
                    if operation == Mode::Rekey
                        && selection.lead_only
                        && ended
                        && selection.session.is_none()
                    {
                        return Err(Error::refused(
                            "restoring an ended lead requires --out PATH --session PID",
                        ));
                    }
                    let restore_session = if let Some(pid) = selection.session {
                        if selection.lead_only && !ended {
                            return Err(Error::refused(
                                "session replacement requires an ended lead claim",
                            ));
                        }
                        Some(processes::restoration(pid)?)
                    } else {
                        None
                    };
                    let recorded: Vec<_> = managed.iter().filter(|seat| seat.id == id).collect();
                    let mut paths: BTreeSet<PathBuf> = if recorded.is_empty() {
                        evidence
                            .into_iter()
                            .flat_map(|evidence| {
                                evidence
                                    .paths
                                    .iter()
                                    .filter(|path| path.symlink_metadata().is_ok())
                                    .cloned()
                            })
                            .collect()
                    } else {
                        recorded
                            .into_iter()
                            .filter(|seat| Some(&seat.fingerprint) == fingerprint.as_ref())
                            .map(|seat| seat.path.clone())
                            .collect()
                    };
                    let pending = progress
                        .as_ref()
                        .filter(|progress| progress.participant_id == id);
                    let repair = pending.and_then(|progress| {
                        fingerprint
                            .as_ref()
                            .filter(|current| **current != progress.expected_fingerprint)
                            .map(|current| Repair {
                                expected_fingerprint: progress.expected_fingerprint.clone(),
                                current_fingerprint: current.clone(),
                                pending_paths: progress.managed_paths.clone(),
                            })
                    });
                    if let Some(progress) = pending {
                        paths = progress.managed_paths.iter().cloned().collect();
                    }
                    if let Some(out) = &selection.out {
                        paths.insert(std::path::absolute(out).map_err(config::io_error)?);
                    }
                    let mut unsafe_files = Vec::new();
                    if operation == Mode::Rekey {
                        for path in &paths {
                            if super::execute::file_policy(path)?
                                .is_some_and(|policy| policy.unsafe_access)
                            {
                                unsafe_files.push(path.clone());
                            }
                        }
                    }
                    let references: BTreeSet<_> = evidence
                        .into_iter()
                        .flat_map(|evidence| evidence.references.iter().cloned())
                        .chain(paths.iter().flat_map(|path| {
                            sources
                                .agent_references
                                .get(path)
                                .into_iter()
                                .flatten()
                                .cloned()
                        }))
                        .collect();
                    let revoked = person["revoked"] == true;
                    let action = if revoked {
                        "already revoked; finish cleanup"
                    } else if operation == Mode::Revoke {
                        if id == "lead" {
                            "lead access ends; board identity kept"
                        } else {
                            "revoke access and release claim"
                        }
                    } else if paths.is_empty() {
                        if id == "lead" {
                            "lead access ends; no managed replacement"
                        } else {
                            "revoke access; no managed replacement"
                        }
                    } else if restore_session.is_some() {
                        "replace key and bind the selected native session"
                    } else if repair.is_some() {
                        "fresh confirmed repair of interrupted publication"
                    } else {
                        "rekey managed files; preserve identity and claim"
                    };
                    board.credentials.push(Credential {
                        id: id.into(), name: name.into(), role: evidence.and_then(|evidence| evidence.role).unwrap_or(if readers.contains(id) { "reader" } else { "participant" }).into(),
                        fingerprint, revoked, claim: person["claim"].clone(), connections: person["connections"].as_u64().unwrap_or(0),
                        managed_files: paths.into_iter().collect(), unsafe_files, references: references.into_iter().collect(), action: action.into(),
                        unknown_holders: "all unknown holders and unmanaged copies lose access with no replacement".into(),
                        processes: processes::plan(&person["claim"], evidence, operation == Mode::Revoke, stop_sessions), repair, restore_session, included_because: Vec::new(),
                    });
                }
                board.credentials.sort_by_key(|person| {
                    (
                        progress
                            .as_ref()
                            .is_none_or(|progress| progress.participant_id != person.id),
                        person.id.clone(),
                    )
                });
                if operation == Mode::Rekey
                    && progress.as_ref().is_some_and(|progress| {
                        !board
                            .credentials
                            .iter()
                            .any(|person| person.id == progress.participant_id)
                    })
                {
                    return Err(Error::refused(
                        "another participant has an unfinished rekey; include it in the next plan",
                    ));
                }
                board.permits = tokens::collect(
                    &root,
                    &entry.path,
                    &pin,
                    if expand {
                        None
                    } else {
                        selection.target.as_deref()
                    },
                    operation,
                )?;
                Ok::<_, Error>(())
            })();
            if let Err(error) = collected {
                board.unknown = Some(error.to_string());
                board.credentials.clear();
                board.permits.clear();
            }
            boards.push(board);
        }
        if expand {
            super::links::select(&mut boards, &sources, selection.target.as_deref().unwrap());
        }
        boards.sort_by(|a, b| a.name.cmp(&b.name));
        if boards.is_empty() {
            return Err(Error::refused("no matching board in the owner's inventory"));
        }
        if selection.target.is_some()
            && boards.iter().all(|board| {
                board.unknown.is_none() && board.credentials.is_empty() && board.permits.is_empty()
            })
        {
            return Err(Error::refused(
                if !selection.everywhere && operation == Mode::Revoke {
                    format!(
                        "no active participant named {:?}",
                        selection.target.as_deref().unwrap()
                    )
                } else {
                    "no matching participant in the selected boards".into()
                },
            ));
        }
        Ok(Self {
            operation,
            boards,
            stop_sessions,
        })
    }

    pub fn show(&self, json_output: bool) -> Result<(), Error> {
        if json_output {
            return output::line(format_args!(
                "{}",
                serde_json::to_string(self).map_err(|error| config::io_error(error.into()))?
            ));
        }
        output::result(&format!("Credential {} plan", self.operation.name()))?;
        for board in &self.boards {
            output::result(&format!(
                "{} ({})",
                board.name,
                if board.running { "running" } else { "stopped" }
            ))?;
            if let Some(reason) = &board.unknown {
                output::result(&format!("  Inventory unknown; board skipped: {reason}"))?;
            }
            for credential in &board.credentials {
                output::result(&format!(
                    "  {} {} [{}]: {}",
                    credential.role, credential.name, credential.id, credential.action
                ))?;
                for reason in &credential.included_because {
                    output::result(&format!("    Included: {reason}"))?;
                }
                if let Some(repair) = &credential.repair {
                    output::result(&format!(
                        "    Resume refused: expected {}, current {}. This is a fresh repair plan requiring a new confirmation.",
                        repair.expected_fingerprint, repair.current_fingerprint
                    ))?;
                }
                if let Some(session) = &credential.restore_session {
                    output::result(&format!(
                        "    Restore lead to {}: PID {}, start time {}",
                        session.program,
                        session.pid,
                        session.start_time.unwrap()
                    ))?;
                }
                for path in &credential.managed_files {
                    output::result(&format!(
                        "    {} {}",
                        if self.operation == Mode::Rekey && !credential.revoked {
                            "Rewrite in place:"
                        } else {
                            "Access ends at:"
                        },
                        path.display()
                    ))?;
                }
                for path in &credential.unsafe_files {
                    output::result(&format!(
                        "    Unsafe shared permissions: {} will become 0600 plus its declared reader ACL only",
                        path.display()
                    ))?;
                }
                for path in &credential.references {
                    output::result(&format!(
                        "    Managed reference (same path): {}",
                        path.display()
                    ))?;
                }
                output::result(&format!("    {}", credential.unknown_holders))?;
                if credential.id == "lead"
                    && (self.operation == Mode::Revoke || credential.managed_files.is_empty())
                {
                    output::result(&format!(
                        "    Reissue with malak rekey --lead {} --out PATH --session PID",
                        board.name
                    ))?;
                }
                for process in &credential.processes {
                    output::result(&format!(
                        "    {}: {} on {} ({}, PID {}, start time {}){}",
                        process.action,
                        credential.name,
                        board.name,
                        process.program,
                        process.pid,
                        process
                            .start_time
                            .map_or_else(|| "unknown".into(), |time| time.to_string()),
                        process
                            .reason
                            .as_ref()
                            .map_or_else(String::new, |reason| format!("; {reason}"))
                    ))?;
                }
            }
            output::result(&format!(
                "  permits: {}, session-bound, {}",
                board.permits.len(),
                if self.operation == Mode::Rekey {
                    "kept (copies already fail canonical-path checks)"
                } else {
                    "removed"
                }
            ))?;
            for token in &board.permits {
                output::result(&format!("    {}: {}", token.kind, token.path.display()))?;
                for reason in &token.included_because {
                    output::result(&format!("      Included: {reason}"))?;
                }
            }
        }
        Ok(())
    }
}

fn offline_status(settings: &config::Board, upgrading: bool) -> Result<Value, Error> {
    let people = if upgrading {
        crate::cli::upgrade::inventory::participants(settings)?
    } else {
        malak_core::inspect_participants(&settings.state)?
    };
    let participants = people.into_iter().map(|person| {
        let claim = person.claim.as_ref().map(|claim| json!({"state":claim.state.as_str(),"session":{"pid":claim.session.process.identity.pid,"start_time":claim.session.process.identity.start_time,"program":claim.session.process.program,"folder":claim.session.folder}}));
        json!({"id":person.id.as_str(),"name":person.name.as_str(),"revoked":person.revoked,"fingerprint":person.fingerprint,"connections":0,"claim":claim})
    }).collect::<Vec<_>>();
    Ok(json!({"participants":participants}))
}
