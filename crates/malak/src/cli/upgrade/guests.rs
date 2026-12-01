//! Retire recorded outsider seats without guessing from a participant's grant.

use super::super::{
    board, board_group, board_id, board_names, config, managed_seats, output, owner_commands,
};
use malak::{Error, Grant, ParticipantId};
use malak_core::{OwnerCredential, ParticipantStatus};
use malak_fs::trusted_parent;
use nix::unistd::geteuid;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const RECEIPT: &str = "upgrade/guest-removal.json";
const REGISTRY: &str = "guest-inboxes/inboxes.json";
const ENTRY_PREFIX: &str = "- 2026-11-30 · Guest messaging is removed:";

struct Entry {
    config: PathBuf,
    board: config::Board,
    pin: String,
}

#[derive(Default)]
struct Identities {
    recorded: BTreeMap<String, BTreeSet<String>>,
    protected: BTreeMap<String, BTreeSet<String>>,
    unresolved_org: BTreeSet<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    revoked_ids: BTreeSet<String>,
    at: String,
}

fn entries(explicit: impl IntoIterator<Item = PathBuf>) -> Result<Vec<Entry>, Error> {
    let mut paths = explicit.into_iter().collect::<Vec<_>>();
    paths.extend(
        board_names::list_quiet()?
            .into_iter()
            .map(|entry| entry.path),
    );
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for path in paths {
        let board = config::Config::read(Some(path.clone()))?.board;
        if seen.insert(board.state.clone())
            && board
                .state
                .join(OwnerCredential::FILE_NAME)
                .try_exists()
                .map_err(config::io_error)?
        {
            entries.push(Entry {
                pin: board_id::from_board(&board)?,
                config: path,
                board,
            });
        }
    }
    Ok(entries)
}

fn identities(entries: &[Entry]) -> Result<Identities, Error> {
    let mut ids = Identities::default();
    for entry in entries {
        let state = &entry.board.state;
        for path in crate::cli::credentials::json_files(&state.join("launches"))? {
            let Some(record) = managed_seats::read::<Value>(&path)? else {
                continue;
            };
            if record["board"] == entry.pin
                && let Some(id) = record["id"].as_str()
                && path.file_stem().and_then(|name| name.to_str()) == Some(id)
            {
                let identities = if record["phase"] == "guest" {
                    &mut ids.recorded
                } else {
                    &mut ids.protected
                };
                identities
                    .entry(entry.pin.clone())
                    .or_default()
                    .insert(id.into());
            }
        }
        if let Some(guests) = managed_seats::read::<Vec<Value>>(&state.join(REGISTRY))? {
            for guest in guests {
                if let (Some(pin), Some(id)) = (
                    board_id::public_pin(&guest["pin"]),
                    guest["inbox"]
                        .as_str()
                        .and_then(|inbox| inbox.strip_prefix("to/")),
                ) {
                    ids.recorded.entry(pin).or_default().insert(id.into());
                }
            }
        }
        if let Some(readers) = managed_seats::read::<BTreeMap<String, String>>(
            &state.join("reader-grant-limits.json"),
        )? {
            ids.protected
                .entry(entry.pin.clone())
                .or_default()
                .extend(readers.into_keys());
        }
        for path in crate::cli::credentials::json_files(&state.join("mailbox/readers"))? {
            if let Some(reader) = managed_seats::read::<Value>(&path)?
                && let Some(id) = reader["id"].as_str()
            {
                ids.protected
                    .entry(entry.pin.clone())
                    .or_default()
                    .insert(id.into());
            }
        }
        if let Some(roster) = managed_seats::read::<Value>(&state.join("org/roster.json"))? {
            for seat in roster["seats"]
                .as_object()
                .into_iter()
                .flat_map(|roles| roles.values())
                .flat_map(|seats| seats.as_array().into_iter().flatten())
            {
                let Some(id) = seat["id"].as_str() else {
                    continue;
                };
                let pin = seat["board_id"]
                    .as_str()
                    .filter(|pin| board_id::valid(pin))
                    .map(str::to_owned)
                    .or_else(|| (seat["top"] == true).then(|| entry.pin.clone()))
                    .or_else(|| {
                        let lead = &roster["leads"][seat["board"].as_str()?];
                        lead["board_id"]
                            .as_str()
                            .filter(|pin| board_id::valid(pin))
                            .map(str::to_owned)
                            .or_else(|| {
                                lead["config"]
                                    .as_str()
                                    .and_then(|path| board_id::read(Path::new(path)).ok())
                            })
                    })
                    .or_else(|| {
                        seat["config"]
                            .as_str()
                            .and_then(|path| board_id::read(Path::new(path)).ok())
                    });
                if let Some(pin) = pin {
                    ids.protected.entry(pin).or_default().insert(id.into());
                } else {
                    // A stale locator must not turn an owner-written reader
                    // into a revocable outsider. This grants no new access.
                    ids.unresolved_org.insert(id.into());
                }
            }
            if let Some(id) = roster["candidate"]["id"].as_str() {
                ids.protected
                    .entry(entry.pin.clone())
                    .or_default()
                    .insert(id.into());
            }
        }
    }
    Ok(ids)
}

