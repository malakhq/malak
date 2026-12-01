//! Shared CLI caller policy for participant and owner operations.
//!
//! Owner handlers capture the real local caller, then call `check` with their
//! operation, board, participant and required scope before issuing an owner
//! request. A held Seat never becomes the owner by opening a terminal. Leads
//! act only on their own board/subs; subs and foreign Seats are refused. An
//! unseated owner needs typed confirmation for a changing operation. Every outcome is
//! recorded in the target board's owner-only launch audit. This is CLI policy,
//! not a wire boundary: same-user raw owner clients remain trusted at the owner door.

use super::{
    board_names,
    config::{Config, io_error},
    owner, owner_commands,
};
use malak::Error;
use malak_core::HandoverFile;
use malak_fs::check_user_permissions;
use nix::{fcntl::OFlag, unistd::geteuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
};

mod actions;
mod audit_log;
mod demo;
mod operation;
pub(in crate::cli) use actions::Action as ChildAction;
pub(in crate::cli) use actions::startup_consumed;
pub(in crate::cli) use actions::worker_exit;
pub(in crate::cli) use audit_log::append as audit;
pub(in crate::cli) use operation::Operation;
pub(in crate::cli) mod account;
pub(in crate::cli) mod metadata;
pub(in crate::cli) mod owner_reader;
mod permits;
mod seats;
pub(in crate::cli) use seats::{
    configure_seat, identity_seat, reject_legacy_seat, seat_path, selected_seat,
};
pub(in crate::cli) mod retention;
pub(in crate::cli) use demo::{
    authorise_launch, bind_created, cleanup as cleanup_demo, close as close_demo, consume_launch,
    finish_enrol,
};
pub(in crate::cli) use permits::{
    Plan, authorise_exit, capture_enrol, cleanup_run, enrol as check_enrol, finish_registration,
    reader_grant, reader_replacement, record_reader,
};

