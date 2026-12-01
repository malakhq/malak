//! Exact, single-use child actions of a caller-checked compound operation.
use super::*;
use std::{collections::BTreeMap, fs::File};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::cli) struct Action {
    pub config: PathBuf,
    pub operation: String,
    pub participant: String,
    #[serde(default)]
    pub parameters: Value,
}

#[derive(Deserialize, Serialize)]
struct Target {
    state: PathBuf,
    sockets: PathBuf,
}

impl Target {
    fn read(config: &Path) -> Result<Self, Error> {
        let board = Config::read(Some(config.into()))?.board;
        Ok(Self {
            state: board.state,
            sockets: board.socket_folder,
        })
    }
}

#[derive(Deserialize, Serialize)]
struct Ticket {
    kind: String,
    path: PathBuf,
    issuer: PathBuf,
    account: bool,
    issuer_board_id: Option<String>,
    issuer_target: Option<Target>,
    board_id: Option<String>,
    target: Option<Target>,
    session: SessionIdentity,
    run: SessionIdentity,
    expires: u64,
    /// Exit-only duration, not yet started while the exact launcher lives.
    #[serde(default)]
    report_window_ms: Option<u64>,
    caller: Value,
    action: Action,
    used: bool,
    #[serde(default)]
    delegate: Option<SessionIdentity>,
    #[serde(default)]
    parent: Option<SessionIdentity>,
    #[serde(default)]
    receipt: Option<Value>,
}

fn open(path: &Path) -> Result<(File, Ticket), Error> {
    let (mut file, mut ticket) = permits::open_record::<Ticket>(path)?;
    let root = if ticket.account {
        super::super::board_list::directory()?.join("launches/caller-permits")
    } else {
        permits::folder(&ticket.issuer, false)?
    };
    if ticket.kind != "owner-child-action"
        || ticket.path != path
        || path.parent() != Some(root.as_path())
    {
        return Err(Error::refused("copied or unrelated child action permit"));
    }
    let issuer = pin(
        &ticket.issuer,
        &mut ticket.issuer_board_id,
        ticket.issuer_target.as_ref(),
        ticket.account,
    )?;
    let target = pin(
        &ticket.action.config,
        &mut ticket.board_id,
        ticket.target.as_ref(),
        ticket.account,
    )?;
    if issuer || target {
        permits::write(&mut file, &ticket)?;
    }
    Ok((file, ticket))
}

fn pin(
    config: &Path,
    saved: &mut Option<String>,
    target: Option<&Target>,
    account: bool,
) -> Result<bool, Error> {
    if let Some(expected) = saved {
        if super::super::board_id::read(config)? != *expected {
            return Err(Error::refused("child action board ID changed"));
        }
        return Ok(false);
    }
    let Some(target) = target else {
        if account {
            return Ok(false);
        }
        return Err(Error::refused(
            "new board action has no proven target paths",
        ));
    };
    let actual = Target::read(config)?;
    if actual.state != target.state || actual.sockets != target.sockets {
        return Err(Error::refused(
            "new board paths changed before its action was bound",
        ));
    }
    if let Ok(id) = super::super::board_id::read(config) {
        *saved = Some(id);
        return Ok(true);
    }
    Ok(false)
}

fn scope(action: &Action) -> Scope {
    if matches!(
        action.operation.as_str(),
        "board start"
            | "board stop"
            | "recover"
            | "upgrade"
            | "uninstall"
            | "upgrade finish"
            | "owner order seat"
    ) || action.participant == "lead"
        && matches!(
            action.operation.as_str(),
            "grant" | "rekey" | "reissue" | "release"
        )
    {
        Scope::OwnerOnly
    } else {
        Scope::OwnBoardAndSubs
    }
}

