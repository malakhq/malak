//! Short-lived local authorisations for the children of a confirmed recipe.
use super::*;
use malak::{Grant, ParticipantId};
use malak_fs::{Directory, trusted_parent};
use std::{collections::BTreeMap, fs::File};

pub(in crate::cli) type Plan = Vec<PlanRole>;
#[derive(Clone, Deserialize, Serialize)]
pub(in crate::cli) struct PlanRole {
    pub role: String,
    pub boards: Vec<PathBuf>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub reader: bool,
    #[serde(default)]
    pub additional_grants: Vec<String>,
}
#[derive(Deserialize, Serialize)]
struct Permit {
    path: PathBuf,
    issuer: PathBuf,
    #[serde(default)]
    issuer_board_id: Option<String>,
    #[serde(default)]
    board_ids: BTreeMap<PathBuf, String>,
    session: SessionIdentity,
    run: SessionIdentity,
    expires: u64,
    caller: Value,
    role: PlanRole,
    used: BTreeMap<PathBuf, String>,
    #[serde(default)]
    issued_ids: BTreeMap<PathBuf, String>,
    #[serde(default)]
    child_actions: std::collections::BTreeSet<String>,
}
pub(super) fn exact(pid: u32) -> Option<SessionIdentity> {
    malak_transport_unix::starting_session_at(pid).map(|s| SessionIdentity {
        pid: s.process.identity.pid,
        start_time: s.process.identity.start_time,
    })
}

pub(in crate::cli) fn cleanup_run(config: Option<&Path>) {
    super::actions::cleanup_account();
    let mut paths = board_names::list_quiet()
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    if let Some(config) = config {
        paths.push(config.to_owned());
    }
    for config in paths {
        super::actions::cleanup(&config);
        let Ok(root) = folder(&config, false) else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file) = std::fs::File::open(entry.path()) else {
                continue;
            };
            if check_user_permissions(&file, geteuid().as_raw(), true).is_err() {
                continue;
            }
            let Ok(permit) = serde_json::from_reader::<_, Permit>(file) else {
                continue;
            };
            if permit.path == entry.path()
                && permit.run.pid == std::process::id()
                && exact(permit.run.pid) == Some(permit.run)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}
pub(super) fn folder(config: &Path, create: bool) -> Result<PathBuf, Error> {
    let settings = Config::read(Some(config.to_owned()))?.board;
    let root = if create {
        super::super::config::private_directory(&settings.state)?
    } else {
        super::super::config::open_owned_directory(&settings.state, true)
            .map_err(io_error)?
            .ok_or_else(|| io_error(std::io::ErrorKind::NotFound.into()))?
    };
    let folder = if create {
        root.child_or_create("caller-permits".as_ref())
            .map_err(io_error)?
            .0
    } else {
        root.child("caller-permits".as_ref()).map_err(io_error)?
    };
    check_user_permissions(folder.file(), geteuid().as_raw(), true).map_err(io_error)?;
    Ok(settings.state.join("caller-permits"))
}
pub(super) fn write(file: &mut File, permit: &impl Serialize) -> Result<(), Error> {
    use std::io::{Seek, SeekFrom};
    file.set_len(0).map_err(io_error)?;
    file.seek(SeekFrom::Start(0)).map_err(io_error)?;
    serde_json::to_writer(&mut *file, permit).map_err(|error| io_error(error.into()))?;
    file.sync_all().map_err(io_error)
}
pub(super) fn issue(
    caller: &Caller,
    request: &Request,
    plan: &Plan,
) -> Result<BTreeMap<String, PathBuf>, Error> {
    let mut result = BTreeMap::new();
    if plan.is_empty() {
        return Ok(result);
    }
    let minutes = Config::read(Some(request.config.clone()))?
        .board
        .caller_policy
        .reader_permit_minutes;
    let run = std::env::var("MALAK_CALLER_RUN")
        .ok()
        .and_then(|value| value.parse().ok())
        .and_then(exact)
        .ok_or_else(|| Error::refused("reader authorisation has no live recipe run"))?;
    for role in plan {
        if role.boards.is_empty() || result.contains_key(&role.role) {
            return Err(Error::refused("reader plan has an empty or duplicate role"));
        }
        if role.reader && role.role == "registration" {
            return Err(Error::refused(
                "reader registration requires an organisation role",
            ));
        }
        if role.reader && !role.additional_grants.is_empty() {
            return Err(Error::refused("reader plans cannot add worker grants"));
        }
        super::super::grant(&role.additional_grants)?;
        if !matches!(caller.actor, Actor::Owner)
            && role
                .boards
                .iter()
                .any(|board| !same_board(board, &request.config))
        {
            return Err(Error::refused(
                "a lead cannot authorise a foreign-board registration",
            ));
        }
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| Error::unavailable("generate caller permit"))?;
        let name = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            + ".json";
        let root = folder(&request.config, true)?;
        let directory = Directory::open(&root).map_err(io_error)?;
        let mut file = directory
            .open_file(&name, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)
            .map_err(io_error)?;
        let path = root.join(name);
        let permit = Permit {
            path: path.clone(),
            issuer: request.config.clone(),
            issuer_board_id: super::super::board_id::read(&request.config).ok(),
            board_ids: role
                .boards
                .iter()
                .filter_map(|path| {
                    super::super::board_id::read(path)
                        .ok()
                        .map(|id| (path.clone(), id))
                })
                .collect(),
            session: caller.session,
            run,
            expires: super::super::output::now_ms().saturating_add(minutes * 60_000),
            caller: caller.snapshot.clone(),
            role: role.clone(),
            used: BTreeMap::new(),
            issued_ids: BTreeMap::new(),
            child_actions: Default::default(),
        };
        write(&mut file, &permit)?;
        result.insert(role.role.clone(), path);
    }
    Ok(result)
}

