//! Owner-confirmed private demo runs: creation, enrolment, launch and cleanup.
use super::permits::{PlanRole, exact};
use super::*;
use malak::{Grant, ParticipantId};
use malak_fs::{Directory, trusted_parent};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Seek, SeekFrom},
};

const ROOT_FILE: &str = "run.json";
const REGISTRATION: &str = "planned-registration";
const LAUNCH: &str = "planned-launch";
const CLEANUP: &str = "planned-cleanup";

#[derive(Clone, Deserialize, Serialize)]
struct Enrolment {
    id: String,
    seat: PathBuf,
    reader: bool,
    granted: bool,
}
#[derive(Deserialize, Serialize)]
struct Run {
    kind: String,
    path: PathBuf,
    root: PathBuf,
    config: PathBuf,
    session: SessionIdentity,
    run: SessionIdentity,
    caller: Value,
    expires: u64,
    created: u64,
    board_key: Option<Vec<u8>>,
    roles: BTreeMap<String, PlanRole>,
    enrolled: BTreeMap<String, Enrolment>,
    launches: BTreeMap<String, PathBuf>,
    #[serde(default)]
    started: bool,
    stopped: bool,
}
#[derive(Deserialize, Serialize)]
struct Ticket {
    kind: String,
    path: PathBuf,
    run_file: PathBuf,
    role: String,
    used: bool,
    command: Vec<String>,
    id: Option<String>,
}