type MetadataScope = (Value, Vec<String>, Vec<String>);

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::cli) struct Options {
    pub reader_permit_minutes: u64,
    pub audit_lock_timeout_ms: u64,
    pub stop_sessions_grace_ms: u64,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            reader_permit_minutes: 10,
            audit_lock_timeout_ms: 3000,
            stop_sessions_grace_ms: 10000,
        }
    }
}
impl Options {
    pub fn validate(&self) -> Result<(), Error> {
        if !(1..=60).contains(&self.reader_permit_minutes) {
            Err(Error::refused(
                "caller_policy.reader_permit_minutes must be between 1 and 60 (default 10)",
            ))
        } else if !(1..=60000).contains(&self.audit_lock_timeout_ms) {
            Err(Error::refused(
                "caller_policy.audit_lock_timeout_ms must be between 1 and 60000 (default 3000)",
            ))
        } else if !(1..=120000).contains(&self.stop_sessions_grace_ms) {
            Err(Error::refused(
                "caller_policy.stop_sessions_grace_ms must be between 1 and 120000 (default 10000)",
            ))
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
pub(in crate::cli) struct SessionIdentity {
    pub pid: u32,
    pub start_time: u64,
}

#[derive(Clone)]
enum Actor {
    Owner,
    Lead { home: PathBuf, bound: bool },
    Sub,
    InvalidSeat,
    MissingSeat(PathBuf),
    UnknownBinding(PathBuf),
}

pub(in crate::cli) struct Caller {
    pub snapshot: Value,
    pub session: SessionIdentity,
    actor: Actor,
}

/// The handler chooses scope; an untrusted caller never supplies a permission.
#[derive(Clone, Copy)]
pub(in crate::cli) enum Scope {
    OwnBoardAndSubs,
    OwnerOnly,
    ExistingTopLead,
}

/// Declared by the handler, never inferred from arguments or caller input.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::cli) enum Effect {
    ReadOnly,
    Changes,
}

#[derive(Clone)]
pub(in crate::cli) struct Request {
    pub config: PathBuf,
    pub operation: String,
    pub participant: String,
    pub scope: Scope,
    pub effect: Effect,
    /// The exact single line the owner must type. The handler may name the
    /// participant (top switch) or the board (ordinary owner enrolment).
    pub confirmation: String,
    pub prompt: Option<String>,
    pub audit_root: Option<PathBuf>,
}

#[derive(Clone, Serialize)]
pub(in crate::cli) struct Authorisation {
    pub config: PathBuf,
    pub recipe: String,
    pub name: String,
    pub caller: Value,
    pub authority: &'static str,
    pub permits: std::collections::BTreeMap<String, PathBuf>,
}

fn same(session: &Value, expected: SessionIdentity) -> bool {
    session["pid"].as_u64() == Some(u64::from(expected.pid))
        && session["start_time"].as_u64() == Some(expected.start_time)
}

fn bound(person: &Value, expected: SessionIdentity) -> bool {
    person["revoked"] != true
        && person["claim"]["state"] == "bound"
        && same(&person["claim"]["session"], expected)
}

/// Capture only the caller's own Seat. Status supplies binding metadata; this
/// never reads another participant's credential file. An explicit/inherited
/// invalid Seat is a refusal, not an opportunity to fall back to owner power.
pub(in crate::cli) fn capture(
    target: &Path,
    seat_file: Option<PathBuf>,
    command: Vec<String>,
) -> Result<Caller, Error> {
    let process = malak_transport_unix::local_session_process()
        .ok_or_else(|| Error::refused("cannot identify the local caller session"))?;
    let session = SessionIdentity {
        pid: process.identity.pid,
        start_time: process.identity.start_time,
    };
    let mut snapshot = json!({"session":session,"participant":null,"home_board":null,"home_board_id":null,"home_config":null,"cwd":std::env::current_dir().map_err(io_error)?,"command":command});
    let selected = seat_file.or_else(selected_seat);
    let mut paths = vec![target.to_owned()];
    paths.extend(
        board_names::list_quiet()?
            .into_iter()
            .map(|entry| entry.path),
    );
    paths.sort();
    paths.dedup();
    if let Some(file) = selected {
        super::org::orders::owner::refuse_path(Some(target), &file)?;
        let key = match HandoverFile::read(&file) {
            Ok(key) => key,
            Err(_) => {
                let actor = if file
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                {
                    Actor::MissingSeat(file)
                } else {
                    Actor::InvalidSeat
                };
                return Ok(Caller {
                    snapshot,
                    session,
                    actor,
                });
            }
        };
        for path in paths {
            let Ok(config) = Config::read(Some(path.clone())) else {
                continue;
            };
            if config.board.check_seat(&file, &key).is_err() {
                continue;
            }
            let (home, registered) = home_label(&path)?;
            snapshot["participant"] = json!(key.id().as_str());
            snapshot["home_board"] = json!(home);
            snapshot["home_board_id"] = json!(super::board_id::read(&path)?);
            snapshot["home_config"] = json!(registered);
            let status = match super::owner_for_board_quiet(&config.board)
                .and_then(|(mut owner, _, _)| owner_commands::status(&mut owner, &[]))
            {
                Ok(status) => status,
                Err(_) => {
                    // An offline board cannot prove this Seat's current key or
                    // binding. Retain its caller attribution and refuse owner
                    // fallback through the same audited policy decision.
                    return Ok(Caller {
                        snapshot,
                        session,
                        actor: Actor::InvalidSeat,
                    });
                }
            };
            let person = status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|person| person["id"] == snapshot["participant"]);
            let fingerprint = super::participant::seat_fingerprint(&key)?;
            if person.is_none_or(|person| {
                person["revoked"] == true || person["fingerprint"] != fingerprint
            }) {
                return Ok(Caller {
                    snapshot,
                    session,
                    actor: Actor::InvalidSeat,
                });
            }
            let is_bound = person.is_some_and(|person| bound(person, session));
            let actor = if snapshot["participant"] == "lead" {
                Actor::Lead {
                    home: path,
                    bound: is_bound,
                }
            } else {
                Actor::Sub
            };
            return Ok(Caller {
                snapshot,
                session,
                actor,
            });
        }
        return Ok(Caller {
            snapshot,
            session,
            actor: Actor::InvalidSeat,
        });
    }
    let mut found: Option<(PathBuf, String, bool)> = None;
    let mut unknown = None;
    for path in paths {
        // Classification must not emit another board's version warnings or
        // consume the warning intended for the user's selected target.
        let Ok(config) = Config::read(Some(path.clone())) else {
            continue;
        };
        let status = super::owner_for_board_quiet(&config.board)
            .and_then(|(mut owner, _, _)| owner_commands::status(&mut owner, &[]));
        let ids = match status {
            Ok(status) => status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|person| bound(person, session))
                .filter_map(|person| person["id"].as_str().map(str::to_owned))
                .collect(),
            Err(_) => {
                match malak_core::inspect_session_claim(&config.board.state, process.identity) {
                    malak_core::SessionClaim::Bound(id) => vec![id.as_str().to_owned()],
                    malak_core::SessionClaim::Unbound | malak_core::SessionClaim::NeverRan => {
                        Vec::new()
                    }
                    malak_core::SessionClaim::Unknown => {
                        if unknown.is_none() || path == target {
                            unknown = Some(path.clone());
                        }
                        Vec::new()
                    }
                }
            }
        };
        for id in ids {
            let lead = id == "lead";
            if found
                .as_ref()
                .is_none_or(|(_, _, prior_lead)| lead && (!prior_lead || path == target))
            {
                found = Some((path.clone(), id, lead));
            }
        }
    }
    let actor = if let Some((home, id, lead)) = found {
        snapshot["participant"] = json!(id);
        let (label, registered) = home_label(&home)?;
        snapshot["home_board"] = json!(label);
        snapshot["home_board_id"] = json!(super::board_id::read(&home)?);
        snapshot["home_config"] = json!(registered);
        if lead {
            Actor::Lead { home, bound: true }
        } else {
            Actor::Sub
        }
    } else if let Some(board) = unknown {
        Actor::UnknownBinding(board)
    } else {
        Actor::Owner
    };
    Ok(Caller {
        snapshot,
        session,
        actor,
    })
}

