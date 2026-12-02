//! Peer channel scope and roster roles; grants alone cannot make a sub a peer.

use super::super::seats::{self, ReadSeat, Reader, Roster};
use super::{mentions, top_name};
use crate::cli::{
    board_id, caller, config,
    participant::{self, Session},
};
use malak::Error;
use std::{path::PathBuf, time::Duration};

pub(in crate::cli) fn selected_top(config: &Option<PathBuf>) -> Result<Option<Roster>, Error> {
    let path = config
        .clone()
        .or_else(|| {
            participant::preview_seat(None)
                .ok()
                .and_then(|seat| caller::source(&seat))
        })
        .or_else(|| config::default_path().ok().filter(|path| path.exists()));
    let Some(path) = path else {
        return Ok(None);
    };
    let roster = seats::load(&path)?;
    if let Some(roster) = &roster
        && !roster.is_top(&board_id::read(&path)?)
    {
        return Err(Error::refused("peer roster is not on its pinned top board"));
    }
    Ok(roster)
}

pub(in crate::cli) fn check_read(config: &Option<PathBuf>, roster: &Roster) -> Result<(), Error> {
    let seat = seats::primary_seat(config.clone(), crate::cli::caller_policy::selected_seat())?;
    let pin: String = seat
        .board_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if seat.id().is_lead()
        && (roster.is_top(&pin) && roster.top_lead.is_some()
            || roster.lead(&pin).is_some_and(|(_, lead)| lead.active))
    {
        return Ok(());
    }
    if roster.is_top(&pin) && mentions::leads(roster)?.values().any(|id| id == seat.id()) {
        return Ok(());
    }
    Err(Error::refused(
        "top-board peers is for active leads and the chief of staff; subs and workers have no access",
    ))
}

pub(super) struct Context {
    pub home: PathBuf,
    pub top: ReadSeat,
    pub roster: Roster,
    pub leads: mentions::Leads,
    pub owner: bool,
}

pub(super) fn context(config: Option<PathBuf>) -> Result<Context, Error> {
    context_with_wait(config, None)
}

pub(super) fn context_with_wait(
    config: Option<PathBuf>,
    wait: Option<Duration>,
) -> Result<Context, Error> {
    if crate::cli::caller_policy::selected_seat().is_none()
        && crate::cli::caller_policy::identity_seat(config.clone()).is_err()
    {
        let roster = selected_top(&config)?
            .ok_or_else(|| Error::refused("owner peer notes require the organisation top board"))?;
        let (session, id) = super::super::orders::owner::open_peer(roster.top_config())?;
        let leads = mentions::leads(&roster)?;
        return Ok(Context {
            home: roster.top_config().into(),
            top: ReadSeat {
                board: top_name(&roster),
                config: roster.top_config().into(),
                id: id.parse()?,
                session,
            },
            roster,
            leads,
            owner: true,
        });
    }
    let identity = seats::primary_seat(config.clone(), crate::cli::caller_policy::selected_seat())?;
    if !identity.id().is_lead() {
        let roster = selected_top(&config)?
            .ok_or_else(|| Error::refused("peers requires the organisation top board"))?;
        let leads = mentions::leads(&roster)?;
        let name = mentions::label(&leads, identity.id().as_str())
            .ok_or_else(|| Error::refused("peers is for active leads and the chief of staff"))?;
        let lead = roster
            .leads
            .get(name)
            .filter(|lead| lead.active)
            .ok_or_else(|| Error::refused("peer reader is not an active lead"))?;
        let home = seats::config_for(
            lead.board_id
                .as_deref()
                .ok_or_else(|| Error::refused("peer lead has no board ID"))?,
            &lead.config,
        )?;
        let top = ReadSeat {
            board: top_name(&roster),
            config: roster.top_config().into(),
            id: identity.id().clone(),
            session: Session::open_with_wait(config, wait)?,
        };
        return Ok(Context {
            home,
            top,
            roster,
            leads,
            owner: false,
        });
    }
    let reader = Reader::open_metadata_with_wait(config.clone(), wait)?;
    let roster = reader
        .roster
        .as_ref()
        .ok_or_else(|| Error::refused("peers requires an organisation roster"))?;
    let leads = mentions::leads(roster)?;
    if let Some(selected) = &config {
        let selected_id = board_id::read(selected)?;
        if !roster.is_top(&selected_id) && selected_id != board_id::read(&reader.home)? {
            return Err(Error::refused(
                "post peers only on your organisation's top board",
            ));
        }
    }
    if !reader.chief
        && !roster
            .lead(&board_id::read(&reader.home)?)
            .is_some_and(|(_, lead)| lead.active)
    {
        return Err(Error::refused(
            "peers is for active leads and the chief of staff",
        ));
    }
    let top = reader.open_board(Some(&top_name(roster)))?;
    if leads.get(&reader.name) != Some(&top.id) {
        return Err(Error::refused(
            "your top-board seat is not registered for peers",
        ));
    }
    Ok(Context {
        home: reader.home,
        top,
        roster: roster.clone(),
        leads,
        owner: false,
    })
}
