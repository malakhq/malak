//! Account-wide operations are owner-only, including their private continuations.
use super::*;
use std::io::IsTerminal;

pub(in crate::cli) struct Account {
    caller: Caller,
    request: Request,
    selected: Option<PathBuf>,
}

impl Drop for Account {
    fn drop(&mut self) {
        permits::cleanup_run(Some(&self.request.config));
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
        let selected = config.clone();
        let config =
            std::path::absolute(config.map_or_else(super::super::config::default_path, Ok)?)
                .map_err(io_error)?;
        let caller = capture(&config, None, std::env::args().collect())?;
        let request = Request {
            effect: Effect::Changes,
            config,
            operation: operation.into(),
            participant: "this account".into(),
            scope: Scope::OwnerOnly,
            confirmation: operation.into(),
            prompt: None,
            audit_root: Some(super::super::board_list::directory()?.join("launches")),
        };
        let result = decision(&caller, &request).and_then(|_| {
            if !needs_confirmation(operation, selected.clone())? || std::io::stdin().is_terminal() {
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
        audit(
            &request,
            &caller.snapshot,
            true,
            "unseated owner account preflight",
        )?;
        Ok(Self {
            caller,
            request,
            selected,
        })
    }

    pub fn confirm(&self) -> Result<Authorisation, Error> {
        check_confirmation(
            &self.caller,
            &self.request,
            needs_confirmation(&self.request.operation, self.selected.clone())?,
        )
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