fn recorded(ids: &Identities, entry: &Entry, id: &ParticipantId) -> bool {
    !id.is_lead()
        && ids
            .recorded
            .get(&entry.pin)
            .is_some_and(|known| known.contains(id.as_str()))
        && !protected(ids, entry, id)
}

fn protected(ids: &Identities, entry: &Entry, id: &ParticipantId) -> bool {
    id.is_lead()
        || ids.unresolved_org.contains(id.as_str())
        || ids
            .protected
            .get(&entry.pin)
            .is_some_and(|known| known.contains(id.as_str()))
}

fn resembles_guest(person: &ParticipantStatus) -> Result<bool, Error> {
    let old = crate::cli::grant(&["lead:send".into()])?;
    let current = crate::cli::grant(&[
        "lead:send".into(),
        format!("{}:read,get,ack", person.id.inbox()),
    ])?;
    let same = |expected: &Grant| {
        person.grant.ends() == expected.ends()
            && person.grant.rules().len() == expected.rules().len()
            && expected
                .rules()
                .iter()
                .all(|rule| person.grant.rules().contains(rule))
    };
    Ok(same(&old) || same(&current))
}

fn ambiguous(ids: &Identities, entry: &Entry, person: &ParticipantStatus) -> Result<bool, Error> {
    if person.revoked || protected(ids, entry, &person.id) || recorded(ids, entry, &person.id) {
        return Ok(false);
    }
    // Stock workers/adopted chats have launch records, even if their grant
    // was narrowed later. An exact grant alone never authorises revocation.
    if managed_seats::read::<Value>(
        &entry
            .board
            .state
            .join(format!("launches/{}.json", person.id)),
    )?
    .is_some()
    {
        return Ok(false);
    }
    resembles_guest(person)
}

