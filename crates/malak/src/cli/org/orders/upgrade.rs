//! Add only the passed organisation permissions to verified managed roles.

use crate::cli::{
    board, board_group, board_id, board_list, board_names, caller_policy, config::Config,
    credentials, managed_seats, org::seats, owner_commands, owner_for_board_quiet, reader_seats,
};
use malak::{Action, Error, Grant, ParticipantId};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

struct Change {
    id: ParticipantId,
    grant: Option<Grant>,
    mode: Option<&'static str>,
    orders: bool,
    peers: bool,
}

#[derive(Default)]
pub(in crate::cli) struct AccessChanges {
    pub orders: usize,
    pub peers: usize,
}

#[derive(Default)]
struct Plan {
    changes: Vec<Change>,
    skipped: BTreeSet<String>,
    top: bool,
}

fn role(roster: &seats::Roster, board: &str, id: &str) -> Option<&'static str> {
    for (role, issued) in &roster.seats {
        if !issued
            .iter()
            .any(|seat| seat.id == id && seat.board_id.as_deref() == Some(board))
        {
            continue;
        }
        if let Some(name) = role.strip_prefix("lead:")
            && roster.leads.get(name).is_some_and(|lead| lead.active)
            && roster.is_top(board)
        {
            return Some("t4");
        }
        if let Some(name) = roster
            .top_lead
            .as_ref()
            .and_then(|top| top["name"].as_str())
            && (role == &format!("top:{name}") || role == &format!("chief_of_staff:{name}"))
            && roster.lead(board).is_some_and(|(_, lead)| lead.active)
        {
            return Some("t3-top");
        }
    }
    None
}

fn added(grant: &Grant, name: &str, actions: &[Action]) -> Option<Grant> {
    let channel = name.parse().expect("valid organisation channel");
    let missing: Vec<_> = actions
        .iter()
        .copied()
        .filter(|action| !grant.covers(*action, &channel))
        .collect();
    if missing.is_empty() {
        return None;
    }
    let mut updated = Grant::default();
    updated.set_end(grant.ends());
    let mut applied = false;
    for rule in grant.rules() {
        let mut actions: Vec<_> = rule.actions().collect();
        if !applied && rule.pattern().as_str() == name {
            actions.extend(missing.iter().copied());
            applied = true;
        }
        updated.allow(rule.pattern().clone(), actions);
    }
    if !applied {
        updated.allow(name.parse().expect("valid pattern"), missing);
    }
    Some(updated)
}

fn plan(config: &Path, client: Option<&mut owner_commands::Client>) -> Result<Plan, Error> {
    let settings = Config::read(Some(config.into()))?.board;
    if !settings.state.exists() {
        return Ok(Plan::default());
    }
    let pin = board_id::from_board(&settings)?;
    let workers = credentials::managed_workers(&settings, &pin)?;
    let roster = seats::find(config)?;
    let roles = roster
        .as_ref()
        .map(|roster| super::migration::read(roster.top_config()))
        .transpose()?
        .flatten();
    let modes: BTreeMap<String, String> =
        managed_seats::read(&settings.state.join("reader-grant-limits.json"))?.unwrap_or_default();
    let people: Vec<(ParticipantId, bool, Grant)> = if let Some(client) = client {
        owner_commands::status(client, &[])?["participants"]
            .as_array()
            .ok_or_else(|| Error::unavailable("participant inventory unavailable"))?
            .iter()
            .map(|person| {
                Ok((
                    person["id"]
                        .as_str()
                        .ok_or_else(|| Error::unavailable("participant has no ID"))?
                        .parse()?,
                    person["revoked"] == true,
                    owner_commands::grant_from_json(&person["grant"])?,
                ))
            })
            .collect::<Result<_, Error>>()?
    } else {
        crate::cli::upgrade::inventory::participants(&settings)?
            .into_iter()
            .map(|person| (person.id, person.revoked, person.grant))
            .collect()
    };
    let mut changes = Vec::new();
    for (id, revoked, grant) in people {
        if revoked
            || id.is_lead()
            || roles
                .as_ref()
                .is_some_and(|roles| roles.skipped_ids.contains(id.as_str()))
        {
            continue;
        }
        let reader = reader_seats::registered(Some(config.into()), &id)?;
        let mode = if reader {
            roster
                .as_ref()
                .and_then(|roster| role(roster, &pin, id.as_str()))
        } else {
            None
        };
        let owner = roles.as_ref().is_some_and(|roles| roles.top_verified)
            && roster.as_ref().is_some_and(|roster| {
                roster.is_top(&pin)
                    && roster
                        .owner
                        .as_ref()
                        .is_some_and(|owner| owner.id == id.as_str())
            });
        let actions: &[Action] = if mode.is_some() {
            &[Action::Read, Action::Get]
        } else if !reader && workers.contains(id.as_str()) {
            &[Action::Ack]
        } else if owner {
            &[]
        } else {
            continue;
        };
        let order_change = added(&grant, "orders", actions);
        let peer_actions: &[Action] = if mode == Some("t4") {
            &[Action::Send, Action::Read, Action::Get]
        } else if owner {
            &[Action::Send, Action::Get]
        } else {
            &[]
        };
        let peer_change = added(
            order_change.as_ref().unwrap_or(&grant),
            "peers",
            peer_actions,
        );
        let orders = order_change.is_some();
        let peers = peer_change.is_some();
        let replacement = peer_change.or(order_change);
        let mode = mode.filter(|mode| modes.get(id.as_str()).map(String::as_str) != Some(*mode));
        if replacement.is_some() || mode.is_some() {
            changes.push(Change {
                id,
                grant: replacement,
                mode,
                orders,
                peers,
            });
        }
    }
    Ok(Plan {
        changes,
        top: roles.as_ref().is_some_and(|roles| roles.top_verified)
            && roster.as_ref().is_some_and(|roster| roster.is_top(&pin)),
        skipped: roles.map(|roles| roles.skipped).unwrap_or_default(),
    })
}

