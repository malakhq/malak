//! Local CLI classification for reader registrations, never board authority.

use super::{
    config::{Config, io_error},
    owner_commands,
};
use malak::{Action, Error, Grant, ParticipantId};
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};
use std::{
    collections::BTreeSet,
    fs::File,
    path::{Path, PathBuf},
};

/// Classification follows the participant ID, including when REKEY changes its
/// key/session. Raw owner-wire clients remain outside this local CLI policy.
pub(super) struct Registry {
    folder: Directory,
    _lock: File,
    ids: BTreeSet<String>,
}

impl Registry {
    pub fn open(config: Option<PathBuf>) -> Result<Self, Error> {
        Self::at(&Config::read(config)?.board.state)
    }

    pub fn at(state: &Path) -> Result<Self, Error> {
        let folder = super::config::private_directory(state)?;
        let lock = folder
            .open_file("reader-seats.lock", OFlag::O_RDWR | OFlag::O_CREAT)
            .map_err(io_error)?;
        check_user_permissions(&lock, geteuid().as_raw(), true).map_err(io_error)?;
        lock.lock().map_err(io_error)?;
        let ids = read_ids(&folder)?;
        Ok(Self {
            folder,
            _lock: lock,
            ids,
        })
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    pub fn register(&mut self, id: &ParticipantId) -> Result<(), Error> {
        self.ids.insert(id.to_string());
        let file = self
            .folder
            .open_file("reader-seats.tmp", OFlag::O_WRONLY | OFlag::O_CREAT)
            .map_err(io_error)?;
        file.set_len(0).map_err(io_error)?;
        serde_json::to_writer(&file, &self.ids).map_err(|error| io_error(error.into()))?;
        file.sync_all().map_err(io_error)?;
        self.folder
            .rename("reader-seats.tmp", "reader-seats.json")
            .map_err(io_error)?;
        self.folder.sync().map_err(io_error)
    }
}

fn read_ids(folder: &Directory) -> Result<BTreeSet<String>, Error> {
    match folder.open_file("reader-seats.json", OFlag::O_RDONLY) {
        Ok(file) => {
            check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
            serde_json::from_reader(file).map_err(|error| io_error(error.into()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(error) => Err(io_error(error)),
    }
}

/// Read an atomic registry snapshot without creating files before authorisation.
pub(super) fn registered(config: Option<PathBuf>, id: &ParticipantId) -> Result<bool, Error> {
    let folder = Directory::open(&Config::read(config)?.board.state).map_err(io_error)?;
    Ok(read_ids(&folder)?.contains(id.as_str()))
}

/// Each complete grant must fit one reader template, rather than combining
/// candidate sends with a T4 lead's sends. A reader can never send tasks to subs.
pub(super) fn valid(grant: &Grant, id: Option<&ParticipantId>) -> bool {
    let inbox = id.map(|id| id.inbox().to_string());
    (0..4).any(|mode| {
        grant.rules().iter().all(|rule| {
            let pattern = rule.pattern().as_str();
            rule.actions().all(|action| {
                let own = inbox.as_deref() == Some(pattern);
                match mode {
                    // Owner row: linked raw facts are get-only.
                    0 => {
                        action == Action::Get
                            || action == Action::Read
                                && ["rail", "briefs", "calls", "questions", "orders"]
                                    .contains(&pattern)
                    }
                    // T3: the other lead boards.
                    1 => {
                        matches!(action, Action::Read | Action::Get)
                            && [
                                "rail",
                                "briefs",
                                "calls",
                                "questions",
                                "lead",
                                "relay/*",
                                "to/*",
                                "orders",
                            ]
                            .contains(&pattern)
                    }
                    // T4: a lead's registered top-board seat.
                    2 => match pattern {
                        "lead" | "questions" => action == Action::Send,
                        "peers" => matches!(action, Action::Send | Action::Read | Action::Get),
                        "top/leads" => matches!(
                            action,
                            Action::Send | Action::Read | Action::Get | Action::Ack
                        ),
                        "top/ramp" | "cos/ramp" => {
                            matches!(action, Action::Read | Action::Get | Action::Ack)
                        }
                        "rail" | "briefs" | "calls" | "orders" => {
                            matches!(action, Action::Read | Action::Get)
                        }
                        _ => own && matches!(action, Action::Read | Action::Get | Action::Ack),
                    },
                    // Candidate reader: no send on top/leads, no ramp ACK.
                    _ => match pattern {
                        "lead" => action == Action::Send,
                        "questions" | "top/ramp" => {
                            matches!(action, Action::Send | Action::Read | Action::Get)
                        }
                        "rail" | "briefs" | "calls" => matches!(action, Action::Read | Action::Get),
                        _ => own && matches!(action, Action::Read | Action::Get | Action::Ack),
                    },
                }
            })
        })
    })
}

pub(super) fn check_grant(
    config: Option<PathBuf>,
    client: &mut owner_commands::Client,
    id: &ParticipantId,
    grant: &Grant,
) -> Result<(), Error> {
    let registry = Registry::open(config)?;
    if registry.contains(id.as_str()) && !valid(grant, Some(id)) {
        owner_commands::revoke(client, id.as_str())?;
        return Err(Error::refused(
            "reader-seat grant exceeds its reader template; the seat was revoked",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(rules: &[(&str, &[Action])]) -> Grant {
        let mut grant = Grant::default();
        for (pattern, actions) in rules {
            grant.allow(pattern.parse().unwrap(), actions.iter().copied());
        }
        grant
    }
    #[test]
    fn reader_grants_cannot_command_a_sub() {
        assert!(!valid(&grant(&[("to/*", &[Action::Send])]), None));
    }
    #[test]
    fn reader_grants_cannot_combine_candidate_and_lead_sends() {
        assert!(!valid(
            &grant(&[
                ("top/ramp", &[Action::Send]),
                ("top/leads", &[Action::Send])
            ]),
            None
        ));
    }
    #[test]
    fn owner_reader_grants_open_links_without_ack_or_send() {
        assert!(valid(
            &grant(&[("*", &[Action::Get]), ("rail", &[Action::Read])]),
            None
        ));
    }
}