pub(super) fn pending(explicit: impl IntoIterator<Item = PathBuf>) -> Result<bool, Error> {
    let entries = entries(explicit)?;
    let ids = identities(&entries)?;
    for entry in &entries {
        if let Some(registry) =
            managed_seats::read::<Vec<Value>>(&entry.board.state.join(REGISTRY))?
            && (registry.is_empty()
                || registry.iter().any(|guest| {
                    board_id::public_pin(&guest["pin"])
                        .is_some_and(|pin| entries.iter().any(|entry| entry.pin == pin))
                }))
        {
            return Ok(true);
        }
        let receipt = managed_seats::read::<Receipt>(&entry.board.state.join(RECEIPT))?;
        for person in malak_core::inspect_participants(&entry.board.state)? {
            if recorded(&ids, entry, &person.id)
                && (!person.revoked
                    || receipt.as_ref().is_some_and(|receipt| {
                        !receipt.revoked_ids.contains(person.id.as_str())
                            && person
                                .revoked_at_ms
                                .is_some_and(|at| timestamp(at) >= receipt.at)
                    }))
                || receipt.is_none() && ambiguous(&ids, entry, &person)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn run(explicit: impl IntoIterator<Item = PathBuf>) -> Result<BTreeSet<String>, Error> {
    let entries = entries(explicit)?;
    let ids = identities(&entries)?;
    let mut summaries = BTreeSet::new();
    for entry in &entries {
        let people = malak_core::inspect_participants(&entry.board.state)?;
        let candidates = people
            .iter()
            .filter(|person| recorded(&ids, entry, &person.id))
            .collect::<Vec<_>>();
        let mut reviews = 0;
        for person in &people {
            if ambiguous(&ids, entry, person)? {
                reviews += 1;
                output::details(
                    "Possible legacy guest: access kept; review before revoking.",
                    &[
                        ("ID", person.id.as_str()),
                        ("Name", person.name.as_str()),
                        (
                            "Revoke after review",
                            &format!("malak --board {} revoke {}", entry.pin, person.id),
                        ),
                    ],
                )?;
            }
        }
        let path = entry.board.state.join(RECEIPT);
        let previous = managed_seats::read::<Receipt>(&path)?;
        if candidates.is_empty() && reviews == 0 && previous.is_none() {
            continue;
        }
        let fresh = previous.is_none();
        let before = previous
            .as_ref()
            .map_or(0, |receipt| receipt.revoked_ids.len());
        let mut receipt = previous.unwrap_or_else(|| Receipt {
            revoked_ids: BTreeSet::new(),
            at: timestamp(crate::cli::output::now_ms()),
        });
        config::private_directory(&entry.board.state.join("upgrade"))?;
        managed_seats::write(&path, &receipt)?;
        if candidates.iter().any(|person| !person.revoked) {
            if board_group::is_running(&entry.board)? {
                return Err(Error::refused("stop the board before retiring guest seats"));
            }
            board::administer(&entry.board, |client| {
                for person in &candidates {
                    if !person.revoked {
                        let status = owner_commands::status(client, &[("id", person.id.as_str())])?;
                        if status["participants"][0]["claim"]["state"] == "bound" {
                            owner_commands::release_quiet(client, person.id.as_str())?;
                        }
                        owner_commands::revoke_quiet(client, &person.id)?;
                        receipt.revoked_ids.insert(person.id.to_string());
                        managed_seats::write(&path, &receipt)?;
                    }
                }
                Ok(())
            })?;
        }
        // Recover a crash after REVOKE persisted but before its receipt save.
        for person in &candidates {
            if person
                .revoked_at_ms
                .is_some_and(|at| timestamp(at) >= receipt.at)
            {
                receipt.revoked_ids.insert(person.id.to_string());
            }
        }
        managed_seats::write(&path, &receipt)?;
        if fresh || receipt.revoked_ids.len() != before {
            summaries.insert(entry.pin.clone());
        }
        output::details(
            "Guest messaging removed.",
            &[
                ("Config", &entry.config.to_string_lossy()),
                (
                    "Result",
                    &format!(
                        "Removed {} recorded guest seats; their past messages are kept. {reviews} possible legacy guests kept for review.",
                        receipt.revoked_ids.len()
                    ),
                ),
            ],
        )?;
    }
    // Keep all source registrations until every receiving board completed.
    // These files hold only local paths/pins, not messages or credentials.
    for entry in &entries {
        let path = entry.board.state.join(REGISTRY);
        let Some(mut registry) = managed_seats::read::<Vec<Value>>(&path)? else {
            continue;
        };
        registry.retain(|guest| {
            !board_id::public_pin(&guest["pin"])
                .is_some_and(|pin| entries.iter().any(|entry| entry.pin == pin))
        });
        if registry.is_empty() {
            let (parent, name) =
                trusted_parent(&path, geteuid().as_raw()).map_err(config::io_error)?;
            parent
                .remove(name.to_str().unwrap())
                .map_err(config::io_error)?;
            parent.sync().map_err(config::io_error)?;
        } else {
            managed_seats::write(&path, &registry)?;
            output::result(&format!(
                "Kept {} legacy credential references to boards outside this upgrade inventory for rekey/revoke review.",
                registry.len()
            ))?;
        }
    }
    Ok(summaries)
}

fn timestamp(ms: u64) -> String {
    let at = time::OffsetDateTime::from_unix_timestamp((ms / 1000) as i64).unwrap();
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        at.date(),
        at.hour(),
        at.minute(),
        at.second(),
        ms % 1000
    )
}

pub(in crate::cli) fn changelog(
    config: &Path,
    board: &config::Board,
) -> Result<Cow<'static, str>, Error> {
    let Some(receipt) = managed_seats::read::<Receipt>(&board.state.join(RECEIPT))? else {
        return Ok(Cow::Borrowed(super::CHANGELOG));
    };
    let entries = entries(Some(config.to_owned()))?;
    let ids = identities(&entries)?;
    let pin = board_id::from_board(board)?;
    let entry = entries
        .iter()
        .find(|entry| entry.pin == pin)
        .ok_or_else(|| Error::refused("upgraded board is missing from its inventory"))?;
    let people = malak_core::inspect_participants(&board.state)?;
    let removed = people
        .iter()
        .filter(|person| person.revoked && receipt.revoked_ids.contains(person.id.as_str()))
        .count();
    let mut reviews = 0;
    for person in &people {
        reviews += usize::from(ambiguous(&ids, entry, person)?);
    }
    Ok(with_summary(removed, reviews))
}

fn with_summary(removed: usize, reviews: usize) -> Cow<'static, str> {
    // Keep the summary immediately after its stable changelog entry. A later
    // upgrade whose previous entry is this one must not announce it again.
    let entry = super::CHANGELOG
        .lines()
        .find(|line| line.starts_with(ENTRY_PREFIX))
        .expect("guest removal has a stable changelog entry");
    let seats = if removed == 1 {
        "guest seat"
    } else {
        "guest seats"
    };
    let review = if reviews == 1 {
        "1 participant looks like an old guest".to_owned()
    } else {
        format!("{reviews} participants look like old guests")
    };
    let summary = format!(
        "{entry}\n- Removed {removed} {seats}; their past messages are kept. {review}; review them with malak board status. Revoke only after review with malak revoke ID."
    );
    Cow::Owned(super::CHANGELOG.replacen(entry, &summary, 1))
}

