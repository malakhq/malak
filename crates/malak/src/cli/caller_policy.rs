//! Shared CLI caller policy for participant and owner operations.
//!
//! Owner handlers capture the real local caller, then call `check` with their
//! operation, board, participant and required scope before issuing an owner
//! request. A held Seat never becomes the owner by opening a terminal. Leads
//! act only on their own board/subs; subs and foreign Seats are refused. An
//! unseated owner needs typed confirmation at a terminal. Every outcome is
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

mod demo;
pub(in crate::cli) mod owner_reader;
mod permits;
pub(in crate::cli) use demo::{
    authorise_launch, bind_created, cleanup as cleanup_demo, close as close_demo, consume_launch,
    finish_enrol,
};
pub(in crate::cli) use permits::{
    Plan, capture_enrol, cleanup_run, enrol as check_enrol, reader_grant, reader_replacement,
    record_reader,
};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::cli) struct Options {
    pub reader_permit_minutes: u64,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            reader_permit_minutes: 10,
        }
    }
}
impl Options {
    pub fn validate(&self) -> Result<(), Error> {
        if !(1..=60).contains(&self.reader_permit_minutes) {
            Err(Error::refused(
                "caller_policy.reader_permit_minutes must be between 1 and 60 (default 10)",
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

pub(in crate::cli) struct Request {
    pub config: PathBuf,
    pub operation: String,
    pub participant: String,
    pub scope: Scope,
    /// The exact single line the owner must type. The handler may name the
    /// participant (top switch) or the board (ordinary owner enrolment).
    pub confirmation: String,
    pub prompt: Option<String>,
    pub audit_root: Option<PathBuf>,
}

#[derive(Serialize)]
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
    let selected = seat_file.or_else(|| std::env::var_os("MALAK_HANDOVER").map(PathBuf::from));
    let mut paths = vec![target.to_owned()];
    paths.extend(
        board_names::list_quiet()?
            .into_iter()
            .map(|entry| entry.path),
    );
    paths.sort();
    paths.dedup();
    if let Some(file) = selected {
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
            if config.board.check_handover(&file, &key).is_err() {
                continue;
            }
            let (home, registered) = home_label(&path)?;
            snapshot["participant"] = json!(key.id().as_str());
            snapshot["home_board"] = json!(home);
            snapshot["home_board_id"] = json!(super::board_id::read(&path)?);
            snapshot["home_config"] = json!(registered);
            let status = owner_commands::status(&mut owner(Some(path.clone()))?, &[])?;
            let person = status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|person| person["id"] == snapshot["participant"]);
            use sha2::{Digest, Sha256};
            let public = malak_proto::KeyPair::public_for(key.private_key())
                .map_err(|_| Error::refused("invalid caller Seat key"))?;
            let fingerprint = Sha256::digest(public)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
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
    for path in paths {
        let status =
            owner(Some(path.clone())).and_then(|mut owner| owner_commands::status(&mut owner, &[]));
        let Ok(status) = status else { continue };
        for person in status["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|person| bound(person, session))
        {
            let lead = person["id"] == "lead";
            if found
                .as_ref()
                .is_none_or(|(_, _, prior_lead)| lead && (!prior_lead || path == target))
            {
                found = Some((
                    path.clone(),
                    person["id"].as_str().unwrap_or("").to_owned(),
                    lead,
                ));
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
                "{} is owner-only; a lead Seat cannot become the owner at a terminal",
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
            "no handover file at {}; refusing owner fallback",
            path.display()
        ))),
        Actor::Owner if matches!(request.scope, Scope::ExistingTopLead) => Err(Error::refused(
            "lead-up cannot activate or take over the organisation top board; the owner must use top add and top switch with typed confirmation",
        )),
        Actor::Owner => Ok("owner terminal"),
    }
}

pub(in crate::cli) fn audit(
    request: &Request,
    caller: &Value,
    allowed: bool,
    reason: &str,
) -> Result<(), Error> {
    let folder = if let Some(root) = &request.audit_root {
        super::config::private_directory(root)?
    } else {
        let settings = Config::read(Some(request.config.clone()))?.board;
        let root = super::config::private_directory(&settings.state)?;
        root.child_or_create("launches".as_ref())
            .map_err(io_error)?
            .0
    };
    check_user_permissions(folder.file(), geteuid().as_raw(), true).map_err(io_error)?;
    let mut file = folder
        .open_file(
            "attempts.jsonl",
            OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_APPEND,
        )
        .map_err(io_error)?;
    check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
    file.lock().map_err(io_error)?;
    let entry = json!({"name":request.participant,"recipe":request.operation,"caller":caller,"allowed":allowed,"reason":reason,"at_ms":super::output::now_ms()});
    writeln!(file, "{entry}").map_err(io_error)?;
    file.sync_all().map_err(io_error)
}

/// The sole policy decision for owner-facing CLI handlers. A caller holding a
/// Seat is evaluated before terminal handling, so a sub/foreign lead cannot
/// promote itself by supplying a TTY. Failed confirmation is audited too.
pub(in crate::cli) fn check(caller: &Caller, request: &Request) -> Result<Authorisation, Error> {
    let result = (|| {
        let authority = decision(caller, request)?;
        if authority == "owner terminal" {
            if !std::io::stdin().is_terminal() {
                return Err(Error::refused(
                    "owner operations require typed confirmation at an interactive terminal",
                ));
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
            authority,
            permits: Default::default(),
        })
    })();
    match &result {
        Ok(auth) => audit(request, &caller.snapshot, true, auth.authority)?,
        Err(error) => audit(request, &caller.snapshot, false, &error.to_string())?,
    };
    result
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
    }
    let input: Input = serde_json::from_str(input)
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
    let request = Request {
        config,
        operation: input.operation,
        participant: input.name,
        scope: if input.top {
            Scope::ExistingTopLead
        } else if input.owner {
            Scope::OwnerOnly
        } else {
            Scope::OwnBoardAndSubs
        },
        confirmation: input.confirmation,
        prompt: input.prompt,
        audit_root: None,
    };
    if input.reader {
        check_enrol(&caller, &request, true, &malak::Grant::default(), false)?;
        return Ok(
            json!({"config":request.config,"name":request.participant,"recipe":request.operation,"caller":caller.snapshot,"authority":"reader recipe permit","permits":{}}),
        );
    }
    for role in &input.plan {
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
        }
    }
    let mut auth = check(&caller, &request)?;
    auth.permits = permits::issue(&caller, &request, &input.plan)?;
    serde_json::to_value(auth).map_err(|error| io_error(error.into()))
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
