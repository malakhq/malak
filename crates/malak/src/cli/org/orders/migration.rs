//! Unresolved legacy roster locators never authorise new order access.

use crate::cli::{board_id, config::Config, managed_seats, output};
use malak::Error;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

pub(super) struct Roles {
    pub top_verified: bool,
    pub owner_missing: bool,
    pub skipped_ids: BTreeSet<String>,
    pub skipped: BTreeSet<String>,
}

pub(super) fn read(config: &Path) -> Result<Option<Roles>, Error> {
    let settings = Config::read(Some(config.into()))?.board;
    let Some(roster) = managed_seats::read::<Value>(&settings.state.join("org/roster.json"))?
    else {
        return Ok(None);
    };
    let mut roles = Roles {
        top_verified: board_id::from_record(&roster, "top_board_id", "top").as_deref()
            == Some(board_id::from_board(&settings)?.as_str()),
        owner_missing: !roster["owner"].is_object(),
        skipped_ids: BTreeSet::new(),
        skipped: BTreeSet::new(),
    };
    if !roles.top_verified
        && let Some(id) = roster["owner"]["id"].as_str()
    {
        roles.skipped_ids.insert(id.into());
        roles.skipped.insert(format!("owner ({id})"));
    }
    for (name, lead) in roster["leads"].as_object().into_iter().flatten() {
        if lead["active"] == true && board_id::from_record(lead, "board_id", "config").is_none() {
            roles.skipped.insert(format!("lead:{name}"));
        }
    }
    for (role, seats) in roster["seats"].as_object().into_iter().flatten() {
        let holder_verified = role.strip_prefix("lead:").is_none_or(|name| {
            board_id::from_record(&roster["leads"][name], "board_id", "config").is_some()
        });
        for seat in seats.as_array().into_iter().flatten() {
            if roles.top_verified
                && holder_verified
                && board_id::from_record(seat, "board_id", "config").is_some()
            {
                continue;
            }
            if let Some(id) = seat["id"].as_str() {
                roles.skipped_ids.insert(id.into());
                roles.skipped.insert(format!("{role} ({id})"));
            }
        }
    }
    Ok(Some(roles))
}

pub(super) fn report(config: &Path, skipped: &BTreeSet<String>) -> Result<(), Error> {
    for role in skipped {
        output::details(
            "Skipped unresolved organisation role.",
            &[
                ("Config", &config.to_string_lossy()),
                ("Role", role),
                (
                    "Reason",
                    "No verifiable board identity; access kept unchanged.",
                ),
            ],
        )?;
    }
    Ok(())
}