pub(super) fn issue(
    caller: &Caller,
    request: &Request,
    actions: &[Action],
) -> Result<BTreeMap<String, PathBuf>, Error> {
    let mut result = BTreeMap::new();
    if actions.is_empty() {
        return Ok(result);
    }
    let run = std::env::var("MALAK_CALLER_RUN")
        .ok()
        .and_then(|pid| pid.parse().ok())
        .or(Some(std::process::id()))
        .and_then(permits::exact)
        .ok_or_else(|| Error::refused("child actions require a live native recipe run"))?;
    let minutes = Config::read(Some(request.config.clone()))
        .map(|config| config.board.caller_policy.reader_permit_minutes)
        .or_else(|error| {
            if request.audit_root.is_some() {
                Ok(Options::default().reader_permit_minutes)
            } else {
                Err(error)
            }
        })?;
    for (index, action) in actions.iter().enumerate() {
        if !matches!(
            action.operation.as_str(),
            "board start"
                | "board status"
                | "board stop"
                | "channel create"
                | "channel remove"
                | "grant"
                | "revoke"
                | "rekey"
                | "release"
                | "trim"
                | "worker exit"
                | "upgrade finish"
                | "owner order seat"
        ) {
            let error = Error::refused("unsupported compound owner action");
            audit(request, &caller.snapshot, false, &error.to_string())?;
            return Err(error);
        }
        let child = Request {
            effect: Effect::Changes,
            config: action.config.clone(),
            operation: action.operation.clone(),
            participant: action.participant.clone(),
            scope: scope(action),
            confirmation: String::new(),
            prompt: None,
            audit_root: if Config::read(Some(action.config.clone())).is_err()
                || super::new_board(&action.config)
            {
                Some(super::super::board_list::directory()?.join("launches"))
            } else {
                None
            },
        };
        // Only an owner-confirmed lead-up may replace the lead. A seated lead
        // cannot turn a user-supplied plan into broader owner authority.
        if let Err(error) = decision(caller, &child) {
            audit(&child, &caller.snapshot, false, &error.to_string())?;
            return Err(error);
        }
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce)
            .map_err(|_| Error::unavailable("generate child action permit"))?;
        let name = nonce
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            + ".json";
        let root = if let Some(root) = &request.audit_root {
            let directory = super::super::config::private_directory(root)?;
            directory
                .child_or_create("caller-permits".as_ref())
                .map_err(io_error)?;
            root.join("caller-permits")
        } else {
            permits::folder(&request.config, true)?
        };
        let directory = malak_fs::Directory::open(&root).map_err(io_error)?;
        let path = root.join(&name);
        let mut file = directory
            .open_file(&name, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)
            .map_err(io_error)?;
        permits::write(
            &mut file,
            &Ticket {
                kind: "owner-child-action".into(),
                path: path.clone(),
                issuer: request.config.clone(),
                account: request.audit_root.is_some(),
                issuer_board_id: super::super::board_id::read(&request.config).ok(),
                issuer_target: Target::read(&request.config).ok(),
                board_id: super::super::board_id::read(&action.config).ok(),
                target: Target::read(&action.config).ok(),
                session: caller.session,
                run,
                expires: super::super::output::now_ms().saturating_add(minutes * 60_000),
                report_window_ms: None,
                caller: caller.snapshot.clone(),
                action: action.clone(),
                used: false,
                delegate: None,
                parent: None,
                receipt: None,
            },
        )?;
        result.insert(format!("action:{index}"), path);
    }
    Ok(result)
}

fn paths() -> Vec<PathBuf> {
    let mut paths = std::env::var("MALAK_CALLER_PERMITS")
        .ok()
        .and_then(|value| serde_json::from_str::<BTreeMap<String, PathBuf>>(&value).ok())
        .unwrap_or_default()
        .into_values()
        .collect::<Vec<_>>();
    if let Some(path) = std::env::var_os("MALAK_CALLER_ACTION") {
        paths.push(path.into());
    }
    paths
}

fn participant_matches(action: &Action, request: &Request) -> Result<bool, Error> {
    if action.participant == request.participant {
        return Ok(true);
    }
    if !matches!(
        request.operation.as_str(),
        "grant" | "rekey" | "release" | "revoke" | "worker exit"
    ) {
        return Ok(false);
    }
    let status = owner_commands::status(&mut owner(Some(request.config.clone()))?, &[])?;
    Ok(status["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|person| {
            person["id"] == request.participant
                && person["name"] == action.participant
                && person["revoked"] == false
        }))
}

