//! Open only the caller's lead Seat or its own roster-issued seats.

use crate::cli::{
    board_id, board_names,
    config::{Config, io_error},
    participant::{self, Session},
};
use malak::Error;
use malak_core::HandoverFile;
use malak_fs::{Directory, check_user_permissions};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::cli) struct Lead {
    pub config: PathBuf,
    #[serde(default)]
    pub board_id: Option<String>,
    pub active: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::cli) struct Seat {
    pub board: String,
    pub config: PathBuf,
    #[serde(default)]
    pub board_id: Option<String>,
    pub id: String,
    pub seat: PathBuf,
    pub top: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::cli) struct Roster {
    pub top: PathBuf,
    #[serde(skip)]
    pub top_source: PathBuf,
    #[serde(default)]
    pub top_board_id: Option<String>,
    pub leads: BTreeMap<String, Lead>,
    #[serde(alias = "chief_of_staff")]
    pub top_lead: Option<Value>,
    pub candidate: Option<Value>,
    #[serde(default)]
    pub owner: Option<OwnerSeat>,
    pub seats: BTreeMap<String, Vec<Seat>>,
    pub rail_age_days: u64,
    pub lead_silent_minutes: u64,
    pub work_stale_minutes: u64,
    pub ramp_minutes: u64,
    #[serde(default = "ramp_overdue_default")]
    pub ramp_overdue_minutes: u64,
    #[serde(default = "daily_budget_default")]
    pub daily_brief_bytes: usize,
    #[serde(default)]
    pub active_limits: ActiveLimits,
    #[serde(default)]
    pub calls: super::calls::settings::Options,
    #[serde(default = "super::peers::max_per_hour")]
    pub peers_max_per_hour: usize,
    #[serde(default = "super::peers::nudge_after_ms")]
    pub peers_nudge_after_ms: u64,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::cli) struct OwnerSeat {
    pub id: String,
    pub seat: PathBuf,
}

impl Roster {
    pub fn top_config(&self) -> &Path {
        &self.top_source
    }
    pub fn is_top(&self, id: &str) -> bool {
        self.top_board_id.as_deref() == Some(id)
    }

    pub fn lead(&self, id: &str) -> Option<(&str, &Lead)> {
        self.leads
            .iter()
            .filter(|(_, lead)| lead.board_id.as_deref() == Some(id))
            .max_by_key(|(_, lead)| lead.active)
            .map(|(name, lead)| (name.as_str(), lead))
    }

    pub fn registered(&self, id: &str) -> Option<&Path> {
        if self.is_top(id) {
            Some(&self.top)
        } else {
            self.lead(id).map(|(_, lead)| lead.config.as_path())
        }
    }
}

/// Names label roles and paths locate boards; membership follows only the pin.
pub(in crate::cli) fn find(config: &Path) -> Result<Option<Roster>, Error> {
    let id = board_id::read(config)?;
    let mut paths = vec![config.to_owned()];
    paths.extend(
        board_names::list_quiet()?
            .into_iter()
            // An invalid, unrelated config is not an opening of a board.
            // A readable board's malformed/private roster still refuses below.
            .filter(|entry| entry.board.is_ok())
            .map(|entry| entry.path),
    );
    for path in paths {
        if let Some(roster) = load(&path)?
            && roster.registered(&id).is_some()
        {
            return Ok(Some(roster));
        }
    }
    Ok(None)
}

pub(in crate::cli) fn config_for(id: &str, registered: &Path) -> Result<PathBuf, Error> {
    let mut paths = vec![registered.to_owned()];
    paths.extend(
        board_names::list_quiet()?
            .into_iter()
            .map(|entry| entry.path),
    );
    paths
        .into_iter()
        .find(|path| board_id::read(path).is_ok_and(|current| current == id))
        .ok_or_else(|| {
            Error::refused(format!(
                "cannot open roster board {id}; registered config: {}",
                registered.display()
            ))
        })
}

pub(in crate::cli) fn home_label(config: &Path) -> Result<(String, PathBuf), Error> {
    let id = board_id::read(config)?;
    if let Some(roster) = find(config)? {
        if let Some((name, lead)) = roster.lead(&id) {
            return Ok((name.to_owned(), lead.config.clone()));
        }
        if roster.is_top(&id) {
            return Ok((
                board_names::name(&crate::cli::board_group::Entry::read(roster.top.clone())),
                roster.top,
            ));
        }
    }
    Ok((
        board_names::name(&crate::cli::board_group::Entry::read(config.to_owned())),
        config.to_owned(),
    ))
}

fn ramp_overdue_default() -> u64 {
    30
}
fn daily_budget_default() -> usize {
    8192
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::cli) struct ActiveLimits {
    pub top_lead: usize,
    pub lead: usize,
    pub sub: usize,
    pub sub_scope: String,
}