pub(super) fn notice_entry(previous: Option<&str>) -> Option<&str> {
    let entries = super::CHANGELOG
        .lines()
        .filter(|line| line.starts_with("- "))
        .collect::<Vec<_>>();
    let removal = entries
        .iter()
        .position(|line| line.starts_with(ENTRY_PREFIX))
        .unwrap();
    let prior = previous.and_then(|previous| entries.iter().position(|line| *line == previous));
    if prior.is_none_or(|prior| prior <= removal) {
        entries.get(removal + 1).copied()
    } else {
        previous
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_upgrade_does_not_repeat_the_removal_summary() {
        let changelog = with_summary(3, 2);
        let previous = malak_core::upgrade_notice::latest_change(super::super::CHANGELOG);
        let notice = malak_core::upgrade_notice::message(
            Some(&"a".repeat(64)),
            &"b".repeat(64),
            &changelog,
            previous,
        );
        assert!(!notice.contains("Removed 3 guest seats"), "{notice}");
    }

    #[test]
    fn a_new_migration_is_included_when_the_prior_build_knew_about_removal() {
        let changelog = with_summary(1, 0);
        let previous = malak_core::upgrade_notice::latest_change(super::super::CHANGELOG);
        let notice = malak_core::upgrade_notice::message(
            Some(&"a".repeat(64)),
            &"b".repeat(64),
            &changelog,
            notice_entry(previous),
        );
        assert!(notice.contains("Removed 1 guest seat;"), "{notice}");
    }

    #[test]
    fn the_migration_receipt_timestamp_is_rfc3339() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(timestamp(1_000_001), "1970-01-01T00:16:40.001Z");
    }
}