fn same_config(expected: &Path, actual: &Path) -> bool {
    expected.is_absolute() && expected == actual
        || std::fs::canonicalize(expected).is_ok_and(|expected| {
            std::fs::canonicalize(actual).is_ok_and(|actual| actual == expected)
        })
}

fn parameters(action: &Action, request: &Request) -> Value {
    // @id is bound to the proven participant selected above. This lets a
    // displayed pre-enrolment plan name its future inbox without guessing IDs.
    fn bind(value: &Value, id: &str) -> Value {
        match value {
            Value::String(text) => json!(text.replace("@id", id)),
            Value::Array(values) => {
                Value::Array(values.iter().map(|value| bind(value, id)).collect())
            }
            Value::Object(values) => Value::Object(
                values
                    .iter()
                    .map(|(key, value)| (key.replace("@id", id), bind(value, id)))
                    .collect(),
            ),
            value => value.clone(),
        }
    }
    let mut expected = bind(&action.parameters, &request.participant);
    if request.operation == "rekey"
        && request.participant == "lead"
        && expected["fingerprint"] == "@current-lead-fingerprint"
        && let Ok(status) = owner(Some(request.config.clone()))
            .and_then(|mut owner| owner_commands::status(&mut owner, &[("id", "lead")]))
    {
        expected["fingerprint"] = status["participants"][0]["fingerprint"].clone();
    }
    expected
}

fn validate(
    ticket: &Ticket,
    request: &Request,
    actual: &Value,
    session: SessionIdentity,
    now: u64,
) -> Result<(), Error> {
    if ticket.report_window_ms.is_some_and(|window| {
        !(60_000..=60 * 60_000).contains(&window)
            || ticket.action.operation != "worker exit"
            || ticket.delegate != Some(ticket.run)
            || ticket.parent != Some(ticket.run)
    }) {
        return Err(Error::refused("invalid deferred exit-report continuation"));
    }
    if ticket.session != session && ticket.delegate != Some(session)
        || permits::exact(ticket.run.pid) != Some(ticket.run)
        || ticket.report_window_ms.is_none() && now >= ticket.expires
    {
        return Err(Error::refused(
            "child action permit belongs to another session or has expired",
        ));
    }
    if ticket.parent.is_some_and(|parent| {
        permits::exact(nix::unistd::getppid().as_raw() as u32) != Some(parent)
    }) {
        return Err(Error::refused(
            "child action permit belongs to another launcher",
        ));
    }
    if ticket.used {
        return Err(Error::refused("child action permit was already used"));
    }
    if ticket.action.operation != request.operation
        || !participant_matches(&ticket.action, request)?
        || parameters(&ticket.action, request) != *actual
    {
        return Err(Error::refused(
            "child action permit does not match this operation, participant or parameters",
        ));
    }
    let same = ticket.board_id.as_ref().map_or_else(
        || same_config(&ticket.action.config, &request.config),
        |id| super::super::board_id::read(&request.config).is_ok_and(|current| current == *id),
    );
    if !same {
        return Err(Error::refused(
            "child action permit names a different board",
        ));
    }
    Ok(())
}

