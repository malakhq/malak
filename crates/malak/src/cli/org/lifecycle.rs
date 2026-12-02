//! Publish pending launcher facts only from the current lead's own session.

use super::records;
use crate::cli::{
    config::{Config, io_error},
    owner, owner_commands,
    participant::{self, Command, Session},
};
use malak::{Error, Kind};
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

mod budget;
pub(super) mod cursor;
pub(in crate::cli) mod state;

#[derive(serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::cli) struct Options {
    pub catchup_batch: std::num::NonZeroUsize,
    pub ramp_source_limit: std::num::NonZeroUsize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            catchup_batch: std::num::NonZeroUsize::new(200).unwrap(),
            ramp_source_limit: std::num::NonZeroUsize::new(1_000).unwrap(),
        }
    }
}

static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn notice_once(notice: String) -> Option<String> {
    if WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    eprintln!("{notice}");
    Some(notice)
}

pub(in crate::cli) fn reconcile(config: &Path, session: &mut Session) -> Option<String> {
    match sync(config, session) {
        Ok(Some(reason)) => notice_once(format!(
            "Rail publication paused: {reason}. No lifecycle facts will be replayed until the owner restores this board's publication history."
        )),
        Ok(None) => None,
        Err(error) => notice_once(format!(
            "Rail publication pending: {error}. Source facts remain on the board; the next lead command or watcher tick will retry."
        )),
    }
}

/// A failed publication never interrupts the caller's normal command. Pending
/// facts are durable and the next command or watcher tick tries them again.
pub(in crate::cli) fn on_command(config: Option<PathBuf>) -> Option<String> {
    on_command_with_wait(config, None)
}

pub(in crate::cli) fn on_command_with_wait(
    config: Option<PathBuf>,
    wait: Option<Duration>,
) -> Option<String> {
    let result = (|| {
        let path = if let Some(path) = config {
            let seat = participant::preview_seat(Some(path.clone()))?;
            if !seat.id().is_lead() {
                return Ok(None);
            }
            path
        } else {
            super::seats::primary_home(None)?.0
        };
        let settings = Config::read(Some(path.clone()))?;
        let launches = settings.board.state.join("launches");
        let records = std::fs::read_dir(&launches).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
                    && entry
                        .path()
                        .file_stem()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.parse::<malak::ParticipantId>().is_ok())
            })
        });
        if !records && super::seats::load(&path)?.is_none() {
            return Ok(None);
        }
        if !crate::cli::caller_policy::bound_lead(&path)? {
            return Ok(None);
        }
        let mut session = Session::open_with_wait(Some(path.clone()), wait)?;
        Ok(reconcile(&path, &mut session))
    })();
    let result: Result<Option<String>, Error> = result;
    result.ok().flatten()
}

