//! Short-lived local authorisations for the children of a confirmed recipe.
use super::*;
use malak::{Grant, ParticipantId};
use malak_fs::{Directory, trusted_parent};
use std::{collections::BTreeMap, fs::File, io::Read};

pub(in crate::cli) type Plan = Vec<PlanRole>;
#[derive(Clone, Deserialize, Serialize)]
pub(in crate::cli) struct PlanRole {
    pub role: String,
    pub boards: Vec<PathBuf>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub reader: bool,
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
}
pub(super) fn exact(pid: u32) -> Option<SessionIdentity> {
    malak_transport_unix::starting_session_at(pid).map(|s| SessionIdentity {
        pid: s.process.identity.pid,
        start_time: s.process.identity.start_time,
    })
}

pub(in crate::cli) fn cleanup_run(config: Option<&Path>) {
    let mut paths = board_names::list_quiet()
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    if let Some(config) = config {
        paths.push(config.to_owned());
    }
    for config in paths {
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
fn folder(config: &Path, create: bool) -> Result<PathBuf, Error> {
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
fn write(file: &mut File, permit: &Permit) -> Result<(), Error> {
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
        };
        write(&mut file, &permit)?;
        result.insert(role.role.clone(), path);
    }
    Ok(result)
}

fn open(path: &Path, caller: &Caller) -> Result<(File, Permit), Error> {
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
    let mut source = String::new();
    file.read_to_string(&mut source).map_err(io_error)?;
    let mut permit: Permit =
        serde_json::from_str(&source).map_err(|_| Error::refused("invalid caller permit"))?;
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
        ],
        "t3" => [
            "rail",
            "briefs",
            "calls",
            "questions",
            "lead",
            "relay/*",
            "to/*",
        ]
        .iter()
        .map(|channel| format!("{channel}:read,get"))
        .collect(),
        "t4" => vec![
            "lead:send".into(),
            "questions:send".into(),
            "top/leads:send,read,get,ack".into(),
            "cos/ramp:read,get,ack".into(),
            "top/ramp:read,get,ack".into(),
            format!("{}:read,get,ack", id.inbox()),
            "rail:read,get".into(),
            "briefs:read,get".into(),
            "calls:read,get".into(),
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
    fn rules(grant: &Grant) -> BTreeMap<&str, u8> {
        let mut values = BTreeMap::new();
        for rule in grant.rules() {
            let flags = rule.actions().fold(0, |flags, action| {
                flags
                    | match action {
                        malak::Action::Send => 1,
                        malak::Action::Read => 2,
                        malak::Action::Get => 4,
                        malak::Action::Ack => 8,
                        malak::Action::Create => 16,
                    }
            });
            *values.entry(rule.pattern().as_str()).or_default() |= flags;
        }
        values
    }
    left.ends() == right.ends() && rules(left) == rules(right)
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
        let Actor::Lead { home, bound: true } = &caller.actor else {
            return Err(Error::refused("reader replacement requires the bound lead"));
        };
        let home_id = super::super::board_id::read(home)?;
        let Some((name, _)) = roster.lead(&home_id).filter(|(_, lead)| lead.active) else {
            return Err(Error::refused(
                "caller lead is no longer active on the roster",
            ));
        };
        if input.role != format!("lead:{name}") || caller.session != input.session {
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
        };
        // The roster, rather than the lead, authorises this one foreign target.
        let permit_caller = Caller {
            snapshot: caller.snapshot.clone(),
            session: caller.session,
            actor: Actor::Owner,
        };
        let issuing = Request {
            config: top.clone(),
            ..request
        };
        let permits = issue(&permit_caller, &issuing, &vec![role])?;
        Ok(
            json!({"permits":permits,"caller":caller.snapshot,"authority":format!("owner-written roster {} seats.{}",top.display(),input.role)}),
        )
    })();
    let audit_request = Request {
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
    fn the_configured_permit_lifetime_is_bounded() {
        for value in [0, 61, u64::MAX] {
            assert!(
                Options {
                    reader_permit_minutes: value
                }
                .validate()
                .is_err()
            );
        }
        for value in [1, 10, 60] {
            assert!(
                Options {
                    reader_permit_minutes: value
                }
                .validate()
                .is_ok()
            );
        }
    }
}