fn same_board(left: &Path, right: &Path) -> bool {
    super::board_id::same(left, right)
}

fn home_label(config: &Path) -> Result<(String, PathBuf), Error> {
    super::org::seats::home_label(config)
}

fn decision(caller: &Caller, request: &Request) -> Result<&'static str, Error> {
    if !matches!(caller.actor, Actor::Owner)
        && matches!(
            request.operation.as_str(),
            "grant" | "rekey" | "reissue" | "release" | "revoke"
        )
        && super::org::seats::load(&request.config)?
            .and_then(|roster| roster.owner)
            .is_some_and(|owner| request.participant == owner.id || request.participant == "owner")
    {
        return Err(Error::refused(
            "the owner order seat is owner-only; a seated caller cannot change it",
        ));
    }
    if matches!(request.scope, Scope::ExistingTopLead)
        && !matches!(&caller.actor,Actor::Lead{home,bound:true} if same_board(home,&request.config))
    {
        return Err(Error::refused(
            "lead-up cannot activate or take over the organisation top board; the owner must use top add and top switch with typed confirmation",
        ));
    }
    let name = board_names::name(&super::board_group::Entry::read(request.config.clone()));
    let home = caller.snapshot["home_board"]
        .as_str()
        .map(|name| format!(" You lead board '{name}'."))
        .unwrap_or_default();
    let registered = caller.snapshot["home_config"]
        .as_str()
        .map(|path| format!(" Registered config: {path}."))
        .unwrap_or_default();
    match &caller.actor {
        Actor::Lead {
            home: board,
            bound: true,
        } if same_board(board, &request.config) => match request.scope {
            Scope::OwnBoardAndSubs => Ok("bound lead"),
            Scope::OwnerOnly => Err(Error::refused(format!(
                "{} is owner-only on board {name:?}; a lead Seat cannot become the owner at a terminal",
                request.operation
            ))),
            Scope::ExistingTopLead => {
                let roster = super::org::seats::load(&request.config)?;
                if roster
                    .as_ref()
                    .and_then(|roster| roster.top_lead.as_ref())
                    .is_some_and(|top| same(&top["session"], caller.session))
                {
                    Ok("bound lead")
                } else {
                    Err(Error::refused(
                        "lead-up cannot activate or take over the organisation top board; the owner must use top add and top switch with typed confirmation",
                    ))
                }
            }
        },
        Actor::Lead { .. } => Err(Error::refused(format!(
            "only board {name:?}'s bound lead session may {} {}.{home}{registered}",
            request.operation, request.participant
        ))),
        Actor::Sub => Err(Error::refused(
            "a sub Seat cannot perform owner operations, even at a terminal",
        )),
        Actor::InvalidSeat => Err(Error::refused(
            "the caller Seat could not be proven; refusing owner fallback",
        )),
        Actor::MissingSeat(path) => Err(Error::refused(format!(
            "no seat file at {}; refusing owner fallback",
            path.display()
        ))),
        Actor::UnknownBinding(board) if request.effect == Effect::Changes => {
            let name = board_names::name(&super::board_group::Entry::read(board.clone()));
            Err(Error::refused(format!(
                "session claims are unknown for offline board {name:?} ({}): stored state is incomplete, unreadable or changed; refusing owner fallback; start the board, or run from a terminal not bound to a seat; recover or board start --claims-unknown requires typed owner confirmation and relies on same-user trust",
                board.display()
            )))
        }
        Actor::UnknownBinding(_) => Ok("owner terminal"),
        Actor::Owner if matches!(request.scope, Scope::ExistingTopLead) => Err(Error::refused(
            "lead-up cannot activate or take over the organisation top board; the owner must use top add and top switch with typed confirmation",
        )),
        Actor::Owner => Ok("owner terminal"),
    }
}