pub(super) fn open_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<(File, T), Error> {
    let (parent, name) = trusted_parent(path, geteuid().as_raw()).map_err(io_error)?;
    let mut file = parent
        .open_file(
            name.to_str()
                .ok_or_else(|| Error::refused("invalid caller permit path"))?,
            OFlag::O_RDWR,
        )
        .map_err(io_error)?;
    check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
    file.lock().map_err(io_error)?;
    let record = serde_json::from_reader(&mut file)
        .map_err(|_| Error::refused("invalid private caller permit"))?;
    Ok((file, record))
}

fn open(path: &Path, caller: &Caller) -> Result<(File, Permit), Error> {
    let (file, mut permit) = open_record::<Permit>(path)?;
    if permit.path != path || path.parent() != Some(folder(&permit.issuer, false)?.as_path()) {
        return Err(Error::refused("copied reader permit refused"));
    }
    let current = super::super::board_id::read(&permit.issuer)?;
    if permit
        .issuer_board_id
        .as_ref()
        .is_some_and(|id| *id != current)
    {
        return Err(Error::refused("caller permit issuing board ID changed"));
    }
    permit.issuer_board_id = Some(current);
    if permit.session != caller.session {
        return Err(Error::refused(
            "reader permit belongs to a different native session",
        ));
    }
    if exact(permit.run.pid) != Some(permit.run) || super::super::output::now_ms() >= permit.expires
    {
        return Err(Error::refused(
            "reader permit expired when its recipe run ended or its time limit elapsed",
        ));
    }
    Ok((file, permit))
}

/// A finite permit retains the caller captured at confirmation. Its child
/// verifies the native session and live issuing run without binding a Seat.
pub(in crate::cli) fn capture_enrol(target: &Path, command: Vec<String>) -> Result<Caller, Error> {
    let Some(path) = std::env::var_os("MALAK_CALLER_PERMIT").map(PathBuf::from) else {
        return capture(target, None, command);
    };
    let process = malak_transport_unix::local_session_process()
        .ok_or_else(|| Error::refused("cannot identify the local caller session"))?;
    let session = SessionIdentity {
        pid: process.identity.pid,
        start_time: process.identity.start_time,
    };
    let mut caller = Caller {
        snapshot: json!({"session":session,"participant":null,"home_board":null,"cwd":std::env::current_dir().map_err(io_error)?,"command":command}),
        session,
        actor: Actor::InvalidSeat,
    };
    if super::demo::is_registration(&path) {
        return match super::demo::caller(&path) {
            Ok(snapshot) => {
                caller.snapshot = snapshot;
                Ok(caller)
            }
            Err(_) => capture(target, None, command),
        };
    }
    if let Ok((_, permit)) = open(&path, &caller) {
        caller.snapshot = permit.caller;
    }
    Ok(caller)
}