impl Default for ActiveLimits {
    fn default() -> Self {
        Self {
            top_lead: 1,
            lead: 10,
            sub: 20,
            sub_scope: "lead_board".into(),
        }
    }
}

pub(in crate::cli) struct Reader {
    pub home: PathBuf,
    pub name: String,
    pub home_board: String,
    pub seat_key: String,
    pub roster: Option<Roster>,
    pub chief: bool,
    attach_wait: Option<Duration>,
}

pub(in crate::cli) struct ReadSeat {
    pub board: String,
    pub config: PathBuf,
    pub id: malak::ParticipantId,
    pub session: Session,
}

/// A foreign read uses the caller's own recorded reader seat. The selector
/// names the board; it never supplies a seat or another lead's authority.
pub(in crate::cli) fn foreign(config: &Option<PathBuf>) -> Result<Option<ReadSeat>, Error> {
    foreign_with(config, true)
}

/// Resolve the same owned receiving Seat without publishing lifecycle facts.
pub(in crate::cli) fn foreign_metadata(
    config: &Option<PathBuf>,
) -> Result<Option<ReadSeat>, Error> {
    foreign_with(config, false)
}

fn foreign_with(config: &Option<PathBuf>, reconcile: bool) -> Result<Option<ReadSeat>, Error> {
    let Some(path) = config else { return Ok(None) };
    let seat = primary_seat(config.clone(), crate::cli::caller_policy::selected_seat())?;
    if Config::read(config.clone())?
        .board
        .check_seat(path, &seat)
        .is_ok()
    {
        return Ok(None);
    }
    if !seat.id().is_lead() {
        let selected = crate::cli::caller_policy::identity_seat(config.clone())?;
        Config::read(config.clone())?
            .board
            .check_seat(&selected, &seat)?;
    }
    let reader = Reader::open_with(config.clone(), reconcile, None)?;
    let id = board_id::read(path)?;
    let name = reader
        .name_for_id(&id)
        .ok_or_else(|| Error::refused("selected board is not in your organisation"))?;
    let seat = reader.open_board(Some(&name))?;
    if board_id::read(&seat.config)? != id {
        return Err(Error::refused(
            "selected board does not match your recorded reader seat",
        ));
    }
    Ok(Some(seat))
}

pub(in crate::cli) fn load(config: &Path) -> Result<Option<Roster>, Error> {
    let board = Config::read(Some(config.to_owned()))?.board;
    let file = match Directory::open(&board.state)
        .and_then(|root| root.child("org".as_ref()))
        .and_then(|root| root.open_file("roster.json", OFlag::O_RDONLY))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    check_user_permissions(&file, geteuid().as_raw(), true).map_err(io_error)?;
    let mut value: Value = serde_json::from_reader(file).map_err(|error| io_error(error.into()))?;
    // During migration the new key wins, including an explicit null. An old
    // role record must never resurrect a top lead the owner has cleared.
    if let Some(fields) = value.as_object_mut()
        && fields.contains_key("top_lead")
    {
        fields.remove("chief_of_staff");
    }
    let mut roster: Roster =
        serde_json::from_value(value).map_err(|error| io_error(error.into()))?;
    if roster.peers_max_per_hour == 0 {
        return Err(Error::refused(
            "invalid organisation configuration: peers_max_per_hour must be a positive integer",
        ));
    }
    let current = board_id::read(config)?;
    roster.top_source = config.to_owned();
    let top = roster.top_board_id.get_or_insert(current.clone());
    if !board_id::valid(top) || *top != current {
        return Err(Error::refused(format!(
            "roster board ID does not match this board; registered config: {}",
            roster.top.display()
        )));
    }
    for lead in roster.leads.values_mut() {
        if lead.board_id.is_none() {
            lead.board_id = board_id::read(&lead.config).ok();
        }
        if lead
            .board_id
            .as_deref()
            .is_some_and(|id| !board_id::valid(id))
        {
            return Err(Error::refused(
                "roster board_id must be the 64-hex public-key pin",
            ));
        }
    }
    for seat in roster.seats.values_mut().flatten() {
        if seat.board_id.is_none() {
            seat.board_id = if seat.top {
                roster.top_board_id.clone()
            } else {
                roster
                    .leads
                    .get(&seat.board)
                    .and_then(|lead| lead.board_id.clone())
            };
        }
    }
    Ok(Some(roster))
}

