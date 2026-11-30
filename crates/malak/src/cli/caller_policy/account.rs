//! Account-wide operations are owner-only, including their private continuations.
use super::*;
use std::io::IsTerminal;

pub(in crate::cli) struct Account {
    caller: Caller,
    request: Request,
    selected: Option<PathBuf>,
    planning: std::cell::Cell<bool>,
    preapproved: Option<Authorisation>,
}

impl Drop for Account {
    fn drop(&mut self) {
        if !self.planning.get() {
            permits::cleanup_run(Some(&self.request.config));
        }
    }
}

pub(in crate::cli) struct Cleanup(pub Option<PathBuf>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        permits::cleanup_run(self.0.as_deref());
    }
}

impl Account {
    /// Refuse a seated caller before inventory, downloads or changes. Decision
    /// 164 needs a terminal except for upgrade with no running boards.
    pub fn prepare(config: Option<PathBuf>, operation: &str) -> Result<Self, Error> {
        Self::preflight(config, operation, false, Scope::OwnerOnly, None, false)
    }

    /// A successful reach-only inspection writes no audit or cleanup state.
    /// Refusals still retain the caller evidence required by owner policy.
    pub fn inspect(config: Option<PathBuf>, operation: &str) -> Result<Self, Error> {
        Self::preflight(config, operation, true, Scope::OwnerOnly, None, false)
    }

    pub fn inspect_local(
        config: Option<PathBuf>,
        operation: &str,
        participant: &str,
        consume_preapproved: bool,
    ) -> Result<Self, Error> {
        Self::preflight(
            config,
            operation,
            true,
            if participant == "lead" {
                Scope::OwnerOnly
            } else {
                Scope::OwnBoardAndSubs
            },
            Some(participant),
            consume_preapproved,
        )
    }

    fn preflight(
        config: Option<PathBuf>,
        operation: &str,
        planning: bool,
        scope: Scope,
        participant: Option<&str>,
        consume_preapproved: bool,
    ) -> Result<Self, Error> {
        let selected = config.clone();
        let config =
            std::path::absolute(config.map_or_else(super::super::config::default_path, Ok)?)
                .map_err(io_error)?;
        let caller = capture(&config, None, std::env::args().collect())?;
        let confirmation = if participant.is_some() {
            board_names::name(&super::super::board_group::Entry::read(config.clone()))
        } else {
            operation.into()
        };
        let request = Request {
            effect: if planning {
                Effect::ReadOnly
            } else {
                Effect::Changes
            },
            config,
            operation: operation.into(),
            participant: participant.unwrap_or("this account").into(),
            scope,
            confirmation,
            prompt: None,
            audit_root: if participant.is_none() {
                Some(super::super::board_list::directory()?.join("launches"))
            } else {
                None
            },
        };
        let preapproved = if consume_preapproved && matches!(scope, Scope::OwnBoardAndSubs) {
            super::preapproved(&caller, &request, &Value::Null)?
        } else {
            None
        };
        let result = preapproved
            .as_ref()
            .map_or_else(|| decision(&caller, &request).map(drop), |_| Ok(()))
            .and_then(|_| {
                if planning
                    || !needs_confirmation(operation, selected.clone())?
                    || std::io::stdin().is_terminal()
                {
                    Ok(())
                } else {
                    Err(Error::refused(
                        "owner operations require typed confirmation at an interactive terminal",
                    ))
                }
            });
        if let Err(error) = result {
            audit(&request, &caller.snapshot, false, &error.to_string())?;
            return Err(error);
        }
        if !planning {
            audit(
                &request,
                &caller.snapshot,
                true,
                "unseated owner account preflight",
            )?;
        }
        Ok(Self {
            caller,
            request,
            selected,
            planning: std::cell::Cell::new(planning),
            preapproved,
        })
    }

    pub fn confirm(&self) -> Result<Authorisation, Error> {
        self.confirm_with(needs_confirmation(
            &self.request.operation,
            self.selected.clone(),
        )?)
    }

    pub fn confirm_rotation(&self) -> Result<Authorisation, Error> {
        self.confirm_with(true)
    }

    fn confirm_with(&self, confirmation: bool) -> Result<Authorisation, Error> {
        let mut request = self.request.clone();
        request.effect = Effect::Changes;
        self.planning.set(false);
        if let Some(proof) = &self.preapproved {
            return Ok(proof.clone());
        }
        check_confirmation(&self.caller, &request, confirmation)
    }

    pub fn continuation(
        &self,
        actions: &[actions::Action],
    ) -> Result<std::collections::BTreeMap<String, PathBuf>, Error> {
        actions::issue(&self.caller, &self.request, actions)
    }
}

fn needs_confirmation(operation: &str, selected: Option<PathBuf>) -> Result<bool, Error> {
    if operation != "upgrade" {
        return Ok(true);
    }
    let boards = board_names::discover(&super::super::board_list::directory()?, selected);
    for board in boards {
        let settings = board.primary().board.as_ref().map_err(Clone::clone)?;
        if super::super::board_group::is_running(settings)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in crate::cli) fn record(
    config: &Path,
    operation: &str,
    participant: &str,
    caller: &Value,
    result: Result<(), &Error>,
) -> Result<(), Error> {
    let request = Request {
        effect: Effect::Changes,
        config: config.into(),
        operation: operation.into(),
        participant: participant.into(),
        scope: Scope::OwnerOnly,
        confirmation: String::new(),
        prompt: None,
        audit_root: if Config::read(Some(config.into())).is_err() {
            Some(super::super::board_list::directory()?.join("launches"))
        } else {
            None
        },
    };
    match result {
        Ok(()) => audit(&request, caller, true, "confirmed account plan"),
        Err(error) => audit(&request, caller, false, &error.to_string()),
    }
}

pub(in crate::cli) fn continuation(
    config: PathBuf,
    build: &str,
    arguments: Value,
) -> Result<Authorisation, Error> {
    let caller = capture(&config, None, std::env::args().collect())?;
    let request = Request {
        effect: Effect::Changes,
        config,
        operation: "upgrade finish".into(),
        participant: build.into(),
        scope: Scope::OwnerOnly,
        confirmation: "upgrade".into(),
        prompt: None,
        audit_root: Some(super::super::board_list::directory()?.join("launches")),
    };
    if let Some(proof) = actions::check(&caller, &request, &arguments)? {
        return Ok(proof);
    }
    check(&caller, &request)
}