/// The sole policy decision for owner-facing CLI handlers. A caller holding a
/// Seat is evaluated before terminal handling, so a sub/foreign lead cannot
/// promote itself by supplying a TTY. Failed confirmation is audited too.
pub(in crate::cli) fn check(caller: &Caller, request: &Request) -> Result<Authorisation, Error> {
    let confirmation = if request.effect == Effect::ReadOnly {
        false
    } else if request.operation == "board start" {
        !new_board(&request.config)
    } else if request.operation == "board stop" {
        Config::read(Some(request.config.clone()))
            .and_then(|config| super::board_group::is_running(&config.board))
            .unwrap_or(true)
    } else {
        true
    };
    check_confirmation(caller, request, confirmation)
}

fn new_board(config: &Path) -> bool {
    let state = match Config::read(Some(config.into())) {
        Ok(config) => config.board.state,
        Err(_)
            if config
                == super::config::default_path()
                    .ok()
                    .as_deref()
                    .unwrap_or(Path::new(""))
                && config
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            let Some(home) = std::env::home_dir() else {
                return false;
            };
            home.join(".malak/default/state")
        }
        Err(_) => return false,
    };
    state
        .symlink_metadata()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// Claim the previously absent state directory atomically. A second startup
/// cannot turn the fresh-board exception into an unconfirmed existing start.
pub(in crate::cli) fn reserve_start(
    config: &super::config::Board,
    proof: &Authorisation,
) -> Result<(), Error> {
    if proof.authority != "unseated owner; fresh state needs no prompt" {
        return Ok(());
    }
    let parent = config
        .state
        .parent()
        .ok_or_else(|| Error::refused("board state has no parent"))?;
    if super::config::open_owned_directory(parent, false)
        .map_err(io_error)?
        .is_none()
    {
        super::config::ensure_folder(parent)?;
    }
    let directory = malak_fs::Directory::open(parent).map_err(io_error)?;
    let (_, created) = directory
        .child_or_create(
            config
                .state
                .file_name()
                .ok_or_else(|| Error::refused("board state has no filename"))?,
        )
        .map_err(io_error)?;
    if !created {
        let request = Request {
            effect: Effect::Changes,
            config: proof.config.clone(),
            operation: "board start".into(),
            participant: "board".into(),
            scope: Scope::OwnerOnly,
            confirmation: String::new(),
            prompt: None,
            audit_root: None,
        };
        let error = Error::refused(
            "board state appeared after the fresh-board check; start it again with typed owner confirmation",
        );
        audit(&request, &proof.caller, false, &error.to_string())?;
        return Err(error);
    }
    directory.sync().map_err(io_error)
}