fn session() -> Result<SessionIdentity, Error> {
    let process = malak_transport_unix::local_session_process()
        .ok_or_else(|| Error::refused("cannot identify the local caller session"))?;
    Ok(SessionIdentity {
        pid: process.identity.pid,
        start_time: process.identity.start_time,
    })
}
fn nonce() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::unavailable("generate demo authorisation"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
fn private_file(path: &Path, flags: OFlag) -> Result<File, Error> {
    let (parent, name) = trusted_parent(path, geteuid().as_raw()).map_err(io_error)?;
    let file = parent
        .open_file(
            name.to_str()
                .ok_or_else(|| Error::refused("invalid permit filename"))?,
            flags,
        )
        .map_err(io_error)?;
    check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
    Ok(file)
}
fn save<T: Serialize>(file: &mut File, value: &T) -> Result<(), Error> {
    file.set_len(0).map_err(io_error)?;
    file.seek(SeekFrom::Start(0)).map_err(io_error)?;
    serde_json::to_writer(&mut *file, value).map_err(|error| io_error(error.into()))?;
    file.sync_all().map_err(io_error)
}
fn read<T: serde::de::DeserializeOwned>(file: &mut File) -> Result<T, Error> {
    file.seek(SeekFrom::Start(0)).map_err(io_error)?;
    serde_json::from_reader(file).map_err(|_| Error::refused("invalid demo authorisation"))
}
fn ticket(path: &Path) -> Result<(File, Ticket), Error> {
    let mut file = private_file(path, OFlag::O_RDWR)?;
    file.lock().map_err(io_error)?;
    let value: Ticket = read(&mut file)?;
    if value.path != path || path.parent() != value.run_file.parent() {
        return Err(Error::refused("copied demo token refused"));
    }
    Ok((file, value))
}
fn open(path: &Path) -> Result<(File, Run), Error> {
    let mut file = private_file(path, OFlag::O_RDWR)?;
    file.lock().map_err(io_error)?;
    let value: Run = read(&mut file)?;
    if value.path != path
        || value.kind != "planned-demo"
        || path.file_name() != Some(ROOT_FILE.as_ref())
        || path.parent().and_then(Path::parent) != Some(value.root.as_path())
        || !path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.strip_prefix(".caller-").is_some_and(|id| {
                    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            })
    {
        return Err(Error::refused(
            "copied or unrelated demo authorisation refused",
        ));
    }
    if value.session != session()?
        || exact(value.run.pid) != Some(value.run)
        || super::super::output::now_ms() >= value.expires
    {
        return Err(Error::refused(
            "demo authorisation belongs to another session or has expired",
        ));
    }
    Ok((file, value))
}
fn context(path: &Path) -> Result<(File, Run, Ticket), Error> {
    // The ticket is read before the run lock, then rechecked under that lock;
    // no ticket lock is held while waiting for the run.
    let initial: Ticket = read(&mut private_file(path, OFlag::O_RDONLY)?)?;
    let (file, run) = open(&initial.run_file)?;
    let (_, ticket) = ticket(path)?;
    if ticket.run_file != run.path {
        return Err(Error::refused("token is from another demo run"));
    }
    Ok((file, run, ticket))
}

fn checked_context(
    path: &Path,
    config: &Path,
    operation: &str,
    name: &str,
    command: &[String],
) -> Result<(File, Run, Ticket), Error> {
    let result = context(path);
    if let Err(error) = &result {
        // Invalid/expired tokens have no trusted original caller context.
        // Audit the actual current caller without claiming any Seat.
        if let Ok(caller) = capture(config, None, command.to_vec()) {
            let request = Request {
                effect: Effect::Changes,
                config: config.to_owned(),
                operation: operation.into(),
                participant: name.into(),
                scope: Scope::OwnerOnly,
                confirmation: String::new(),
                prompt: None,
                audit_root: None,
            };
            let _ = audit(&request, &caller.snapshot, false, &error.to_string());
        }
    }
    result
}
fn board_key(config: &Path) -> Result<Vec<u8>, Error> {
    let settings = Config::read(Some(config.to_owned()))?.board;
    confined(config, &settings)?;
    Ok(super::super::owner_credential(&settings)?
        .board_key()
        .to_vec())
}

fn confined(config: &Path, settings: &super::super::config::Board) -> Result<(), Error> {
    let directory = config
        .parent()
        .ok_or_else(|| Error::refused("planned config has no board directory"))?
        .canonicalize()
        .map_err(io_error)?;
    if config.canonicalize().map_err(io_error)? != config
        || !settings
            .state
            .canonicalize()
            .map_err(io_error)?
            .starts_with(&directory)
        || !settings
            .socket_folder
            .canonicalize()
            .map_err(io_error)?
            .starts_with(&directory)
    {
        return Err(Error::refused(
            "created demo paths must stay inside its new board directory",
        ));
    }
    Ok(())
}
fn board(run: &Run, config: &Path) -> Result<(), Error> {
    if config != run.config || run.board_key.as_ref() != Some(&board_key(config)?) {
        return Err(Error::refused(
            "demo token does not authorise this board or board key",
        ));
    }
    Ok(())
}
fn request(run: &Run, operation: &str, name: &str) -> Request {
    Request {
        effect: Effect::Changes,
        config: run.config.clone(),
        operation: operation.into(),
        participant: name.into(),
        scope: Scope::OwnerOnly,
        confirmation: String::new(),
        prompt: None,
        audit_root: (!run.config.exists()).then(|| run.root.clone()),
    }
}
fn log<T>(run: &Run, operation: &str, name: &str, result: &Result<T, Error>) -> Result<(), Error> {
    audit(
        &request(run, operation, name),
        &run.caller,
        result.is_ok(),
        &result
            .as_ref()
            .map(|_| "run-bound demo authorisation".to_owned())
            .unwrap_or_else(ToString::to_string),
    )
}
fn planned(root: &Path, config: &Path) -> Result<(), Error> {
    if !root.is_absolute()
        || root.canonicalize().map_err(io_error)? != root
        || !config.is_absolute()
        || !config.starts_with(root)
        || config
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(Error::refused(
            "planned config must be an absolute new path inside the private demo root",
        ));
    }
    let directory = Directory::open(root).map_err(io_error)?;
    check_user_permissions(directory.file(), geteuid().as_raw(), true).map_err(io_error)?;
    if config.symlink_metadata().is_ok()
        || config
            .parent()
            .is_some_and(|parent| parent != root && parent.symlink_metadata().is_ok())
    {
        return Err(Error::refused(
            "planned demo config and its board directory must not already exist",
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn authorise(
    config: PathBuf,
    root: PathBuf,
    operation: String,
    name: String,
    confirmation: String,
    prompt: Option<String>,
    command: Vec<String>,
    plan: Plan,
) -> Result<Value, Error> {
    let caller = capture(&config, None, command)?;
    let request = Request {
        effect: Effect::Changes,
        config: config.clone(),
        operation,
        participant: name,
        scope: Scope::OwnerOnly,
        confirmation,
        prompt,
        audit_root: Some(root.clone()),
    };
    if let Err(error) = planned(&root, &config) {
        if Directory::open(&root).is_ok_and(|directory| {
            check_user_permissions(directory.file(), geteuid().as_raw(), true).is_ok()
        }) {
            audit(&request, &caller.snapshot, false, &error.to_string())?;
        }
        return Err(error);
    }
    let workers = plan.iter().filter(|role| !role.reader).count();
    let readers = plan.iter().filter(|role| role.reader).count();
    if workers != 5
        || readers != 1
        || plan.iter().any(|role| role.role == "cleanup")
        || plan
            .iter()
            .map(|role| &role.role)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != 6
        || plan
            .iter()
            .map(|role| &role.name)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != 6
        || plan
            .iter()
            .any(|role| role.name.is_none() || role.boards != [config.clone()])
    {
        let error = Error::refused(
            "a demo plan must name exactly five workers and one owner reader, on its one new board",
        );
        audit(&request, &caller.snapshot, false, &error.to_string())?;
        return Err(error);
    }
    for role in &plan {
        eprintln!(
            "Demo {} {} on {}",
            if role.reader {
                "owner reader"
            } else {
                "worker"
            },
            role.name.as_deref().unwrap(),
            config.display()
        );
    }
    let mut auth = check(&caller, &request)?;
    let native_run = std::env::var("MALAK_CALLER_RUN")
        .ok()
        .and_then(|value| value.parse().ok())
        .and_then(exact)
        .ok_or_else(|| Error::refused("planned demo has no live issuing run"))?;
    let control = root.join(format!(".caller-{}", nonce()?));
    let parent = Directory::open(&root).map_err(io_error)?;
    parent
        .child_or_create(control.file_name().unwrap())
        .map_err(io_error)?;
    let path = control.join(ROOT_FILE);
    let mut file = private_file(&path, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)?;
    let now = super::super::output::now_ms();
    let roles: BTreeMap<_, _> = plan
        .into_iter()
        .map(|role| (role.role.clone(), role))
        .collect();
    if roles.len() != 6 {
        return Err(Error::refused("duplicate demo role"));
    }
    let run = Run {
        kind: "planned-demo".into(),
        path: path.clone(),
        root: root.clone(),
        config,
        session: caller.session,
        run: native_run,
        caller: caller.snapshot,
        expires: now + Options::default().reader_permit_minutes * 60_000,
        created: now,
        board_key: None,
        roles,
        enrolled: BTreeMap::new(),
        launches: BTreeMap::new(),
        started: false,
        stopped: false,
    };
    save(&mut file, &run)?;
    for role in run
        .roles
        .keys()
        .chain(std::iter::once(&"cleanup".to_owned()))
    {
        let target = control.join(format!("{}.json", nonce()?));
        let mut file = private_file(&target, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)?;
        let kind = if role == "cleanup" {
            CLEANUP
        } else {
            REGISTRATION
        };
        save(
            &mut file,
            &Ticket {
                kind: kind.into(),
                path: target.clone(),
                run_file: path.clone(),
                role: role.clone(),
                used: false,
                command: vec![],
                id: None,
            },
        )?;
        auth.permits.insert(role.clone(), target);
    }
    let mut value = serde_json::to_value(auth).map_err(|error| io_error(error.into()))?;
    value["planned_root"] = json!(root);
    value["control"] = json!(control);
    Ok(value)
}

pub(super) fn start(request: &Request, parameters: &Value) -> Result<Option<Authorisation>, Error> {
    if request.operation != "board start" {
        return Ok(None);
    }
    let Some(path) = std::env::var_os("MALAK_CALLER_PERMIT").map(PathBuf::from) else {
        return Ok(None);
    };
    let candidate: Ticket =
        match private_file(&path, OFlag::O_RDONLY).and_then(|mut file| read::<Ticket>(&mut file)) {
            Ok(ticket) if ticket.kind == CLEANUP => ticket,
            _ => return Ok(None),
        };
    let (mut file, mut run, _) = checked_context(
        &candidate.path,
        &request.config,
        "board start",
        "board",
        &std::env::args().collect::<Vec<_>>(),
    )?;
    let result = (|| {
        if run.config != request.config
            || run.started
            || parameters != &json!({"lead_seat":null,"lead_account":null})
        {
            return Err(Error::refused(
                "demo startup is outside the single confirmed board start",
            ));
        }
        let settings = Config::read(Some(run.config.clone()))?.board;
        // The board creates this exact new socket directory during startup.
        // Check its existing parent before creating it, then use the normal
        // canonical confinement check for all planned resources.
        let directory = run
            .config
            .parent()
            .ok_or_else(|| Error::refused("demo has no board directory"))?
            .canonicalize()
            .map_err(io_error)?;
        if settings
            .socket_folder
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .as_ref()
            != Some(&directory)
        {
            return Err(Error::refused(
                "planned demo sockets must be in its new board directory",
            ));
        }
        crate::cli::config::private_directory(&settings.socket_folder)?;
        confined(&run.config, &settings)?;
        if settings
            .state
            .join(malak_core::OwnerCredential::FILE_NAME)
            .symlink_metadata()
            .is_ok()
        {
            return Err(Error::refused(
                "planned demo cannot start an existing board",
            ));
        }
        run.started = true;
        save(&mut file, &run)?;
        Ok(Authorisation {
            config: run.config.clone(),
            recipe: request.operation.clone(),
            name: request.participant.clone(),
            caller: run.caller.clone(),
            authority: "confirmed demo startup",
            permits: BTreeMap::new(),
        })
    })();
    log(&run, "board start", "board", &result)?;
    result.map(Some)
}

pub(in crate::cli) fn bind_created(config: PathBuf, permit: PathBuf) -> Result<Value, Error> {
    let (mut file, mut run, ticket) = checked_context(
        &permit,
        &config,
        "bind created demo",
        "demo",
        &std::env::args().collect::<Vec<_>>(),
    )?;
    let result = (|| {
        if ticket.kind != CLEANUP || config != run.config {
            return Err(Error::refused("created board is outside this planned run"));
        }
        let settings = Config::read(Some(config.clone()))?.board;
        confined(&config, &settings)?;
        let directory = run
            .config
            .parent()
            .ok_or_else(|| Error::refused("planned config has no board directory"))?;
        if !settings.state.starts_with(directory) || !settings.socket_folder.starts_with(directory)
        {
            return Err(Error::refused(
                "created demo state and sockets must stay inside its new board directory",
            ));
        }
        let metadata =
            std::fs::metadata(settings.state.join(malak_core::OwnerCredential::FILE_NAME))
                .map_err(io_error)?;
        let created = metadata
            .created()
            .or_else(|_| metadata.modified())
            .map_err(io_error)?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::refused("invalid board credential creation time"))?
            .as_millis();
        if created < u128::from(run.created) {
            return Err(Error::refused(
                "planned config points at an existing board credential",
            ));
        }
        owner_commands::status(&mut owner(Some(config.clone()))?, &[])?;
        let key = board_key(&config)?;
        if run.board_key.as_ref().is_some_and(|old| old != &key) {
            return Err(Error::refused("planned board key changed"));
        }
        run.board_key = Some(key);
        save(&mut file, &run)?;
        Ok(json!({"bound":true,"config":config}))
    })();
    log(&run, "bind created demo", &ticket.role, &result)?;
    result
}

pub(super) fn is_registration(path: &Path) -> bool {
    private_file(path, OFlag::O_RDONLY)
        .and_then(|mut file| read::<Ticket>(&mut file))
        .is_ok_and(|ticket| ticket.kind == REGISTRATION)
}
pub(super) fn caller(path: &Path) -> Result<Value, Error> {
    Ok(context(path)?.1.caller)
}

pub(super) fn enrol(
    path: &Path,
    request: &Request,
    reader: bool,
    grant: &Grant,
    consume: bool,
) -> Result<Option<String>, Error> {
    let (file, run, ticket) = context(path)?;
    drop(file);
    let result = (|| {
        board(&run, &request.config)?;
        let role = run
            .roles
            .get(&ticket.role)
            .ok_or_else(|| Error::refused("unplanned demo role"))?;
        if ticket.kind != REGISTRATION
            || ticket.used
            || role.name.as_deref() != Some(&request.participant)
            || role.reader != reader
        {
            return Err(Error::refused(
                "demo enrol permit is used or names another participant",
            ));
        }
        if reader && !super::permits::same_grant(grant, &owner_grant()?) {
            return Err(Error::refused(
                "demo owner reader requires its exact read-only grant in ENROL",
            ));
        }
        if !reader
            && grant.rules().iter().any(|rule| {
                rule.pattern().as_str() != "lead"
                    || rule.actions().any(|action| action != malak::Action::Send)
            })
        {
            return Err(Error::refused(
                "planned demo worker enrol starts with only lead:send or no access",
            ));
        }
        if consume {
            let (mut file, mut ticket) = self::ticket(path)?;
            if ticket.used {
                return Err(Error::refused("demo registration permit already used"));
            }
            ticket.used = true;
            save(&mut file, &ticket)?;
        }
        Ok(reader.then(|| "owner".into()))
    })();
    log(&run, "enrol planned demo", &request.participant, &result)?;
    result
}
fn owner_grant() -> Result<Grant, Error> {
    super::super::grant(&[
        "**:get".into(),
        "questions:read".into(),
        "calls:read".into(),
        "briefs:read".into(),
        "rail:read".into(),
        "orders:read".into(),
    ])
}
fn worker_grant(id: &ParticipantId) -> Result<Grant, Error> {
    super::super::grant(&[
        "lead:send".into(),
        "relay/*:send".into(),
        "questions:send".into(),
        "orders:read,get,ack".into(),
        format!("{}:read,get,ack", id.inbox()),
        format!("selftest/{id}:send,read,ack"),
    ])
}

pub(in crate::cli) fn finish_enrol(
    config: &Path,
    id: &ParticipantId,
    seat: &Path,
    client: &mut owner_commands::Client,
) -> Result<(), Error> {
    let Some(path) = std::env::var_os("MALAK_CALLER_PERMIT")
        .map(PathBuf::from)
        .filter(|path| is_registration(path))
    else {
        return Ok(());
    };
    let (mut file, mut run, ticket) = context(&path)?;
    let result = (|| {
        board(&run, config)?;
        let role = run
            .roles
            .get(&ticket.role)
            .ok_or_else(|| Error::refused("unplanned demo role"))?;
        if !ticket.used || run.enrolled.contains_key(&ticket.role) {
            return Err(Error::refused(
                "demo registration receipt already exists or permit was not consumed",
            ));
        }
        let entry = Enrolment {
            id: id.to_string(),
            seat: seat.to_owned(),
            reader: role.reader,
            granted: false,
        };
        run.enrolled.insert(ticket.role.clone(), entry);
        save(&mut file, &run)?;
        if !role.reader {
            let name = role.name.as_deref().unwrap();
            owner_commands::create_channel_quiet(client, &format!("relay/{name}"))?;
            owner_commands::create_channel_quiet(client, &format!("selftest/{id}"))?;
            client.replace_grant(id, &worker_grant(id)?)?;
        }
        run.enrolled.get_mut(&ticket.role).unwrap().granted = true;
        save(&mut file, &run)?;
        Ok(())
    })();
    log(&run, "record demo enrolment", id.as_str(), &result)?;
    result
}

fn launcher(command: &[String], name: &str) -> Result<(), Error> {
    let executable = command
        .first()
        .ok_or_else(|| Error::refused("empty launcher command"))?;
    if Path::new(executable).canonicalize().map_err(io_error)?
        != std::env::current_exe()
            .map_err(io_error)?
            .canonicalize()
            .map_err(io_error)?
    {
        return Err(Error::refused(
            "launch token is only for this Malak executable",
        ));
    }
    let start = command
        .windows(2)
        .position(|words| words == ["recipe", "worker-start"])
        .ok_or_else(|| Error::refused("launch token is only for worker-start"))?
        + 2;
    let words = &command[start..];
    let end = words
        .iter()
        .position(|word| word == "--")
        .ok_or_else(|| Error::refused("worker launcher has no command separator"))?;
    if words.first().map(String::as_str) != Some(name)
        || end + 1 >= words.len()
        || !words[..end].iter().any(|word| word == "--detach")
        || !words[..end].iter().any(|word| word == "--unbound")
        || words[..end]
            .iter()
            .any(|word| word == "--prepared" || word == "--brief" || word.starts_with("--brief="))
    {
        return Err(Error::refused(
            "launch-only token requires the named detached unbound worker, without --brief, queue or prepared",
        ));
    }
    Ok(())
}

fn launch_token(run: &Run, token: &Ticket, path: &Path, command: &[String]) -> Result<(), Error> {
    let role = run
        .roles
        .get(&token.role)
        .ok_or_else(|| Error::refused("unknown demo launch role"))?;
    let enrolled = run
        .enrolled
        .get(&token.role)
        .ok_or_else(|| Error::refused("demo worker was not enrolled"))?;
    launcher(command, role.name.as_deref().unwrap())?;
    if token.kind != LAUNCH
        || token.used
        || token.command != command
        || token.id.as_deref() != Some(&enrolled.id)
        || enrolled.reader
        || !enrolled.granted
        || run.launches.get(&token.role) != Some(&path.to_owned())
    {
        return Err(Error::refused(
            "launch token is used or does not match the exact ID and command",
        ));
    }
    Ok(())
}
pub(in crate::cli) fn authorise_launch(
    config: PathBuf,
    name: String,
    id: String,
    permit: PathBuf,
    command: Vec<String>,
) -> Result<Value, Error> {
    let (mut run_file, mut run, ticket) =
        checked_context(&permit, &config, "authorise demo launch", &name, &command)?;
    let result = (|| {
        board(&run, &config)?;
        launcher(&command, &name)?;
        let role = run
            .roles
            .get(&ticket.role)
            .ok_or_else(|| Error::refused("unplanned launch role"))?;
        let enrolled = run
            .enrolled
            .get(&ticket.role)
            .ok_or_else(|| Error::refused("this permit has not enrolled a worker"))?;
        if ticket.kind != REGISTRATION
            || !ticket.used
            || role.name.as_deref() != Some(&name)
            || enrolled.id != id
            || enrolled.reader
            || !enrolled.granted
        {
            return Err(Error::refused(
                "launch ID was not enrolled by this registration permit",
            ));
        }
        if run.launches.contains_key(&ticket.role) {
            return Err(Error::refused(
                "this enrolled worker already has its one launch authorisation",
            ));
        }
        let path = run
            .path
            .parent()
            .unwrap()
            .join(format!("{}.json", nonce()?));
        let mut file = private_file(&path, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)?;
        save(
            &mut file,
            &Ticket {
                kind: LAUNCH.into(),
                path: path.clone(),
                run_file: run.path.clone(),
                role: ticket.role.clone(),
                used: false,
                command,
                id: Some(id.clone()),
            },
        )?;
        run.launches.insert(ticket.role.clone(), path.clone());
        save(&mut run_file, &run)?;
        Ok(
            json!({"token":path,"env":{"MALAK_OWNER_LAUNCH_TOKEN":path},"participant_id":id,"caller":run.caller}),
        )
    })();
    log(&run, "authorise demo launch", &name, &result)?;
    result
}
pub(in crate::cli) fn consume_launch(config: &Path, command: &[String]) -> Result<Value, Error> {
    let path = std::env::var_os("MALAK_OWNER_LAUNCH_TOKEN")
        .map(PathBuf::from)
        .ok_or_else(|| Error::refused("no owner launch token"))?;
    let (_file, run, initial) =
        checked_context(&path, config, "consume demo launch", "worker", command)?;
    let result = (|| {
        board(&run, config)?;
        let role = run
            .roles
            .get(&initial.role)
            .ok_or_else(|| Error::refused("unknown demo launch role"))?;
        let enrolled = run
            .enrolled
            .get(&initial.role)
            .ok_or_else(|| Error::refused("demo worker was not enrolled"))?;
        let (mut file, mut token) = ticket(&path)?;
        launch_token(&run, &token, &path, command)?;
        token.used = true;
        save(&mut file, &token)?;
        Ok(
            json!({"config":config,"name":role.name,"recipe":"worker-start","caller":run.caller,"authority":"owner launch","permits":{},"participant_id":enrolled.id,"seat":enrolled.seat}),
        )
    })();
    log(&run, "consume demo launch", &initial.role, &result)?;
    result
}

pub(in crate::cli) fn cleanup(
    config: PathBuf,
    permit: PathBuf,
    ids: Vec<String>,
    stop: bool,
) -> Result<Value, Error> {
    let (mut file, mut run, ticket) = checked_context(
        &permit,
        &config,
        "cleanup demo",
        "demo",
        &std::env::args().collect::<Vec<_>>(),
    )?;
    let result = (|| {
        cleanup_scope(&run, &ticket, &config, &ids)?;
        board(&run, &config)?;
        if run.stopped {
            return Ok(json!({"revoked":ids,"stopped":true}));
        }
        let mut client = owner(Some(config))?;
        for id in &ids {
            owner_commands::revoke_quiet(&mut client, &id.parse()?)?;
        }
        if stop {
            let board_run = owner_commands::current_run(&mut client)?;
            owner_commands::stop_run(&mut client, &board_run)?;
            run.stopped = true;
            save(&mut file, &run)?;
        }
        Ok(json!({"revoked":ids,"stopped":run.stopped}))
    })();
    log(&run, "cleanup demo", &ticket.role, &result)?;
    result
}
fn cleanup_scope(run: &Run, ticket: &Ticket, config: &Path, ids: &[String]) -> Result<(), Error> {
    if ticket.kind != CLEANUP || config != run.config {
        return Err(Error::refused(
            "cleanup token does not authorise this board",
        ));
    }
    if ids
        .iter()
        .any(|id| !run.enrolled.values().any(|entry| &entry.id == id))
    {
        return Err(Error::refused(
            "cleanup permit refuses an ID not enrolled by this run",
        ));
    }
    Ok(())
}
pub(in crate::cli) fn close(config: PathBuf, permit: PathBuf) -> Result<Value, Error> {
    let (mut file, mut run, ticket) = checked_context(
        &permit,
        &config,
        "close demo authorisation",
        "demo",
        &std::env::args().collect::<Vec<_>>(),
    )?;
    if ticket.kind != CLEANUP || config != run.config {
        let result = Err::<(), _>(Error::refused("not this run's cleanup permit"));
        log(&run, "close demo authorisation", &ticket.role, &result)?;
        return result.map(|_| Value::Null);
    }
    let path = run.path.parent().unwrap().to_owned();
    log(
        &run,
        "close demo authorisation",
        &ticket.role,
        &Ok::<(), Error>(()),
    )?;
    run.expires = 0;
    save(&mut file, &run)?;
    std::fs::remove_dir_all(path).map_err(io_error)?;
    Ok(json!({"closed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_testkit::unix_socket::SocketDir;
    struct Fixture {
        _home: SocketDir,
        run: Run,
        token: Ticket,
        command: Vec<String>,
    }
    impl Fixture {
        fn new() -> Self {
            let home = SocketDir::new().unwrap();
            let root = home.path().to_owned();
            let folder = root.join(".caller-11111111111111111111111111111111");
            std::fs::create_dir(&folder).unwrap();
            std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            let path = folder.join(ROOT_FILE);
            let config = root.join("new-board/board.toml");
            let token_path = folder.join("token.json");
            let command = vec![
                std::env::current_exe()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned(),
                "--config".into(),
                config.to_str().unwrap().to_owned(),
                "recipe".into(),
                "worker-start".into(),
                "first".into(),
                "--unbound".into(),
                "--detach".into(),
                "--".into(),
                "printf".into(),
                "done".into(),
            ];
            let role = PlanRole {
                role: "first".into(),
                boards: vec![config.clone()],
                name: Some("first".into()),
                reader: false,
                additional_grants: vec![],
            };
            let id = "11111111111111111111111111111111".to_owned();
            let run = Run {
                kind: "planned-demo".into(),
                path: path.clone(),
                root,
                config,
                session: session().unwrap(),
                run: exact(std::process::id()).unwrap(),
                caller: json!({"session":session().unwrap(),"participant":null}),
                expires: u64::MAX,
                created: 0,
                board_key: None,
                roles: BTreeMap::from([("first".into(), role)]),
                enrolled: BTreeMap::from([(
                    "first".into(),
                    Enrolment {
                        id: id.clone(),
                        seat: folder.join("seat"),
                        reader: false,
                        granted: true,
                    },
                )]),
                launches: BTreeMap::from([("first".into(), token_path.clone())]),
                started: false,
                stopped: false,
            };
            let token = Ticket {
                kind: LAUNCH.into(),
                path: token_path,
                run_file: path,
                role: "first".into(),
                used: false,
                command: command.clone(),
                id: Some(id),
            };
            Self {
                _home: home,
                run,
                token,
                command,
            }
        }
        fn save(&self) {
            let mut file = private_file(&self.run.path, OFlag::O_RDWR | OFlag::O_CREAT).unwrap();
            save(&mut file, &self.run).unwrap();
            let mut file = private_file(&self.token.path, OFlag::O_RDWR | OFlag::O_CREAT).unwrap();
            save(&mut file, &self.token).unwrap();
        }
    }
    #[test]
    fn an_owner_launch_token_is_usable_only_once() {
        let mut fixture = Fixture::new();
        assert!(
            launch_token(
                &fixture.run,
                &fixture.token,
                &fixture.token.path,
                &fixture.command
            )
            .is_ok()
        );
        fixture.token.used = true;
        assert!(
            launch_token(
                &fixture.run,
                &fixture.token,
                &fixture.token.path,
                &fixture.command
            )
            .is_err()
        );
    }
    #[test]
    fn an_owner_launch_token_refuses_another_enrolled_id() {
        let mut fixture = Fixture::new();
        fixture.token.id = Some("22222222222222222222222222222222".into());
        assert!(
            launch_token(
                &fixture.run,
                &fixture.token,
                &fixture.token.path,
                &fixture.command
            )
            .is_err()
        );
    }
    #[test]
    fn an_owner_launch_token_refuses_a_changed_command() {
        let mut fixture = Fixture::new();
        fixture.command.push("changed".into());
        assert!(
            launch_token(
                &fixture.run,
                &fixture.token,
                &fixture.token.path,
                &fixture.command
            )
            .is_err()
        );
    }
    #[test]
    fn an_owner_launch_token_refuses_a_brief_even_if_recorded_in_its_command() {
        let mut fixture = Fixture::new();
        let index = fixture
            .command
            .iter()
            .position(|word| word == "--")
            .unwrap();
        fixture
            .command
            .splice(index..index, ["--brief".into(), "task.md".into()]);
        fixture.token.command = fixture.command.clone();
        assert!(
            launch_token(
                &fixture.run,
                &fixture.token,
                &fixture.token.path,
                &fixture.command
            )
            .is_err()
        );
    }
    #[test]
    fn an_owner_launch_token_expires_with_the_issuing_run() {
        let mut fixture = Fixture::new();
        fixture.run.expires = 0;
        fixture.save();
        assert!(context(&fixture.token.path).is_err());
    }
    #[test]
    fn a_planned_config_must_stay_inside_its_private_root() {
        let fixture = Fixture::new();
        assert!(planned(&fixture.run.root, &fixture.run.config).is_ok());
        assert!(
            planned(
                &fixture.run.root,
                &fixture
                    .run
                    .root
                    .parent()
                    .unwrap()
                    .join("outside/board.toml")
            )
            .is_err()
        );
    }
    #[test]
    fn a_planned_config_refuses_an_existing_board_directory() {
        let fixture = Fixture::new();
        std::fs::create_dir(fixture.run.config.parent().unwrap()).unwrap();
        assert!(planned(&fixture.run.root, &fixture.run.config).is_err());
    }

    #[test]
    fn a_planned_board_cannot_escape_its_directory_through_a_symlink() {
        let fixture = Fixture::new();
        let directory = fixture.run.config.parent().unwrap();
        std::fs::create_dir(directory).unwrap();
        let state = directory.join("state");
        let sockets = directory.join("sockets");
        std::fs::create_dir(&state).unwrap();
        std::fs::create_dir(&sockets).unwrap();
        std::fs::write(
            &fixture.run.config,
            format!("[board]\nstate = {state:?}\nsocket_folder = {sockets:?}\n"),
        )
        .unwrap();
        let settings = Config::read(Some(fixture.run.config.clone()))
            .unwrap()
            .board;
        assert!(confined(&fixture.run.config, &settings).is_ok());
        let outside = fixture.run.root.join("other-board");
        std::fs::create_dir(&outside).unwrap();
        std::fs::remove_dir(&state).unwrap();
        std::os::unix::fs::symlink(outside, &state).unwrap();
        assert!(confined(&fixture.run.config, &settings).is_err());
    }
    #[test]
    fn a_held_sub_is_refused_before_a_planned_board_is_created() {
        let fixture = Fixture::new();
        let caller = Caller {
            snapshot: fixture.run.caller.clone(),
            session: fixture.run.session,
            actor: Actor::Sub,
        };
        let request = request(&fixture.run, "create planned demo", "demo");
        assert!(check(&caller, &request).is_err());
        assert!(!fixture.run.config.parent().unwrap().exists());
        assert!(fixture.run.root.join("attempts.jsonl").exists());
    }
    #[test]
    fn cleanup_refuses_another_board() {
        let mut fixture = Fixture::new();
        fixture.token.kind = CLEANUP.into();
        assert!(
            cleanup_scope(
                &fixture.run,
                &fixture.token,
                &fixture.run.root.join("other/board.toml"),
                &[]
            )
            .is_err()
        );
    }
    #[test]
    fn cleanup_refuses_an_id_not_enrolled_by_this_run() {
        let mut fixture = Fixture::new();
        fixture.token.kind = CLEANUP.into();
        assert!(
            cleanup_scope(
                &fixture.run,
                &fixture.token,
                &fixture.run.config,
                &["22222222222222222222222222222222".into()]
            )
            .is_err()
        );
    }
}