fn sync(config: &Path, session: &mut Session) -> Result<Option<String>, Error> {
    let seat = participant::preview_seat(Some(config.to_owned()))?;
    if !seat.id().is_lead() {
        return Ok(None);
    }
    let settings = Config::read(Some(config.to_owned()))?.board;
    let status = owner_commands::status(&mut owner(Some(config.to_owned()))?, &[])?;
    let people = status["participants"]
        .as_array()
        .ok_or_else(|| Error::unavailable("no participant metadata"))?;
    if !people
        .iter()
        .any(|person| person["id"] == "lead" && person["claim"]["state"] == "bound")
    {
        return Ok(None);
    }
    let rail_floor = status["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["name"] == "rail")
        .and_then(|channel| channel["floor"].as_u64())
        .unwrap_or(1);
    let mut state = match state::State::open(&settings.state, rail_floor)? {
        state::Open::Ready(state) => state,
        state::Open::Busy => return Ok(None),
        state::Open::Paused(reason) => return Ok(Some(reason.to_owned())),
    };
    let pin = seat
        .board_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut cursor = cursor::Cursor::load(
        state.folder(),
        pin.clone(),
        status["run"]
            .as_str()
            .ok_or_else(|| Error::unavailable("board has no run"))?,
        state.fresh(),
    );
    let batch = cursor.reserve_batch(
        state.folder(),
        &status,
        settings.rail_sync.catchup_batch.get(),
    )?;
    let mut messages = cursor.read(session, &status, batch)?;
    let ramp_limit = settings.rail_sync.ramp_source_limit.get();
    cursor.remember_ramps(&messages, ramp_limit);
    let board = super::seats::home_label(config)?.0;
    remember_rail(session, &board, &mut state, &mut messages)?;
    cursor.remember_sources(&messages);
    cursor.remember_switches(&messages);
    // Every fetched source now has a durable authenticated reference, and all
    // fetched rail notes have rebuilt publication memory. Effects can retry
    // from these references even after advancing this batch's positions.
    cursor.save(state.folder())?;
    if !cursor.rail_ready(&status) {
        return Ok(None);
    }
    super::switch::publish(
        config,
        session,
        &status,
        &mut cursor,
        ramp_limit,
        state.folder(),
    )?;
    let launches =
        match Directory::open(&settings.state).and_then(|root| root.child("launches".as_ref())) {
            Ok(folder) => Some(folder),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(error)),
        };
    let mut workers = Vec::new();
    for person in people
        .iter()
        .filter(|person| person["id"] != "lead" && launches.is_some())
    {
        let Some(id) = person["id"].as_str() else {
            continue;
        };
        let file = match launches
            .as_ref()
            .unwrap()
            .open_file(format!("{id}.json").as_ref(), OFlag::O_RDONLY)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(io_error(error)),
        };
        check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
        let evidence: Value =
            serde_json::from_reader(file).map_err(|error| io_error(error.into()))?;
        if evidence["board"] == pin && evidence["id"] == id && evidence["phase"] != "guest" {
            workers.push((person, evidence));
        }
    }
    for fact in cursor.pending_sources(&status, &board, &state) {
        if !messages.iter().any(|original| {
            original["channel"] == fact["channel"]
                && original["creation"] == fact["creation"]
                && original["position"] == fact["position"]
        }) {
            messages.push(fact);
        }
    }
    let mut pending = Vec::new();
    for (person, evidence) in &workers {
        let id = person["id"].as_str().unwrap();
        for fact in messages.iter().filter(|record| {
            record["channel"] == "lead" && record["grade"] == "proven" && cursor.processed(record)
        }) {
            let accepted = accepted_worker(fact).as_deref() == Some(id);
            let finished = fact["sender"] == id
                && fact["kind"] == "report"
                && ["report", "last_report"]
                    .iter()
                    .any(|field| matches_reference(fact, &evidence[field]))
                || fact["sender"] == id
                    && fact["kind"] == "report"
                    && ["report_receipt", "last_report_receipt"]
                        .iter()
                        .any(|receipt| {
                            ["id", "creation", "position"].iter().all(|field| {
                                !evidence[receipt][field].is_null()
                                    && fact[field] == evidence[receipt][field]
                            })
                        });
            let event = if accepted {
                "started"
            } else if finished {
                "finished"
            } else {
                continue;
            };
            pending.push((event, *person, fact, evidence));
        }
    }
    // All source facts are on this board's lead channel. Catch up in source
    // order so the newest open start also remains the newest on the rail.
    pending.sort_by_key(|(_, _, fact, _)| fact["position"].as_u64());
    for (event, person, fact, evidence) in pending {
        let link = json!([board, "lead", fact["creation"], fact["position"]]);
        if state.contains(event, &link) {
            continue;
        }
        let subject = person["name"]
            .as_str()
            .or_else(|| person["id"].as_str())
            .unwrap();
        let mut body = format!("Type: rail\nEvent: {event}\nSubject: {subject}\nLink: {link}\n");
        if event == "started"
            && let Some(caller) = evidence["caller_notices"].get(fact["id"].as_str().unwrap_or(""))
        {
            body.push_str(&format!("Caller: {caller}\n"));
        }
        let identifier = format!(
            "rail-{event}-{}-{}",
            fact["creation"].as_str().unwrap(),
            fact["position"]
        );
        if !cursor.charge(state.folder(), 1)? {
            break;
        }
        Command::Send {
            channel: "rail".into(),
            id: Some(identifier),
            kind: Kind::Note,
            reply_to: Vec::new(),
            content_type: None,
            max_bytes: None,
            trace: None,
            json: true,
            body: None,
        }
        .execute_tool(session, Some(body.into_bytes()))?;
        state.remember(event, &link);
        state.save()?;
    }

    cursor.pending_sources(&status, &board, &state);
    cursor.save(state.folder())?;
    Ok(None)
}

