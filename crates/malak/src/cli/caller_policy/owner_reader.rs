//! The automatic mailbox reader is an audited read-only owner scope.

use super::*;
use malak::{Action, Grant, ParticipantId};
use malak_fs::Directory;
use std::sync::Arc;

pub(in crate::cli) const CHANNELS: [&str; 5] = ["calls", "questions", "briefs", "rail", "orders"];

pub(in crate::cli) fn grant() -> Grant {
    let mut grant = Grant::default();
    grant.allow("**".parse().unwrap(), [Action::Get]);
    for name in CHANNELS {
        grant.allow(name.parse().unwrap(), [Action::Read]);
    }
    grant
}

/// Captured once before this mailbox creates any of its own reader seats.
/// This in-memory capability never authorises an ordinary owner command.
pub(in crate::cli) struct Authority {
    caller: Caller,
    process: SessionIdentity,
}

fn owner(caller: &Caller) -> Result<(), Error> {
    match &caller.actor {
        Actor::Owner => Ok(()),
        Actor::Lead { .. } => Err(Error::refused(format!(
            "owner mailbox readers require an unseated owner; you lead board {:?}",
            caller.snapshot["home_board"].as_str().unwrap_or("unknown")
        ))),
        Actor::Sub => Err(Error::refused(
            "owner mailbox readers require an unseated owner; a sub Seat cannot open the owner view",
        )),
        _ => Err(Error::refused(
            "owner mailbox readers require an unseated owner; a held Seat cannot become the owner",
        )),
    }
}

fn request(config: &Path, name: &str, operation: &str) -> Request {
    Request {
        effect: Effect::Changes,
        config: config.to_owned(),
        participant: name.into(),
        operation: format!("owner mailbox reader {operation}"),
        scope: Scope::OwnerOnly,
        confirmation: String::new(),
        prompt: None,
        audit_root: None,
    }
}

impl Authority {
    pub fn capture(config: Option<PathBuf>) -> Result<Arc<Self>, Error> {
        let target = config
            .or_else(|| {
                board_names::list_quiet()
                    .ok()?
                    .into_iter()
                    .find(|entry| entry.board.is_ok())
                    .map(|entry| entry.path)
            })
            .map_or_else(super::super::config::default_path, Ok)?;
        let caller = capture(&target, None, std::env::args().collect())?;
        if let Err(error) = owner(&caller) {
            let audit_config = match &caller.actor {
                Actor::Lead { home, .. } if Config::read(Some(target.clone())).is_err() => home,
                _ => &target,
            };
            if Config::read(Some(audit_config.clone())).is_ok() {
                audit(
                    &request(audit_config, "owner-reader", "open"),
                    &caller.snapshot,
                    false,
                    &error.to_string(),
                )?;
            }
            return Err(error);
        }
        let process = malak_transport_unix::process_identity(std::process::id())
            .ok_or_else(|| Error::refused("cannot identify the mailbox process"))?;
        Ok(Arc::new(Self {
            caller,
            process: SessionIdentity {
                pid: process.pid,
                start_time: process.start_time,
            },
        }))
    }

    pub fn scope(
        self: &Arc<Self>,
        config: &Path,
        registry: &Path,
        stem: &str,
        name: &str,
    ) -> Result<ReaderScope, Error> {
        Ok(ReaderScope {
            authority: self.clone(),
            config: config.to_owned(),
            registry: registry.canonicalize().map_err(io_error)?,
            stem: stem.into(),
            name: name.into(),
            board_id: super::super::board_id::read(config)?,
        })
    }

    pub fn audit_open(&self, config: &Path, result: Result<(), &Error>) -> Result<(), Error> {
        let mut caller = self.caller.snapshot.clone();
        caller["owner_reader"] = json!({
            "board_id":super::super::board_id::read(config).ok(),
            "mailbox":self.process,
        });
        audit(
            &request(config, "owner-reader", "open"),
            &caller,
            result.is_ok(),
            result
                .err()
                .map(ToString::to_string)
                .as_deref()
                .unwrap_or("owner mailbox reader"),
        )
    }

    #[cfg(test)]
    pub fn test_owner() -> Arc<Self> {
        // Wire-level reader tests supply their actor explicitly. CLI integration
        // tests exercise the real held-seat and native-session capture boundary.
        let process = malak_transport_unix::process_identity(std::process::id()).unwrap();
        let session = SessionIdentity {
            pid: process.pid,
            start_time: process.start_time,
        };
        Arc::new(Self {
            caller: Caller {
                snapshot: json!({"session":session,"participant":null,"command":["reader fixture"]}),
                session,
                actor: Actor::Owner,
            },
            process: session,
        })
    }
}

pub(in crate::cli) struct ReaderScope {
    authority: Arc<Authority>,
    config: PathBuf,
    registry: PathBuf,
    stem: String,
    name: String,
    board_id: String,
}