fn check_confirmation(
    caller: &Caller,
    request: &Request,
    confirmation: bool,
) -> Result<Authorisation, Error> {
    let result = (|| {
        let authority = decision(caller, request)?;
        if authority == "owner terminal" && confirmation {
            if !std::io::stdin().is_terminal() {
                return Err(Error::refused(if request.operation == "release" {
                    "session release requires interactive owner confirmation with typed input"
                } else {
                    "owner operations require typed confirmation at an interactive terminal"
                }));
            }
            let prompt = request.prompt.clone().unwrap_or_else(|| {
                format!(
                    "Type {} to {} {}: ",
                    request.confirmation, request.operation, request.participant
                )
            });
            eprint!("{prompt}");
            std::io::stderr().flush().map_err(io_error)?;
            let mut response = String::new();
            std::io::stdin()
                .read_line(&mut response)
                .map_err(io_error)?;
            if response.trim() != request.confirmation {
                return Err(Error::refused("owner confirmation did not match"));
            }
        }
        Ok(Authorisation {
            config: request.config.clone(),
            recipe: request.operation.clone(),
            name: request.participant.clone(),
            caller: caller.snapshot.clone(),
            authority: if authority == "owner terminal"
                && !confirmation
                && request.effect == Effect::Changes
            {
                "unseated owner; fresh state needs no prompt"
            } else {
                authority
            },
            permits: Default::default(),
        })
    })();
    match &result {
        Ok(auth) => audit(request, &caller.snapshot, true, auth.authority)?,
        Err(error) => audit(request, &caller.snapshot, false, &error.to_string())?,
    };
    result
}

/// Apply the shared policy to an explicit CLI owner operation. Metadata used
/// internally by participant verbs does not pass through this owner entry.
pub(in crate::cli) fn command(
    config: Option<PathBuf>,
    operation: Operation,
    participant: &str,
    scope: Scope,
) -> Result<Authorisation, Error> {
    command_with(config, operation, participant, scope, Value::Null)
}