fn configs(explicit: Option<PathBuf>) -> Result<Vec<PathBuf>, Error> {
    let mut pins = BTreeSet::new();
    let mut paths = Vec::new();
    for group in board_names::discover(&board_list::directory()?, explicit) {
        let entry = group.primary();
        let settings = entry.board.as_ref().map_err(Clone::clone)?;
        if !settings.state.exists() {
            continue;
        }
        if pins.insert(board_id::from_board(settings)?) {
            paths.push(entry.path.clone());
        }
    }
    Ok(paths)
}

pub(in crate::cli) fn pending(explicit: Option<PathBuf>) -> Result<bool, Error> {
    for config in configs(explicit)? {
        let settings = Config::read(Some(config.clone()))?.board;
        let changes = if board_group::is_running(&settings)? {
            plan(&config, Some(&mut owner_for_board_quiet(&settings)?.0))?
        } else {
            plan(&config, None)?
        };
        if !changes.changes.is_empty() || !changes.skipped.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The upgrade entry point has already captured and confirmed the owner.
pub(in crate::cli) fn apply(
    explicit: Option<PathBuf>,
    caller: &Value,
) -> Result<AccessChanges, Error> {
    let mut total = AccessChanges::default();
    for config in configs(explicit)? {
        let settings = Config::read(Some(config.clone()))?.board;
        let change = |client: &mut owner_commands::Client| -> Result<AccessChanges, Error> {
            let plan = plan(&config, Some(client))?;
            super::migration::report(&config, &plan.skipped)?;
            if plan.changes.is_empty() && !plan.top {
                return Ok(AccessChanges::default());
            }
            let result = (|| {
                let mut count = AccessChanges::default();
                if plan.top {
                    owner_commands::create_channel_quiet(client, "peers")?;
                }
                for change in plan.changes {
                    if let Some(grant) = change.grant {
                        client.replace_grant(&change.id, &grant)?;
                        count.orders += usize::from(change.orders);
                        count.peers += usize::from(change.peers);
                    }
                    if let Some(mode) = change.mode {
                        caller_policy::record_reader(Some(config.clone()), &change.id, mode)?;
                    }
                }
                Ok(count)
            })();
            caller_policy::account::record(
                &config,
                "upgrade order access",
                "managed seats",
                caller,
                result.as_ref().map(|_| ()),
            )?;
            result
        };
        let changed = if board_group::is_running(&settings)? {
            change(&mut owner_for_board_quiet(&settings)?.0)?
        } else {
            board::administer(&settings, change)?
        };
        total.orders += changed.orders;
        total.peers += changed.peers;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_order_ack_keeps_other_rules_and_expiry() {
        let mut grant = Grant::default();
        grant.allow("orders".parse().unwrap(), [Action::Read, Action::Get]);
        grant.allow("custom/*".parse().unwrap(), [Action::Send, Action::Create]);
        grant.set_end(Some(
            std::time::UNIX_EPOCH + std::time::Duration::new(1000, 123),
        ));
        let updated = added(&grant, "orders", &[Action::Ack]).unwrap();
        assert_eq!(updated.ends(), grant.ends());
        assert_eq!(updated.rules()[1], grant.rules()[1]);
        assert!(updated.covers(Action::Ack, &"orders".parse().unwrap()));
        assert!(added(&updated, "orders", &[Action::Ack]).is_none());
    }
}