pub(in crate::cli) fn primary_home(
    config: Option<PathBuf>,
) -> Result<(PathBuf, Vec<PathBuf>), Error> {
    // An explicit board is the requested view, while the inherited seat
    // still identifies the reader's home board.
    let seat = primary_seat(config.clone(), crate::cli::caller_policy::selected_seat())?;
    let mut paths: Vec<PathBuf> = config.into_iter().collect();
    paths.extend(
        board_names::list_quiet()?
            .into_iter()
            .map(|entry| entry.path),
    );
    let home = paths
        .iter()
        .find(|path| {
            Config::read(Some((*path).clone()))
                .is_ok_and(|config| config.board.check_seat(path, &seat).is_ok())
        })
        .cloned()
        .ok_or_else(|| Error::refused("cannot find the reader's home board"))?;
    if !seat.id().is_lead()
        && !load(&home)?.as_ref().is_some_and(|roster| {
            roster.is_top(
                &seat
                    .board_key()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            ) && roster
                .candidate
                .as_ref()
                .is_some_and(|candidate| candidate["id"] == seat.id().as_str())
        })
    {
        return Err(Error::refused(
            "organisation views require a lead or seated candidate; subs cannot read them",
        ));
    }
    Ok((home, paths))
}

impl Reader {
    pub fn open(config: Option<PathBuf>) -> Result<Self, Error> {
        Self::open_with(config, true, None)
    }

    pub fn open_metadata_with_wait(
        config: Option<PathBuf>,
        wait: Option<Duration>,
    ) -> Result<Self, Error> {
        Self::open_with(config, false, wait)
    }

    fn open_with(
        config: Option<PathBuf>,
        reconcile: bool,
        wait: Option<Duration>,
    ) -> Result<Self, Error> {
        let (home, _) = primary_home(config)?;
        // Validate the caller's session before consulting its roster.
        let mut session = Session::open_with_wait(Some(home.clone()), wait)?;
        if reconcile {
            let _ = super::lifecycle::reconcile(&home, &mut session);
        }
        let home_id = board_id::read(&home)?;
        let mut home_name = board_names::name(&crate::cli::board_group::Entry::read(home.clone()));
        let identity = participant::preview_seat(Some(home.clone()))?;
        let roster = find(&home)?;
        if let Some(found) = &roster {
            home_name = if let Some((name, _)) = found.lead(&home_id) {
                name.to_owned()
            } else {
                board_names::name(&crate::cli::board_group::Entry::read(found.top.clone()))
            };
        }
        let candidate = roster
            .as_ref()
            .and_then(|r| r.candidate.as_ref())
            .filter(|candidate| candidate["id"] == identity.id().as_str());
        let name = candidate
            .and_then(|candidate| candidate["name"].as_str())
            .map(str::to_owned)
            .or_else(|| {
                roster.as_ref().and_then(|r| {
                    if r.is_top(&home_id) {
                        r.top_lead
                            .as_ref()
                            .and_then(|chief| chief["name"].as_str())
                            .map(str::to_owned)
                    } else {
                        r.lead(&home_id).map(|(name, _)| name.to_owned())
                    }
                })
            })
            .unwrap_or_else(|| home_name.clone());
        let chief = roster
            .as_ref()
            .is_some_and(|r| r.is_top(&home_id) && r.top_lead.is_some() && identity.id().is_lead());
        let seat_key = format!(
            "{}:{name}",
            if candidate.is_some() {
                "candidate"
            } else if chief {
                "top"
            } else {
                "lead"
            }
        );
        Ok(Self {
            seat_key,
            home,
            name,
            home_board: home_name,
            roster,
            chief,
            attach_wait: wait,
        })
    }

    pub fn name_for_id(&self, id: &str) -> Option<String> {
        if board_id::read(&self.home).is_ok_and(|home| home == id) {
            return Some(self.home_board.clone());
        }
        let roster = self.roster.as_ref()?;
        if roster.is_top(id) {
            Some(board_names::name(&crate::cli::board_group::Entry::read(
                roster.top.clone(),
            )))
        } else {
            roster.lead(id).map(|(name, _)| name.to_owned())
        }
    }

    pub fn boards(&self) -> Vec<String> {
        let mut names = vec![self.home_board.clone()];
        if let Some(roster) = &self.roster
            && let Some(seats) = roster
                .seats
                .get(&self.seat_key)
                .or_else(|| roster.seats.get(&format!("chief_of_staff:{}", self.name)))
        {
            names.extend(
                seats
                    .iter()
                    .filter(|seat| {
                        seat.board_id.as_deref().is_some_and(|id| {
                            roster.is_top(id)
                                || roster.lead(id).is_some_and(|(_, lead)| lead.active)
                        })
                    })
                    .map(|seat| seat.board.clone()),
            );
        }
        names.sort();
        names.dedup();
        names
    }