/// Whether an internal participant-side publisher is this board's bound lead.
/// This inspects the same caller decision without opening a participant link
/// or treating an unseated owner as a lead.
pub(in crate::cli) fn bound_lead(config: &Path) -> Result<bool, Error> {
    let caller = capture(config, None, std::env::args().collect())?;
    let request = Request {
        effect: Effect::Changes,
        config: config.into(),
        operation: "publish lifecycle".into(),
        participant: "board".into(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    };
    Ok(decision(&caller, &request).is_ok_and(|authority| authority == "bound lead"))
}

pub(in crate::cli) fn command_with(
    config: Option<PathBuf>,
    operation: Operation,
    participant: &str,
    scope: Scope,
    parameters: Value,
) -> Result<Authorisation, Error> {
    command_inner(config, operation, participant, scope, parameters, false)
}

/// The explicit owner escape for unreadable claims is limited to recovery or
/// resuming this board, and always requires typed confirmation.
pub(in crate::cli) fn recovery_command(
    config: Option<PathBuf>,
    operation: Operation,
    parameters: Value,
    claims_unknown: bool,
) -> Result<Authorisation, Error> {
    debug_assert!(matches!(
        operation,
        Operation::BoardStart | Operation::Recover
    ));
    command_inner(
        config,
        operation,
        "board",
        Scope::OwnerOnly,
        parameters,
        claims_unknown,
    )
}

fn command_inner(
    config: Option<PathBuf>,
    operation: Operation,
    participant: &str,
    scope: Scope,
    parameters: Value,
    claims_unknown: bool,
) -> Result<Authorisation, Error> {
    let (operation, effect) = operation.policy();
    let selected = config.clone();
    let config = std::path::absolute(config.map_or_else(super::config::default_path, Ok)?)
        .map_err(io_error)?;
    let caller = capture(&config, None, std::env::args().collect())?;
    let request = Request {
        effect,
        confirmation: if operation == "release" {
            participant.into()
        } else {
            board_names::name(&super::board_group::Entry::read(config.clone()))
        },
        config: config.clone(),
        operation: operation.into(),
        participant: participant.into(),
        scope,
        prompt: (operation == "release")
            .then(|| format!("Type {participant} to release its session claim: ")),
        audit_root: if Config::read(Some(config.clone())).is_err()
            || operation == "board start" && new_board(&config)
        {
            Some(super::board_list::directory()?.join("launches"))
        } else {
            None
        },
    };
    if !matches!(operation, "board start" | "create board")
        && let Err(error) = Config::read(selected)
    {
        audit(&request, &caller.snapshot, false, &error.to_string())?;
        return Err(error);
    }
    // Reject a copied owner credential before terminal handling. Caller
    // capture has still happened, so the refused target keeps provenance.
    if operation != "recover"
        && let Ok(settings) = Config::read(Some(request.config.clone()))
        && settings
            .board
            .state
            .join(malak_core::OwnerCredential::FILE_NAME)
            .symlink_metadata()
            .is_ok()
    {
        let result = super::owner_credential(&settings.board)
            .and_then(|credential| super::board::check_owner_address(&settings.board, &credential));
        if let Err(error) = result {
            audit(&request, &caller.snapshot, false, &error.to_string())?;
            return Err(error);
        }
    }
    if claims_unknown {
        return confirm_unknown_claims(&caller, request);
    }
    if let Some(auth) = preapproved(&caller, &request, &parameters)? {
        return Ok(auth);
    }
    check(&caller, &request)
}

fn preapproved(
    caller: &Caller,
    request: &Request,
    parameters: &Value,
) -> Result<Option<Authorisation>, Error> {
    if let Some(auth) = actions::check(caller, request, parameters)? {
        return Ok(Some(auth));
    }
    if let Some(auth) = demo::start(request, parameters)? {
        return Ok(Some(auth));
    }
    if let Some(auth) = permits::child(caller, request, parameters)? {
        return Ok(Some(auth));
    }
    permits::retire_reader(caller, request)
}

fn confirm_unknown_claims(caller: &Caller, mut request: Request) -> Result<Authorisation, Error> {
    if !matches!(&caller.actor, Actor::UnknownBinding(board) if board == &request.config) {
        let error = Error::refused(
            "--claims-unknown requires unknown claims on the selected board and is refused for a selected or bound seat",
        );
        audit(&request, &caller.snapshot, false, &error.to_string())?;
        return Err(error);
    }
    let action = if request.operation == "recover" {
        "recovery"
    } else {
        "resume"
    };
    request.operation = format!("claims-unknown {action}");
    request.prompt = Some(format!(
        "Session claims could not be proven; this override relies on same-user trust. Type {} to allow claims-unknown {action}: ",
        request.confirmation
    ));
    let owner = Caller {
        snapshot: caller.snapshot.clone(),
        session: caller.session,
        actor: Actor::Owner,
    };
    check_confirmation(&owner, &request, true)
}

/// Delegate the already-checked start to the short-lived native child used by
/// --detach. The capability cannot name another operation or another board.
pub(in crate::cli) fn start_child(
    config: &Path,
    caller: &Value,
    parameters: Value,
) -> Result<std::collections::BTreeMap<String, PathBuf>, Error> {
    let native = capture(config, None, std::env::args().collect())?;
    if !same(&caller["session"], native.session) {
        return Err(Error::refused(
            "start continuation belongs to another native session",
        ));
    }
    let caller = Caller {
        snapshot: caller.clone(),
        session: native.session,
        actor: Actor::Owner,
    };
    let request = Request {
        effect: Effect::Changes,
        config: config.into(),
        operation: "board start".into(),
        participant: "board".into(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    };
    actions::issue(
        &caller,
        &request,
        &[actions::Action {
            config: config.into(),
            operation: "board start".into(),
            participant: "board".into(),
            parameters,
        }],
    )
}

fn grant_rules(grant: &malak::Grant) -> std::collections::BTreeMap<&str, u8> {
    let mut rules = std::collections::BTreeMap::<&str, u8>::new();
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
        *rules.entry(rule.pattern().as_str()).or_default() |= flags;
    }
    rules
}

pub(in crate::cli) fn grant_parameters(grant: &malak::Grant) -> Value {
    json!({"grant":grant_rules(grant)})
}

/// Private recipe bridge. It delegates every decision to the shared native
/// policy and mints only the finite plan displayed before owner confirmation.
pub(in crate::cli) fn recipe(config: Option<PathBuf>, input: &str) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Input {
        operation: String,
        name: String,
        #[serde(default)]
        owner: bool,
        #[serde(default)]
        top: bool,
        #[serde(default)]
        reader: bool,
        confirmation: String,
        prompt: Option<String>,
        #[serde(default)]
        plan: Plan,
        #[serde(default)]
        command: Vec<String>,
        #[serde(default)]
        planned_root: Option<PathBuf>,
        #[serde(default)]
        actions: Vec<actions::Action>,
        #[serde(default)]
        create_board: Option<String>,
    }
    let mut input: Input = serde_json::from_str(input)
        .map_err(|error| Error::refused(format!("invalid caller request: {error}")))?;
    let config = std::path::absolute(config.map_or_else(super::config::default_path, Ok)?)
        .map_err(io_error)?;
    if let Some(root) = input.planned_root {
        return demo::authorise(
            config,
            root,
            input.operation,
            input.name,
            input.confirmation,
            input.prompt,
            input.command,
            input.plan,
        );
    }
    let caller = if input.reader {
        capture_enrol(&config, input.command)?
    } else {
        capture(&config, None, input.command)?
    };
    let creating = if let Some(name) = &input.create_board {
        if matches!(name.as_str(), "" | "." | "..") || name.contains('/') {
            return Err(Error::refused("use one board name without a slash"));
        }
        let folder = super::board_list::directory()?.join(name);
        if config != folder.join("board.toml") {
            return Err(Error::refused(
                "planned board config does not match the selected private board root",
            ));
        }
        if config.exists() { None } else { Some(folder) }
    } else {
        None
    };
    if input.operation == "lead-up"
        && creating.is_none()
        && let Some(roster) = super::org::seats::load(&config)?
    {
        input.top = super::board_id::read(&config).is_ok_and(|id| roster.is_top(&id));
    }
    if input.operation == "lead-up" {
        let state = if let Some(folder) = &creating {
            folder.join("state")
        } else {
            Config::read(Some(config.clone()))?.board.state
        };
        if matches!(caller.actor, Actor::Owner) {
            input.actions.push(actions::Action {
                config: config.clone(),
                operation: "board start".into(),
                participant: "board".into(),
                parameters: json!({"lead_seat":null,"lead_account":null}),
            });
        }
        input.actions.push(actions::Action {
            config: config.clone(),
            operation: "channel create".into(),
            participant: "selftest/lead".into(),
            parameters: Value::Null,
        });
        if matches!(caller.actor, Actor::Owner) {
            input.actions.push(actions::Action {config:config.clone(),operation:"rekey".into(),participant:"lead".into(),parameters:json!({"fingerprint":"@current-lead-fingerprint","out":state.join("lead.seat"),"session":caller.session.pid})});
        }
    }
    let request = Request {
        effect: Effect::Changes,
        config,
        operation: input.operation,
        participant: input.name,
        scope: if creating.is_some() {
            Scope::OwnerOnly
        } else if input.top {
            Scope::ExistingTopLead
        } else if input.owner {
            Scope::OwnerOnly
        } else {
            Scope::OwnBoardAndSubs
        },
        confirmation: input.confirmation,
        prompt: input.prompt,
        audit_root: creating
            .as_ref()
            .map(|_| super::board_list::directory().map(|root| root.join("launches")))
            .transpose()?,
    };
    if input.reader {
        check_enrol(&caller, &request, true, &malak::Grant::default(), false)?;
        return Ok(
            json!({"config":request.config,"name":request.participant,"recipe":request.operation,"caller":caller.snapshot,"authority":"reader recipe permit","permits":{}}),
        );
    }
    for role in &input.plan {
        if !role.reader {
            eprintln!(
                "Worker role {}: {:?}, name {:?}; complete only its issued ID with the stock worker grant, relay/name and selftest/ID channels, cleanup revoke and its launcher's exact exit report",
                role.role, role.boards, role.name
            );
            if !role.additional_grants.is_empty() {
                eprintln!(
                    "Additional grants for {}: {:?}",
                    role.role, role.additional_grants
                );
            }
        }
        if role.reader {
            eprintln!(
                "Reader role {}: {}",
                role.role,
                role.boards
                    .iter()
                    .map(|board| board.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            eprintln!(
                "Reader completion: only the exact T3/T4/candidate grant for the ID issued to this role, and cleanup revoke of that ID"
            );
        }
    }
    if let Some(folder) = &creating {
        eprintln!(
            "Create board config {}; state {}; sockets {}",
            request.config.display(),
            folder.join("state").display(),
            folder.join("sockets").display()
        );
    }
    for action in &input.actions {
        eprintln!(
            "Owner child action: {}",
            serde_json::to_string(action).map_err(|error| io_error(error.into()))?
        );
    }
    let mut auth = check(&caller, &request)?;
    if let Some(folder) = &creating {
        let result = (|| {
            super::config::create_named_board(folder)?;
            let actual = Config::read(Some(request.config.clone()))?.board;
            if actual.state != folder.join("state")
                || actual.socket_folder != folder.join("sockets")
            {
                return Err(Error::refused("new board paths changed after confirmation"));
            }
            if request.operation == "lead-up"
                && let Some(roster) = super::org::seats::load(&request.config)?
                && super::board_id::read(&request.config).is_ok_and(|id| roster.is_top(&id))
            {
                return Err(Error::refused(
                    "lead-up cannot activate the organisation top board; use top add and top switch",
                ));
            }
            Ok(())
        })();
        if let Err(error) = result {
            audit(&request, &caller.snapshot, false, &error.to_string())?;
            return Err(error);
        }
    }
    let issuing = Request {
        audit_root: None,
        ..request
    };
    let result = (|| {
        auth.permits = permits::issue(&caller, &issuing, &input.plan)?;
        auth.permits
            .extend(actions::issue(&caller, &issuing, &input.actions)?);
        serde_json::to_value(auth).map_err(|error| io_error(error.into()))
    })();
    if let Err(error) = &result {
        audit(&issuing, &caller.snapshot, false, &error.to_string())?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_testkit::unix_socket::SocketDir;
    fn actor(home: &Path, lead: bool) -> Caller {
        Caller {
            snapshot: json!({"home_board":"home","participant":if lead {"lead"}else{"sub"}}),
            session: SessionIdentity {
                pid: 1,
                start_time: 1,
            },
            actor: if lead {
                Actor::Lead {
                    home: super::super::board_id::test_config(home),
                    bound: true,
                }
            } else {
                Actor::Sub
            },
        }
    }
    fn request(path: &Path) -> Request {
        Request {
            effect: Effect::Changes,
            config: super::super::board_id::test_config(path),
            operation: "enrol".into(),
            participant: "child".into(),
            scope: Scope::OwnBoardAndSubs,
            confirmation: "home".into(),
            prompt: None,
            audit_root: None,
        }
    }
    #[test]
    fn a_lead_is_allowed_only_on_its_own_board() {
        let home = SocketDir::new().unwrap();
        let other = SocketDir::new().unwrap();
        let caller = actor(home.path(), true);
        assert_eq!(
            decision(&caller, &request(home.path())).unwrap(),
            "bound lead"
        );
        assert!(decision(&caller, &request(other.path())).is_err());
    }
    #[test]
    fn a_sub_has_no_owner_operation_scope() {
        let home = SocketDir::new().unwrap();
        assert!(decision(&actor(home.path(), false), &request(home.path())).is_err());
    }
    #[test]
    fn a_lead_cannot_promote_itself_to_owner_power() {
        let home = SocketDir::new().unwrap();
        let mut request = request(home.path());
        request.scope = Scope::OwnerOnly;
        assert!(decision(&actor(home.path(), true), &request).is_err());
    }
}