impl ReaderScope {
    pub fn check(
        &self,
        operation: &str,
        id: Option<&ParticipantId>,
        actual_grant: &Grant,
    ) -> Result<(), Error> {
        let result = (|| {
            let process = self.authority.process;
            if malak_transport_unix::process_identity(std::process::id()).is_none_or(|actual| {
                actual.pid != process.pid || actual.start_time != process.start_time
            }) {
                return Err(Error::refused(
                    "owner reader authorisation belongs to another mailbox",
                ));
            }
            if !["enrol", "grant", "rekey", "release"].contains(&operation)
                || *actual_grant != grant()
            {
                return Err(Error::refused(
                    "owner reader action exceeds its exact read template",
                ));
            }
            let settings = Config::read(Some(self.config.clone()))?.board;
            if super::super::board_id::from_board(&settings)? != self.board_id
                || settings
                    .state
                    .join("mailbox/readers")
                    .canonicalize()
                    .map_err(io_error)?
                    != self.registry
            {
                return Err(Error::refused(
                    "owner reader board or private registry changed",
                ));
            }
            let slot = self
                .stem
                .strip_prefix("reader-")
                .and_then(|slot| slot.parse::<usize>().ok());
            if !slot.is_some_and(|slot| slot > 0 && self.stem == format!("reader-{slot}")) {
                return Err(Error::refused("invalid owner reader registry slot"));
            }
            let directory = Directory::open(&self.registry).map_err(io_error)?;
            check_user_permissions(directory.file(), geteuid().as_raw(), true).map_err(io_error)?;
            let file = directory
                .open_file(&format!("{}.json", self.stem), OFlag::O_RDONLY)
                .map_err(io_error)?;
            check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
            let record: Value =
                serde_json::from_reader(file).map_err(|error| io_error(error.into()))?;
            let pin = super::super::owner_credential(&settings)?
                .board_key()
                .to_vec();
            if record["name"] != self.name
                || record["board_key"] != json!(pin)
                || record["pid"] != process.pid
                || record["start_time"] != process.start_time
                || record["id"] != json!(id.map(ParticipantId::as_str))
                || id.is_some_and(ParticipantId::is_lead)
            {
                return Err(Error::refused(
                    "owner reader action does not match its private registry",
                ));
            }
            if let Some(id) = id
                && !super::super::reader_seats::Registry::at(&settings.state)?.contains(id.as_str())
            {
                return Err(Error::refused(
                    "recorded owner reader is not a classified reader",
                ));
            }
            Ok(())
        })();
        let mut caller = self.authority.caller.snapshot.clone();
        caller["owner_reader"] = json!({"board_id":self.board_id,"registry":self.registry,"slot":self.stem,"mailbox":self.authority.process,"id":id.map(ParticipantId::as_str)});
        audit(
            &request(&self.config, &self.name, operation),
            &caller,
            result.is_ok(),
            result
                .as_ref()
                .err()
                .map(ToString::to_string)
                .as_deref()
                .unwrap_or("owner mailbox reader"),
        )?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_testkit::unix_socket::SocketDir;

    struct Fixture {
        _root: SocketDir,
        config: PathBuf,
        registry: PathBuf,
        authority: Arc<Authority>,
    }

    impl Fixture {
        fn new() -> Self {
            let root = SocketDir::new().unwrap();
            let config = super::super::super::board_id::test_config(root.path());
            let settings = Config::read(Some(config.clone())).unwrap().board;
            super::super::super::config::private_directory(&settings.state.join("mailbox"))
                .unwrap();
            let registry = settings.state.join("mailbox/readers");
            let folder = super::super::super::config::private_directory(&registry).unwrap();
            let authority = Authority::test_owner();
            let record = json!({
                "id":null,"name":"owner-reader-1",
                "board_key":super::super::super::owner_credential(&settings).unwrap().board_key(),
                "pid":authority.process.pid,"start_time":authority.process.start_time,
            });
            let file = folder
                .open_file("reader-1.json", OFlag::O_WRONLY | OFlag::O_CREAT)
                .unwrap();
            serde_json::to_writer(file, &record).unwrap();
            Self {
                _root: root,
                config,
                registry,
                authority,
            }
        }

        fn scope(&self) -> ReaderScope {
            self.authority
                .scope(&self.config, &self.registry, "reader-1", "owner-reader-1")
                .unwrap()
        }
    }

    #[test]
    fn the_owner_reader_scope_cannot_grant_send_or_an_ordinary_owner_action() {
        let fixture = Fixture::new();
        let scope = fixture.scope();
        assert!(scope.check("enrol", None, &grant()).is_ok());
        let mut broadened = grant();
        broadened.allow("lead".parse().unwrap(), [Action::Send]);
        assert!(scope.check("enrol", None, &broadened).is_err());
        assert!(scope.check("revoke", None, &grant()).is_err());
    }

    #[test]
    fn the_owner_reader_scope_refuses_another_registry_or_mailbox_identity() {
        let mut fixture = Fixture::new();
        let other = fixture.registry.join("other");
        super::super::super::config::private_directory(&other).unwrap();
        let scope = fixture
            .authority
            .scope(&fixture.config, &other, "reader-1", "owner-reader-1")
            .unwrap();
        assert!(scope.check("enrol", None, &grant()).is_err());
        drop(scope);
        Arc::get_mut(&mut fixture.authority)
            .unwrap()
            .process
            .start_time += 1;
        assert!(fixture.scope().check("enrol", None, &grant()).is_err());
    }

    #[test]
    fn a_scope_cannot_follow_a_config_to_a_different_board_pin() {
        let fixture = Fixture::new();
        let scope = fixture.scope();
        let other = fixture.registry.join("another-board");
        super::super::super::config::private_directory(&other).unwrap();
        let config = super::super::super::board_id::test_config(&other);
        std::fs::copy(config, &fixture.config).unwrap();
        assert!(scope.check("enrol", None, &grant()).is_err());
    }

    #[test]
    fn a_held_lead_or_sub_never_receives_owner_reader_authority() {
        let mut caller = Caller {
            snapshot: json!({"home_board":"member"}),
            session: SessionIdentity {
                pid: 1,
                start_time: 1,
            },
            actor: Actor::Lead {
                home: "member.toml".into(),
                bound: true,
            },
        };
        assert!(owner(&caller).is_err());
        caller.actor = Actor::Sub;
        assert!(owner(&caller).is_err());
        caller.actor = Actor::InvalidSeat;
        assert!(owner(&caller).is_err());
    }
}