    pub fn open_board(&self, name: Option<&str>) -> Result<ReadSeat, Error> {
        let name = name.unwrap_or(&self.home_board);
        if name == self.home_board {
            return Ok(ReadSeat {
                board: name.to_owned(),
                config: self.home.clone(),
                id: participant::preview_seat(Some(self.home.clone()))?
                    .id()
                    .clone(),
                session: Session::open_with_wait(Some(self.home.clone()), self.attach_wait)?,
            });
        }
        let roster = self.roster.as_ref().ok_or_else(|| {
            Error::refused("no cross-board read seat; ask the owner to run org setup")
        })?;
        if roster
            .lead(&board_id::read(&self.home)?)
            .is_some_and(|(_, lead)| !lead.active)
        {
            return Err(Error::refused(
                "your lead was removed from the organisation",
            ));
        }
        let seat = roster
            .seats
            .get(&self.seat_key)
            .or_else(|| roster.seats.get(&format!("chief_of_staff:{}", self.name)))
            .into_iter()
            .flatten()
            .find(|seat| seat.board == name)
            .ok_or_else(|| Error::refused(format!("no read seat on board {name}")))?;
        if !seat.board_id.as_deref().is_some_and(|id| {
            roster.is_top(id) || roster.lead(id).is_some_and(|(_, lead)| lead.active)
        }) {
            return Err(Error::refused(format!(
                "board {name} was removed from the organisation"
            )));
        }
        let key = HandoverFile::read(&seat.seat).map_err(|_| {
            Error::refused(format!(
                "cannot open your read seat on board {name}; ask the owner to run org reseat"
            ))
        })?;
        if key.id().as_str() != seat.id || key.id().is_lead() {
            return Err(Error::refused("organisation read seat changed identity"));
        }
        let pin = key
            .board_key()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if seat.board_id.as_deref().is_some_and(|id| id != pin) {
            return Err(Error::refused("organisation read seat changed board ID"));
        }
        let config = config_for(&pin, &seat.config)?;
        Config::read(Some(config.clone()))?
            .board
            .check_seat(&seat.seat, &key)
            .map_err(|_| {
                Error::refused(format!(
                    "your read seat no longer matches board {name}; ask the owner to run org reseat"
                ))
            })?;
        Ok(ReadSeat {
            board: name.to_owned(),
            config,
            id: key.id().clone(),
            session: Session::open_reader(
                key,
                self.attach_wait.map_or(Duration::from_secs(2), |wait| {
                    wait.min(Duration::from_secs(2))
                }),
            )?,
        })
    }
}

pub(in crate::cli) fn primary_seat(
    config: Option<PathBuf>,
    inherited: Option<PathBuf>,
) -> Result<HandoverFile, Error> {
    let path = match inherited {
        // Resolve the home board from this pinned identity, then validate and
        // attach there. An unrelated or absent default config is irrelevant.
        Some(path) => path,
        None => crate::cli::caller_policy::identity_seat(config.clone())?,
    };
    super::orders::owner::refuse_path(config.as_deref(), &path)?;
    let seat = HandoverFile::read(path)?;
    super::orders::owner::refuse_agent(config.as_deref(), &seat)?;
    Ok(seat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use malak_core::{HandoverTarget, HandoverWrite};
    use malak_proto::{Binding, Entrance};
    use malak_testkit::unix_socket::SocketDir;

    #[test]
    fn explicit_config_with_inherited_key_does_not_require_a_default_board() {
        let root = SocketDir::new().unwrap();
        let path = root.path().join("lead.seat");
        let key = HandoverFile::new(
            Binding {
                version: 1,
                entrance: Entrance::Lead,
            },
            format!("unix:{}/l/s", root.path().display()),
            [3; 32],
            "lead".parse().unwrap(),
            String::new(),
            Vec::new().into(),
            [7; 32].into(),
        )
        .unwrap();
        HandoverTarget::prepare(&path, geteuid().as_raw(), HandoverWrite::New)
            .unwrap()
            .write(&key)
            .unwrap();
        let config = root.path().join("explicit.toml");
        std::fs::write(
            &config,
            format!(
                "[board]\nstate = {:?}\nsocket_folder = {:?}\n",
                root.path().join("state"),
                root.path().join("sockets")
            ),
        )
        .unwrap();
        assert!(!root.path().join("default/board.toml").exists());
        let inherited = primary_seat(Some(config), Some(path)).unwrap();
        assert_eq!(inherited.board_key(), &[3; 32]);
    }

    #[test]
    fn chiefs_home_board_label_is_independent_of_its_reader_name() {
        let reader = Reader {
            home: PathBuf::from("/fixture/top.toml"),
            name: "chief".into(),
            home_board: "top".into(),
            seat_key: "chief_of_staff:chief".into(),
            roster: None,
            chief: true,
            attach_wait: None,
        };
        assert_eq!(reader.boards(), vec!["top"]);
    }
}