fn fetch_source(
    session: &mut Session,
    messages: &mut Vec<Value>,
    source: &Value,
) -> Result<(), Error> {
    let (Some(creation), Some(position)) =
        (source["creation"].as_str(), source["position"].as_u64())
    else {
        return Ok(());
    };
    if !messages.iter().any(|fact| {
        fact["channel"] == "lead" && fact["creation"] == creation && fact["position"] == position
    }) && let Some(fact) = records::at_creation(session, "lead", creation, position)?
    {
        messages.push(fact);
    }
    Ok(())
}

fn accepted_id(notice: &str, id: &str) -> bool {
    let notice = notice.strip_prefix("malak:").unwrap_or(notice);
    notice.starts_with(&format!("claim-{id}-")) && notice.ends_with("-accepted")
}

fn accepted_worker(fact: &Value) -> Option<String> {
    if fact["channel"] != "lead"
        || fact["grade"] != "proven"
        || fact["sender"] != "malakowner"
        || fact["kind"] != "note"
    {
        return None;
    }
    let notice = fact["id"].as_str()?;
    let id = notice
        .strip_prefix("malak:")
        .unwrap_or(notice)
        .strip_prefix("claim-")?
        .split_once('-')?
        .0;
    (id.parse::<malak::ParticipantId>().is_ok() && id != "lead" && accepted_id(notice, id))
        .then(|| id.to_owned())
}

fn remember_rail(
    session: &mut Session,
    board: &str,
    state: &mut state::State,
    messages: &mut Vec<Value>,
) -> Result<(), Error> {
    let rails: Vec<_> = messages
        .iter()
        .filter(|fact| fact["channel"] == "rail")
        .cloned()
        .collect();
    let mut changed = false;
    for rail in rails {
        let Some(fields) = super::typed::fields(&rail, "rail", "lead") else {
            continue;
        };
        let Some(event) = fields
            .get("Event")
            .filter(|event| matches!(event.as_str(), "started" | "finished"))
        else {
            continue;
        };
        let Some(link) = fields
            .get("Link")
            .and_then(|link| serde_json::from_str::<Value>(link).ok())
        else {
            continue;
        };
        if !super::rail::valid_link(&link)
            || link[0] != board
            || link[1] != "lead"
            || state.contains(event, &link)
        {
            continue;
        }
        let source = json!({"creation":link[2],"position":link[3]});
        fetch_source(session, messages, &source)?;
        let mut projection = vec![rail];
        projection.extend(
            messages
                .iter()
                .filter(|fact| {
                    fact["channel"] == link[1]
                        && fact["creation"] == link[2]
                        && fact["position"] == link[3]
                })
                .cloned(),
        );
        if super::rail::retained_projection(board, &projection)
            .iter()
            .any(|item| item["type"] == "rail")
        {
            changed |= state.remember(event, &link);
        }
    }
    if changed {
        state.save()?;
    }
    Ok(())
}

fn matches_reference(fact: &Value, reference: &Value) -> bool {
    ["channel", "creation", "position", "id", "sent_at"]
        .iter()
        .all(|field| !reference[field].is_null() && fact[field] == reference[field])
        && fact["headers"]["trace"] == reference["trace"]
}