pub(super) fn issue_exit(
    caller: &Caller,
    config: &Path,
    id: &str,
    result_path: &Path,
    trace: &str,
    launcher: SessionIdentity,
) -> Result<PathBuf, Error> {
    let request = Request {
        effect: Effect::Changes,
        config: config.into(),
        operation: "worker exit".into(),
        participant: id.into(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    };
    // The registration checker has already proven this exact issued ID.
    let issuing = Caller {
        snapshot: caller.snapshot.clone(),
        session: caller.session,
        actor: Actor::Owner,
    };
    let action = Action {
        config: config.into(),
        operation: "worker exit".into(),
        participant: id.into(),
        parameters: json!({"path":result_path,"trace":trace}),
    };
    let permits = issue(&issuing, &request, &[action])?;
    let path = permits
        .into_values()
        .next()
        .ok_or_else(|| Error::unavailable("missing worker exit permit"))?;
    let (mut file, mut ticket) = open(&path)?;
    ticket.run = launcher;
    ticket.delegate = Some(launcher);
    ticket.parent = Some(launcher);
    ticket.report_window_ms = Some(
        Config::read(Some(config.into()))?
            .board
            .caller_policy
            .reader_permit_minutes
            * 60_000,
    );
    permits::write(&mut file, &ticket)?;
    audit(
        &request,
        &caller.snapshot,
        true,
        "authorised exact launcher exit report",
    )?;
    Ok(path)
}

pub(in crate::cli) fn worker_exit(
    config: Option<PathBuf>,
    id: &str,
    status: &str,
    path: &str,
    trace: &str,
    mut report: impl FnMut() -> Result<Value, Error>,
) -> Result<Value, Error> {
    let config = std::path::absolute(config.map_or_else(super::super::config::default_path, Ok)?)
        .map_err(io_error)?;
    let caller = capture(&config, None, std::env::args().collect())?;
    let request = Request {
        effect: Effect::Changes,
        config: config.clone(),
        operation: "worker exit".into(),
        participant: id.into(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: board_names::name(&super::super::board_group::Entry::read(config.clone())),
        prompt: None,
        audit_root: None,
    };
    let Some(permit) = std::env::var_os("MALAK_CALLER_ACTION").map(PathBuf::from) else {
        super::check(&caller, &request)?;
        return report();
    };
    let (mut file, mut ticket) = match open(&permit) {
        Ok(context) => context,
        Err(error) => {
            audit(&request, &caller.snapshot, false, &error.to_string())?;
            return Err(error);
        }
    };
    let saved_status = ticket
        .action
        .parameters
        .as_object_mut()
        .and_then(|parameters| parameters.remove("status"));
    let cached = ticket.receipt.take();
    // A completed logical operation may return its saved receipt without
    // replaying an owner operation. An interrupted operation without a receipt
    // keeps the same bound parameters until the launcher resolves its outcome.
    let was_used = ticket.used;
    if cached.is_some() {
        ticket.used = false;
    }
    if let Err(error) = validate(
        &ticket,
        &request,
        &json!({"path":path,"trace":trace}),
        caller.session,
        super::super::output::now_ms(),
    ) {
        audit(&request, &ticket.caller, false, &error.to_string())?;
        return Err(error);
    }
    if let Err(error) = exit_status(saved_status.as_ref(), status) {
        audit(&request, &ticket.caller, false, &error.to_string())?;
        return Err(error);
    }
    if let Some(mut receipt) = cached {
        audit(
            &request,
            &ticket.caller,
            true,
            "returned saved launcher exit receipt",
        )?;
        receipt["duplicate"] = json!(true);
        return Ok(receipt);
    }
    if was_used {
        return Err(Error::refused("worker exit permit was already consumed"));
    }
    // Bind the previously unknown exit status before sending. A connection
    // failure leaves only this exact logical operation pending, so the existing
    // launcher retry loop can reconnect without authorising another report.
    start_report_window(&mut ticket, super::super::output::now_ms());
    ticket.action.parameters["status"] = json!(status);
    permits::write(&mut file, &ticket)?;
    audit(
        &request,
        &ticket.caller,
        true,
        "authorised exact launcher exit attempt",
    )?;
    let result = report();
    match &result {
        Ok(receipt) => {
            ticket.used = true;
            ticket.receipt = Some(receipt.clone());
        }
        Err(error) => {
            ticket.used = !super::super::participant::report_connection_failed(error);
            audit(&request, &ticket.caller, false, &error.to_string())?;
        }
    }
    permits::write(&mut file, &ticket)?;
    result
}

fn exit_status(saved: Option<&Value>, status: &str) -> Result<(), Error> {
    if saved.is_some_and(|saved| saved != status) {
        return Err(Error::refused("worker exit retry changed its status"));
    }
    Ok(())
}

fn start_report_window(ticket: &mut Ticket, now: u64) {
    if let Some(window) = ticket.report_window_ms.take() {
        ticket.expires = now.saturating_add(window);
    }
}

pub(super) fn check(
    caller: &Caller,
    request: &Request,
    actual: &Value,
) -> Result<Option<Authorisation>, Error> {
    let mut wrong_board = None;
    let selected = std::env::var_os("MALAK_CALLER_ACTION").map(PathBuf::from);
    let strict = selected.is_some();
    let candidates = selected.map_or_else(paths, |path| vec![path]);
    for path in candidates {
        // Registration and demo tokens share the environment but have their
        // own schemas. Never mistake either for an action capability.
        let (mut file, mut ticket) = match open(&path) {
            Ok(context) => context,
            Err(error) if strict => {
                audit(request, &caller.snapshot, false, &error.to_string())?;
                return Err(error);
            }
            Err(_) => continue,
        };
        if ticket.action.operation != request.operation
            || !participant_matches(&ticket.action, request)?
            || parameters(&ticket.action, request) != *actual
        {
            if strict {
                let error = Error::refused(
                    "selected child action permit does not match this operation, participant or parameters",
                );
                audit(request, &ticket.caller, false, &error.to_string())?;
                return Err(error);
            }
            continue;
        }
        let same_board = ticket.board_id.as_ref().map_or_else(
            || same_config(&ticket.action.config, &request.config),
            |id| super::super::board_id::read(&request.config).is_ok_and(|actual| actual == *id),
        );
        if !same_board {
            wrong_board = Some(ticket.caller);
            continue;
        }
        let result = validate(
            &ticket,
            request,
            actual,
            caller.session,
            super::super::output::now_ms(),
        );
        match result {
            Ok(()) => {
                ticket.used = true;
                permits::write(&mut file, &ticket)?;
                audit(
                    request,
                    &ticket.caller,
                    true,
                    "consumed exact compound action permit",
                )?;
                return Ok(Some(Authorisation {
                    config: request.config.clone(),
                    recipe: request.operation.clone(),
                    name: request.participant.clone(),
                    caller: ticket.caller,
                    authority: "compound action permit",
                    permits: Default::default(),
                }));
            }
            Err(error) => {
                audit(request, &ticket.caller, false, &error.to_string())?;
                return Err(error);
            }
        }
    }
    if let Some(caller) = wrong_board {
        let error = Error::refused("child action permit names a different board");
        audit(request, &caller, false, &error.to_string())?;
        return Err(error);
    }
    Ok(None)
}

pub(super) fn metadata(caller: &Caller, config: &Path) -> Result<Option<MetadataScope>, Error> {
    let mut found = None;
    let mut names = vec!["lead".to_owned()];
    let mut channels = Vec::new();
    for path in paths() {
        let Ok((_, ticket)) = open(&path) else {
            continue;
        };
        if ticket.session != caller.session
            || permits::exact(ticket.run.pid) != Some(ticket.run)
            || super::super::output::now_ms() >= ticket.expires
        {
            continue;
        }
        let matches = ticket.board_id.as_ref().map_or_else(
            || same_config(&ticket.action.config, config),
            |id| super::super::board_id::read(config).is_ok_and(|actual| actual == *id),
        );
        if !matches {
            continue;
        }
        found = Some(ticket.caller);
        match ticket.action.operation.as_str() {
            "channel create" | "channel remove" | "trim" => {
                channels.push(ticket.action.participant)
            }
            "grant" | "rekey" | "revoke" | "release" | "worker exit" => {
                names.push(ticket.action.participant)
            }
            _ => (),
        }
    }
    Ok(found.map(|caller| (caller, names, channels)))
}

pub(super) fn cleanup(config: &Path) {
    if let Ok(root) = permits::folder(config, false) {
        cleanup_root(&root);
    }
}

pub(super) fn cleanup_account() {
    if let Ok(root) = super::super::board_list::directory() {
        cleanup_root(&root.join("launches/caller-permits"));
    }
}

fn cleanup_root(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if let Ok((_, ticket)) = permits::open_record::<Ticket>(&entry.path())
            && ticket.kind == "owner-child-action"
            && ticket.path == entry.path()
            && ticket.path.parent() == Some(root)
            && ticket.run.pid == std::process::id()
            && permits::exact(ticket.run.pid) == Some(ticket.run)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub(in crate::cli) fn startup_consumed(permits: &BTreeMap<String, PathBuf>) -> Result<bool, Error> {
    for path in permits.values() {
        let (_, ticket) = open(path)?;
        if !ticket.used {
            if super::super::output::now_ms() >= ticket.expires {
                return Err(Error::unavailable(
                    "board startup authorisation expired before the child accepted it",
                ));
            }
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_testkit::unix_socket::SocketDir;

    struct Fixture {
        _root: SocketDir,
        ticket: Ticket,
        request: Request,
    }
    impl Fixture {
        fn new() -> Self {
            let root = SocketDir::new().unwrap();
            let config = super::super::super::board_id::test_config(root.path());
            let session = permits::exact(std::process::id()).unwrap();
            let action = Action {
                config: config.clone(),
                operation: "channel create".into(),
                participant: "facts".into(),
                parameters: Value::Null,
            };
            let ticket = Ticket {
                kind: "owner-child-action".into(),
                path: root.path().join("permit.json"),
                issuer: config.clone(),
                account: false,
                issuer_board_id: Some(super::super::super::board_id::read(&config).unwrap()),
                issuer_target: Some(Target::read(&config).unwrap()),
                board_id: Some(super::super::super::board_id::read(&config).unwrap()),
                target: Some(Target::read(&config).unwrap()),
                session,
                run: session,
                expires: 100,
                report_window_ms: None,
                caller: json!({"session":session}),
                action,
                used: false,
                delegate: None,
                parent: None,
                receipt: None,
            };
            let request = Request {
                effect: Effect::Changes,
                config,
                operation: "channel create".into(),
                participant: "facts".into(),
                scope: Scope::OwnBoardAndSubs,
                confirmation: String::new(),
                prompt: None,
                audit_root: None,
            };
            Self {
                _root: root,
                ticket,
                request,
            }
        }
        fn check(&self) -> Result<(), Error> {
            validate(
                &self.ticket,
                &self.request,
                &Value::Null,
                self.ticket.session,
                0,
            )
        }

        fn exit() -> Self {
            let mut fixture = Self::new();
            let launcher = permits::exact(nix::unistd::getppid().as_raw() as u32).unwrap();
            fixture.ticket.run = launcher;
            fixture.ticket.delegate = Some(launcher);
            fixture.ticket.parent = Some(launcher);
            fixture.ticket.action.operation = "worker exit".into();
            fixture.ticket.action.participant = "11111111111111111111111111111111".into();
            fixture.ticket.action.parameters =
                json!({"path":fixture._root.path().join("out"),"trace":"trace"});
            fixture.ticket.report_window_ms = Some(60_000);
            fixture.request.operation = fixture.ticket.action.operation.clone();
            fixture.request.participant = fixture.ticket.action.participant.clone();
            fixture
        }

        fn exit_at(&self, now: u64) -> Result<(), Error> {
            validate(
                &self.ticket,
                &self.request,
                &self.ticket.action.parameters,
                self.ticket.session,
                now,
            )
        }
    }

    #[test]
    fn an_exact_live_child_action_is_allowed() {
        assert!(Fixture::new().check().is_ok());
    }
    #[test]
    fn a_consumed_child_action_cannot_be_replayed() {
        let mut f = Fixture::new();
        f.ticket.used = true;
        assert!(f.check().unwrap_err().to_string().contains("already used"));
    }

    #[test]
    fn an_exit_window_starts_after_a_long_live_job() {
        let mut f = Fixture::exit();
        let finished = 24 * 60 * 60_000;
        assert!(f.exit_at(finished).is_ok());
        start_report_window(&mut f.ticket, finished);
        assert_eq!(f.ticket.expires, finished + 60_000);
        assert!(f.exit_at(finished + 59_999).is_ok());
        assert!(f.exit_at(finished + 60_000).is_err());
    }

    #[test]
    fn an_exit_continuation_refuses_a_dead_or_reused_launcher() {
        let mut f = Fixture::exit();
        f.ticket.run.start_time += 1;
        f.ticket.delegate = Some(f.ticket.run);
        f.ticket.parent = Some(f.ticket.run);
        assert!(f.exit_at(24 * 60 * 60_000).is_err());
        assert_eq!(f.ticket.report_window_ms, Some(60_000));
    }

    #[test]
    fn an_exit_continuation_refuses_another_live_parent() {
        let mut f = Fixture::exit();
        let mut other = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let identity = permits::exact(other.id()).unwrap();
        f.ticket.run = identity;
        f.ticket.delegate = Some(identity);
        f.ticket.parent = Some(identity);
        let refused = f.exit_at(24 * 60 * 60_000);
        let _ = other.kill();
        let _ = other.wait();
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("another launcher")
        );
        assert_eq!(f.ticket.report_window_ms, Some(60_000));
    }

    #[test]
    fn exit_retries_keep_the_first_deadline_and_status() {
        let mut f = Fixture::exit();
        start_report_window(&mut f.ticket, 1_000);
        let fixed = json!("0");
        assert!(exit_status(Some(&fixed), "0").is_ok());
        assert!(exit_status(Some(&fixed), "1").is_err());
        start_report_window(&mut f.ticket, 50_000);
        assert_eq!(f.ticket.expires, 61_000);
        assert!(f.exit_at(60_999).is_ok());
        assert!(f.exit_at(61_000).is_err());
    }
    #[test]
    fn a_child_action_cannot_name_another_participant() {
        let mut f = Fixture::new();
        f.request.participant = "other".into();
        assert!(f.check().is_err());
    }
    #[test]
    fn a_child_action_cannot_name_another_board() {
        let mut f = Fixture::new();
        let other = SocketDir::new().unwrap();
        f.request.config = super::super::super::board_id::test_config(other.path());
        assert!(
            f.check()
                .unwrap_err()
                .to_string()
                .contains("different board")
        );
    }
    #[test]
    fn an_expired_child_action_is_refused() {
        let mut f = Fixture::new();
        f.ticket.expires = 0;
        assert!(f.check().unwrap_err().to_string().contains("expired"));
    }
    #[test]
    fn a_child_action_cannot_change_its_parameters() {
        let f = Fixture::new();
        assert!(
            validate(
                &f.ticket,
                &f.request,
                &json!({"unplanned":true}),
                f.ticket.session,
                0
            )
            .is_err()
        );
    }
    #[test]
    fn a_child_action_cannot_move_to_another_native_session() {
        let f = Fixture::new();
        let session = SessionIdentity {
            pid: f.ticket.session.pid,
            start_time: f.ticket.session.start_time + 1,
        };
        assert!(validate(&f.ticket, &f.request, &Value::Null, session, 0).is_err());
    }

    #[test]
    fn a_new_board_action_binds_to_the_key_at_its_proven_paths() {
        let f = Fixture::new();
        let mut id = None;
        assert!(pin(&f.request.config, &mut id, f.ticket.target.as_ref(), false).unwrap());
        assert_eq!(id, f.ticket.board_id);
    }

    #[test]
    fn an_unbound_board_action_cannot_follow_redirected_paths() {
        let f = Fixture::new();
        let other = SocketDir::new().unwrap();
        let config = super::super::super::board_id::test_config(other.path());
        let mut id = None;
        assert!(pin(&config, &mut id, f.ticket.target.as_ref(), false).is_err());
        assert!(id.is_none());
    }

    #[test]
    fn a_bound_board_action_refuses_a_replacement_board_key() {
        let f = Fixture::new();
        let other = SocketDir::new().unwrap();
        let config = super::super::super::board_id::test_config(other.path());
        let mut id = f.ticket.board_id.clone();
        assert!(pin(&config, &mut id, f.ticket.target.as_ref(), false).is_err());
    }
}