/// The already-confirmed registration plan also permits read-only inspection
/// of its named participants, lead binding, and helper/reader channels.
pub(super) fn metadata(caller: &Caller, target: &Path) -> Result<Option<MetadataScope>, Error> {
    let mut paths = std::env::var("MALAK_CALLER_PERMITS")
        .ok()
        .and_then(|value| serde_json::from_str::<BTreeMap<String, PathBuf>>(&value).ok())
        .unwrap_or_default()
        .into_values()
        .collect::<Vec<_>>();
    if let Some(path) = std::env::var_os("MALAK_CALLER_PERMIT") {
        paths.push(path.into());
    }
    let mut snapshot = None;
    let mut names = vec!["lead".into()];
    let mut all_channels = Vec::new();
    for path in paths {
        let Ok((_, permit)) = open(&path, caller) else {
            continue;
        };
        if !permit
            .role
            .boards
            .iter()
            .any(|board| same_board(board, target))
            && !same_board(&permit.issuer, target)
        {
            continue;
        }
        snapshot = Some(permit.caller);
        names.extend(permit.role.name);
        names.extend(permit.used.values().cloned());
        names.extend(permit.issued_ids.values().cloned());
        let channels = if permit.role.role == "registration" {
            if permit.role.reader {
                vec!["lead", "to/@id"]
            } else {
                vec![
                    "lead",
                    "questions",
                    "orders",
                    "relay/*",
                    "to/@id",
                    "selftest/@id",
                ]
            }
        } else if same_board(&permit.issuer, target) {
            vec![
                "lead",
                "to/@id",
                "questions",
                "rail",
                "briefs",
                "calls",
                "top/leads",
                "peers",
                "top/ramp",
                "cos/ramp",
            ]
        } else {
            vec![
                "lead",
                "to/*",
                "questions",
                "rail",
                "briefs",
                "calls",
                "relay/*",
            ]
        };
        all_channels.extend(channels.into_iter().map(str::to_owned));
        let extra = super::super::grant(&permit.role.additional_grants)?;
        all_channels.extend(super::grant_rules(&extra).into_keys().map(str::to_owned));
    }
    Ok(snapshot.map(|snapshot| (snapshot, names, all_channels)))
}

pub(in crate::cli) fn finish_registration(config: &Path, id: &ParticipantId) -> Result<(), Error> {
    let Some(path) = std::env::var_os("MALAK_CALLER_PERMIT").map(PathBuf::from) else {
        return Ok(());
    };
    if super::demo::is_registration(&path) {
        return Ok(());
    }
    let caller = capture_enrol(config, std::env::args().collect())?;
    let (mut file, mut permit) = open(&path, &caller)?;
    let board = permit
        .used
        .keys()
        .find(|board| same_board(board, config))
        .cloned()
        .ok_or_else(|| Error::refused("registration permit has no consumed board"))?;
    if permit.issued_ids.insert(board, id.to_string()).is_some() {
        return Err(Error::refused("registration already completed"));
    }
    write(&mut file, &permit)
}

pub(in crate::cli) fn authorise_exit(
    config: Option<PathBuf>,
    id: &str,
    path: &str,
    trace: &str,
    launcher: u32,
) -> Result<Value, Error> {
    let config = std::path::absolute(config.map_or_else(super::super::config::default_path, Ok)?)
        .map_err(io_error)?;
    let caller = capture_enrol(&config, std::env::args().collect())?;
    let request = Request {
        effect: Effect::Changes,
        config: config.clone(),
        operation: "authorise worker exit".into(),
        participant: id.into(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    };
    let result: Result<Value, Error> = (|| {
        if nix::unistd::getppid().as_raw() as u32 != launcher {
            return Err(Error::refused(
                "worker exit authority requires the invoking launcher",
            ));
        }
        let launcher =
            exact(launcher).ok_or_else(|| Error::refused("worker launcher has ended"))?;
        if id == "lead" {
            return Err(Error::refused(
                "worker exit authority cannot target the lead",
            ));
        }
        let path = std::path::absolute(path).map_err(io_error)?;
        let mut registered = false;
        if let Some(permit_path) = std::env::var_os("MALAK_CALLER_PERMIT").map(PathBuf::from)
            && let Ok((mut file, mut permit)) = open(&permit_path, &caller)
            && !permit.role.reader
            && permit
                .issued_ids
                .iter()
                .any(|(board, issued)| same_board(board, &config) && issued == id)
        {
            let key = format!("authorise exit:{}:{}", id, path.display());
            if !permit.child_actions.insert(key) {
                return Err(Error::refused(
                    "worker exit authority was already issued for this run",
                ));
            }
            write(&mut file, &permit)?;
            registered = true;
        }
        let native;
        let issuer = if registered {
            &caller
        } else {
            native = capture(&config, None, std::env::args().collect())?;
            check(&native, &request)?;
            let status = owner_commands::status(&mut owner(Some(config.clone()))?, &[("id", id)])?;
            if status["participants"]
                .as_array()
                .is_none_or(|people| people.is_empty())
            {
                return Err(Error::refused("worker exit participant is missing"));
            }
            &native
        };
        let path = super::actions::issue_exit(issuer, &config, id, &path, trace, launcher)?;
        Ok(json!({"permit":path}))
    })();
    if let Err(error) = &result {
        audit(&request, &caller.snapshot, false, &error.to_string())?;
    }
    result
}

/// Complete only the exact stock grant and helper channels for the participant
/// this registration actually issued. These are separate single-use actions.
pub(super) fn child(
    caller: &Caller,
    request: &Request,
    actual: &Value,
) -> Result<Option<Authorisation>, Error> {
    let mut paths = std::env::var("MALAK_CALLER_PERMITS")
        .ok()
        .and_then(|value| serde_json::from_str::<BTreeMap<String, PathBuf>>(&value).ok())
        .unwrap_or_default()
        .into_values()
        .collect::<Vec<_>>();
    if let Some(path) = std::env::var_os("MALAK_CALLER_PERMIT") {
        paths.push(path.into());
    }
    child_with_paths(caller, request, actual, paths)
}

fn child_with_paths(
    caller: &Caller,
    request: &Request,
    actual: &Value,
    paths: Vec<PathBuf>,
) -> Result<Option<Authorisation>, Error> {
    for path in paths {
        let Ok((mut file, mut permit)) = open(&path, caller) else {
            continue;
        };
        let Some((board, id)) = permit
            .issued_ids
            .iter()
            .find(|(board, _)| same_board(board, &request.config))
        else {
            continue;
        };
        let id = id.parse::<ParticipantId>()?;
        let name = &permit.used[board];
        // Old generic reader permits must never complete as worker permits.
        if permit.role.role == "registration" && permit.role.reader {
            continue;
        }
        let mode = if permit.role.role == "registration" {
            "worker"
        } else if permit.role.role.starts_with("candidate:") && same_board(board, &permit.issuer) {
            "candidate"
        } else if same_board(board, &permit.issuer) {
            "t4"
        } else if permit.role.role.starts_with("top:")
            || permit.role.role.starts_with("chief_of_staff:")
        {
            "t3-top"
        } else {
            "t3"
        };
        let final_grant = match mode {
            "worker" => {
                let mut rules = vec![
                    "lead:send".into(),
                    "relay/*:send".into(),
                    "questions:send".into(),
                    "orders:read,get,ack".into(),
                    format!("to/{id}:read,get,ack"),
                    format!("selftest/{id}:send,read,ack"),
                ];
                rules.extend(permit.role.additional_grants.iter().cloned());
                super::super::grant(&rules)?
            }
            mode => expected(mode, &id)?,
        };
        let allowed = match request.operation.as_str() {
            "grant" => {
                request.participant == id.as_str()
                    && *actual == super::grant_parameters(&final_grant)
            }
            "revoke" => request.participant == id.as_str(),
            "channel create" => {
                actual.is_null()
                    && (request.participant == format!("to/{id}")
                        || mode == "worker"
                            && (request.participant == format!("relay/{name}")
                                || request.participant == format!("selftest/{id}")))
            }
            _ => false,
        };
        if !allowed {
            continue;
        }
        let key = format!(
            "{}:{}:{}",
            super::super::board_id::read(&request.config)?,
            request.operation,
            request.participant
        );
        if !permit.child_actions.insert(key) {
            let error = Error::refused("registration child action permit was already used");
            audit(request, &permit.caller, false, &error.to_string())?;
            return Err(error);
        }
        write(&mut file, &permit)?;
        audit(
            request,
            &permit.caller,
            true,
            "consumed exact registration child action",
        )?;
        return Ok(Some(Authorisation {
            config: request.config.clone(),
            recipe: request.operation.clone(),
            name: request.participant.clone(),
            caller: permit.caller,
            authority: "registration child action permit",
            permits: Default::default(),
        }));
    }
    Ok(None)
}

fn own_reader_role(
    caller: &Caller,
    roster: &super::super::org::seats::Roster,
) -> Result<Option<String>, Error> {
    let Actor::Lead { home, bound: true } = &caller.actor else {
        return Ok(None);
    };
    let home_id = super::super::board_id::read(home)?;
    Ok(if roster.is_top(&home_id) {
        roster
            .top_lead
            .as_ref()
            .filter(|top| same(&top["session"], caller.session))
            .and_then(|top| top["name"].as_str())
            .map(|name| format!("top:{name}"))
    } else {
        roster
            .lead(&home_id)
            .filter(|(_, lead)| lead.active)
            .map(|(name, _)| format!("lead:{name}"))
    })
}

/// The owner-written roster already authorises an active lead to retire only
/// its own old reader rows before replacing them. Reading a peer never confers
/// this right; both the home role and exact receiving-board row must match.
pub(super) fn retire_reader(
    caller: &Caller,
    request: &Request,
) -> Result<Option<Authorisation>, Error> {
    if request.operation != "revoke" {
        return Ok(None);
    }
    let Actor::Lead { home, bound: true } = &caller.actor else {
        return Ok(None);
    };
    let Some(roster) = super::super::org::seats::find(home)? else {
        return Ok(None);
    };
    let Some(role) = own_reader_role(caller, &roster)? else {
        return Ok(None);
    };
    let target_id = super::super::board_id::read(&request.config)?;
    if !roster.is_top(&target_id) && !roster.lead(&target_id).is_some_and(|(_, lead)| lead.active) {
        return Ok(None);
    }
    if !roster.seats.get(&role).into_iter().flatten().any(|seat| {
        seat.id == request.participant && seat.board_id.as_deref() == Some(target_id.as_str())
    }) {
        return Ok(None);
    }
    let home_request = Request {
        effect: Effect::Changes,
        config: home.clone(),
        operation: "retire own roster reader".into(),
        participant: request.participant.clone(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    };
    let mut proof = check(caller, &home_request)?;
    audit(
        request,
        &caller.snapshot,
        true,
        &format!("owner-written roster {} seats.{role}", roster.top.display()),
    )?;
    proof.config = request.config.clone();
    proof.recipe = request.operation.clone();
    Ok(Some(proof))
}

pub(super) fn roster_metadata(
    caller: &Caller,
    target: &Path,
) -> Result<Option<MetadataScope>, Error> {
    let Actor::Lead { home, bound: true } = &caller.actor else {
        return Ok(None);
    };
    let Some(roster) = super::super::org::seats::find(home)? else {
        return Ok(None);
    };
    let Some(role) = own_reader_role(caller, &roster)? else {
        return Ok(None);
    };
    let target_id = super::super::board_id::read(target)?;
    if !roster.is_top(&target_id) && !roster.lead(&target_id).is_some_and(|(_, lead)| lead.active) {
        return Ok(None);
    }
    let ids = roster
        .seats
        .get(&role)
        .into_iter()
        .flatten()
        .filter(|seat| seat.board_id.as_deref() == Some(target_id.as_str()))
        .map(|seat| seat.id.clone())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(None);
    }
    // Replacement needs only these exact old rows. It does not turn a T3/T4
    // read grant into another participant's key or a foreign inventory view.
    Ok(Some((caller.snapshot.clone(), ids, vec![])))
}

/// All CLI ENROL paths pass here. A recipe permit is narrow, local, bound to
/// the original native caller, and consumed once per named receiving board.
pub(in crate::cli) fn enrol(
    caller: &Caller,
    request: &Request,
    reader: bool,
    grant: &Grant,
    consume: bool,
) -> Result<Option<String>, Error> {
    let Some(path) = std::env::var_os("MALAK_CALLER_PERMIT").map(PathBuf::from) else {
        check(caller, request)?;
        return Ok(None);
    };
    if super::demo::is_registration(&path) {
        let result = super::demo::enrol(&path, request, reader, grant, consume);
        if let Err(error) = &result {
            audit(request, &caller.snapshot, false, &error.to_string())?;
        }
        return result;
    }
    let result: Result<Option<String>, Error> = (|| {
        let (mut file, mut permit) = open(&path, caller)?;
        let board = registration(&permit, request, reader, grant)?;
        if consume {
            permit.board_ids.insert(
                board.clone(),
                super::super::board_id::read(&request.config)?,
            );
            permit
                .used
                .insert(board.clone(), request.participant.clone());
            write(&mut file, &permit)?;
        }
        let mode = if !reader || permit.role.role == "registration" {
            None
        } else if permit.role.role.starts_with("candidate:") && same_board(&board, &permit.issuer) {
            Some("candidate")
        } else if same_board(&board, &permit.issuer) {
            Some("t4")
        } else if permit.role.role.starts_with("top:")
            || permit.role.role.starts_with("chief_of_staff:")
        {
            Some("t3-top")
        } else {
            Some("t3")
        };
        Ok(mode.map(str::to_owned))
    })();
    match &result {
        Ok(_) => audit(
            request,
            &caller.snapshot,
            true,
            if consume {
                "consumed session-bound recipe permit"
            } else {
                "inspected session-bound recipe permit"
            },
        )?,
        Err(error) => audit(request, &caller.snapshot, false, &error.to_string())?,
    };
    result
}

fn registration(
    permit: &Permit,
    request: &Request,
    reader: bool,
    grant: &Grant,
) -> Result<PathBuf, Error> {
    let identifier = super::super::board_id::read(&request.config)?;
    let board = permit
        .role
        .boards
        .iter()
        .find(|board| {
            permit
                .board_ids
                .get(*board)
                .cloned()
                .or_else(|| super::super::board_id::read(board).ok())
                .is_some_and(|id| id == identifier)
        })
        .cloned()
        .ok_or_else(|| Error::refused("reader permit does not name this receiving board"))?;
    if permit
        .role
        .name
        .as_ref()
        .is_some_and(|name| name != &request.participant)
        || permit.role.reader != reader
    {
        return Err(Error::refused(
            "reader permit does not authorise this participant or registration type",
        ));
    }
    if reader && permit.role.role == "registration" {
        return Err(Error::refused(
            "reader registration requires an organisation role",
        ));
    }
    if reader && permit.role.role != "registration" && !grant.rules().is_empty() {
        return Err(Error::refused(
            "planned reader enrol must start with an empty grant; its exact final reader grant follows",
        ));
    }
    if permit.used.contains_key(&board) {
        return Err(Error::refused("reader permit already used on this board"));
    }
    Ok(board)
}

fn expected(mode: &str, id: &ParticipantId) -> Result<Grant, Error> {
    let rules: Vec<String> = match mode {
        "owner" => vec![
            "**:get".into(),
            "questions:read".into(),
            "calls:read".into(),
            "briefs:read".into(),
            "rail:read".into(),
            "orders:read".into(),
        ],
        "t3" | "t3-top" => [
            "rail",
            "briefs",
            "calls",
            "questions",
            "lead",
            "relay/*",
            "to/*",
        ]
        .iter()
        .copied()
        .chain((mode == "t3-top").then_some("orders"))
        .map(|channel| format!("{channel}:read,get"))
        .collect(),
        "t4" => vec![
            "lead:send".into(),
            "questions:send".into(),
            "top/leads:send,read,get,ack".into(),
            "peers:send,read,get".into(),
            "cos/ramp:read,get,ack".into(),
            "top/ramp:read,get,ack".into(),
            format!("{}:read,get,ack", id.inbox()),
            "rail:read,get".into(),
            "briefs:read,get".into(),
            "calls:read,get".into(),
            "orders:read,get".into(),
        ],
        "candidate" => vec![
            "top/ramp:send,read,get".into(),
            "lead:send".into(),
            "questions:send,read,get".into(),
            "rail:read,get".into(),
            "briefs:read,get".into(),
            "calls:read,get".into(),
            format!("{}:read,get,ack", id.inbox()),
        ],
        _ => return Err(Error::refused("unknown reader grant mode")),
    };
    super::super::grant(&rules)
}
fn grant_map(
    config: Option<PathBuf>,
) -> Result<(Directory, File, BTreeMap<String, String>), Error> {
    let root = super::super::config::private_directory(&Config::read(config)?.board.state)?;
    let lock = root
        .open_file("reader-grant-limits.lock", OFlag::O_RDWR | OFlag::O_CREAT)
        .map_err(io_error)?;
    lock.lock().map_err(io_error)?;
    let values = match root.open_file("reader-grant-limits.json", OFlag::O_RDONLY) {
        Ok(file) => {
            check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
            serde_json::from_reader(file).map_err(|error| io_error(error.into()))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(io_error(error)),
    };
    Ok((root, lock, values))
}
pub(in crate::cli) fn record_reader(
    config: Option<PathBuf>,
    id: &ParticipantId,
    mode: &str,
) -> Result<(), Error> {
    let (root, _lock, mut values) = grant_map(config)?;
    values.insert(id.to_string(), mode.to_owned());
    let file = root
        .open_file("reader-grant-limits.tmp", OFlag::O_WRONLY | OFlag::O_CREAT)
        .map_err(io_error)?;
    file.set_len(0).map_err(io_error)?;
    serde_json::to_writer(&file, &values).map_err(|error| io_error(error.into()))?;
    file.sync_all().map_err(io_error)?;
    root.rename("reader-grant-limits.tmp", "reader-grant-limits.json")
        .map_err(io_error)?;
    root.sync().map_err(io_error)
}
pub(in crate::cli) fn reader_grant(
    config: Option<PathBuf>,
    id: &ParticipantId,
    grant: &Grant,
) -> Result<bool, Error> {
    let (_, _, values) = grant_map(config)?;
    let Some(mode) = values.get(id.as_str()) else {
        return Ok(true);
    };
    Ok(same_grant(grant, &expected(mode, id)?))
}

pub(super) fn same_grant(left: &Grant, right: &Grant) -> bool {
    left.ends() == right.ends() && super::grant_rules(left) == super::grant_rules(right)
}

/// The owner-written roster grants an active lead permission to replace only
/// its own old T3/T4 seats, with the same name and its newly bound session.
pub(in crate::cli) fn reader_replacement(
    config: Option<PathBuf>,
    input: &str,
) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Input {
        role: String,
        target: PathBuf,
        id: String,
        name: String,
        session: SessionIdentity,
    }
    let input: Input =
        serde_json::from_str(input).map_err(|_| Error::refused("invalid reader replacement"))?;
    let top = config.map_or_else(super::super::config::default_path, Ok)?;
    let caller = capture(&top, None, std::env::args().collect())?;
    let request = Request {
        effect: Effect::Changes,
        config: input.target.clone(),
        operation: "replace roster reader".into(),
        participant: input.name.clone(),
        scope: Scope::OwnerOnly,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    };
    let result = (|| {
        let roster = super::super::org::seats::load(&top)?
            .ok_or_else(|| Error::refused("reader replacement requires a roster"))?;
        let Actor::Lead { bound: true, .. } = &caller.actor else {
            return Err(Error::refused("reader replacement requires the bound lead"));
        };
        let own_role = own_reader_role(&caller, &roster)?
            .ok_or_else(|| Error::refused("caller lead is no longer active on the roster"))?;
        if input.role != own_role || caller.session != input.session {
            return Err(Error::refused(
                "a lead may replace only its own roster reader with its current session",
            ));
        }
        let prior = roster
            .seats
            .get(&input.role)
            .into_iter()
            .flatten()
            .find(|seat| {
                seat.id == input.id
                    && seat.board_id.as_deref()
                        == super::super::board_id::read(&input.target).ok().as_deref()
            })
            .ok_or_else(|| {
                Error::refused("no owner-written prior reader entry authorises this replacement")
            })?;
        let target_id = super::super::board_id::read(&input.target)?;
        if !roster.is_top(&target_id)
            && !roster.lead(&target_id).is_some_and(|(_, lead)| lead.active)
        {
            return Err(Error::refused("reader target is no longer active"));
        }
        let status = owner_commands::status(&mut owner(Some(input.target.clone()))?, &[])?;
        let old = status["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|person| person["id"] == prior.id)
            .ok_or_else(|| Error::refused("prior reader participant missing"))?;
        if old["name"] != input.name || old["revoked"] != true {
            return Err(Error::refused(
                "revoke the exact old reader before replacing it under the same name",
            ));
        }
        let role = PlanRole {
            role: input.role.clone(),
            boards: vec![input.target.clone()],
            name: Some(input.name),
            reader: true,
            additional_grants: vec![],
        };
        // The roster, rather than the lead, authorises this one foreign target.
        let permit_caller = Caller {
            snapshot: caller.snapshot.clone(),
            session: caller.session,
            actor: Actor::Owner,
        };
        let issuing = Request {
            effect: Effect::Changes,
            config: top.clone(),
            ..request
        };
        let permits = issue(&permit_caller, &issuing, &vec![role])?;
        Ok(
            json!({"permits":permits,"caller":caller.snapshot,"authority":format!("owner-written roster {} seats.{}",top.display(),input.role)}),
        )
    })();
    let audit_request = Request {
        effect: Effect::Changes,
        config: top,
        operation: "replace roster reader".into(),
        participant: input.id,
        scope: Scope::OwnerOnly,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    };
    match &result {
        Ok(value) => audit(
            &audit_request,
            &caller.snapshot,
            true,
            value["authority"]
                .as_str()
                .unwrap_or("roster reader replacement"),
        )?,
        Err(error) => audit(&audit_request, &caller.snapshot, false, &error.to_string())?,
    };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_testkit::unix_socket::SocketDir;
    struct Fixture {
        _home: SocketDir,
        config: PathBuf,
        path: PathBuf,
        caller: Caller,
    }
    impl Fixture {
        fn new() -> Self {
            let home = SocketDir::new().unwrap();
            let config = home.path().join("board.toml");
            std::fs::write(
                &config,
                format!(
                    "[board]\nstate = {:?}\nsocket_folder = {:?}\n",
                    home.path().join("state"),
                    home.path().join("sockets")
                ),
            )
            .unwrap();
            let path = folder(&config, true).unwrap().join("test.json");
            super::super::super::board_id::test_credential(&config);
            let caller = Caller {
                snapshot: json!({"participant":null}),
                session: SessionIdentity {
                    pid: 123,
                    start_time: 456,
                },
                actor: Actor::Owner,
            };
            Self {
                _home: home,
                config,
                path,
                caller,
            }
        }
        fn permit(&self) -> Permit {
            Permit {
                issued_ids: Default::default(),
                child_actions: Default::default(),
                path: self.path.clone(),
                issuer: self.config.clone(),
                issuer_board_id: super::super::super::board_id::read(&self.config).ok(),
                board_ids: BTreeMap::new(),
                session: self.caller.session,
                run: exact(std::process::id()).unwrap(),
                expires: u64::MAX,
                caller: self.caller.snapshot.clone(),
                role: PlanRole {
                    role: "lead:home".into(),
                    boards: vec![self.config.clone()],
                    name: Some("reader".into()),
                    reader: true,
                    additional_grants: vec![],
                },
                used: BTreeMap::new(),
            }
        }
        fn save(&self, permit: &Permit) {
            let parent = Directory::open(self.path.parent().unwrap()).unwrap();
            let mut file = parent
                .open_file("test.json", OFlag::O_RDWR | OFlag::O_CREAT)
                .unwrap();
            write(&mut file, permit).unwrap();
        }
        fn request(&self) -> Request {
            Request {
                effect: Effect::Changes,
                config: self.config.clone(),
                operation: "enrol".into(),
                participant: "reader".into(),
                scope: Scope::OwnBoardAndSubs,
                confirmation: String::new(),
                prompt: None,
                audit_root: None,
            }
        }
    }
    #[test]
    fn a_permit_is_bound_to_the_confirming_native_session() {
        let fixture = Fixture::new();
        let mut permit = fixture.permit();
        fixture.save(&permit);
        assert!(open(&fixture.path, &fixture.caller).is_ok());
        permit.session.start_time += 1;
        fixture.save(&permit);
        assert!(
            open(&fixture.path, &fixture.caller)
                .err()
                .unwrap()
                .to_string()
                .contains("different native session")
        );
    }
    #[test]
    fn a_copied_permit_is_refused_even_in_the_original_session() {
        let fixture = Fixture::new();
        fixture.save(&fixture.permit());
        let copy = fixture.path.with_file_name("copy.json");
        std::fs::copy(&fixture.path, &copy).unwrap();
        assert!(
            open(&copy, &fixture.caller)
                .err()
                .unwrap()
                .to_string()
                .contains("copied reader permit")
        );
    }
    #[test]
    fn a_permit_expires_on_time_or_when_its_issuing_run_ends() {
        let fixture = Fixture::new();
        let mut permit = fixture.permit();
        permit.expires = 0;
        fixture.save(&permit);
        assert!(open(&fixture.path, &fixture.caller).is_err());
        permit.expires = u64::MAX;
        permit.run.pid = u32::MAX;
        fixture.save(&permit);
        assert!(open(&fixture.path, &fixture.caller).is_err());
    }
    #[test]
    fn a_reader_permit_cannot_issue_a_worker_or_any_initial_send_grant() {
        let fixture = Fixture::new();
        let permit = fixture.permit();
        let request = fixture.request();
        assert!(registration(&permit, &request, false, &Grant::default()).is_err());
        let grant = super::super::super::grant(&["lead:send".into()]).unwrap();
        assert!(registration(&permit, &request, true, &grant).is_err());
        assert!(registration(&permit, &request, true, &Grant::default()).is_ok());
    }
    #[test]
    fn a_reader_permit_is_single_use_per_named_board() {
        let fixture = Fixture::new();
        let mut permit = fixture.permit();
        let request = fixture.request();
        permit.used.insert(fixture.config.clone(), "reader".into());
        assert!(registration(&permit, &request, true, &Grant::default()).is_err());
    }

    #[test]
    fn a_retired_generic_reader_permit_cannot_grant_an_inbox() {
        let fixture = Fixture::new();
        let mut permit = fixture.permit();
        let id = "0123456789abcdef0123456789abcdef";
        permit.role.role = "registration".into();
        permit.issued_ids.insert(fixture.config.clone(), id.into());
        permit.used.insert(fixture.config.clone(), "reader".into());
        fixture.save(&permit);
        let mut request = fixture.request();
        request.operation = "grant".into();
        request.participant = id.into();
        let grant =
            crate::cli::grant(&["lead:send".into(), format!("to/{id}:read,get,ack")]).unwrap();
        let actual = super::super::grant_parameters(&grant);
        assert!(
            child_with_paths(&fixture.caller, &request, &actual, vec![fixture.path])
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn the_configured_permit_lifetime_is_bounded() {
        for value in [0, 61, u64::MAX] {
            assert!(
                Options {
                    reader_permit_minutes: value,
                    ..Options::default()
                }
                .validate()
                .is_err()
            );
        }
        for value in [1, 10, 60] {
            assert!(
                Options {
                    reader_permit_minutes: value,
                    ..Options::default()
                }
                .validate()
                .is_ok()
            );
        }
    }
}
