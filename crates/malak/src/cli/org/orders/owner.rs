//! Owner order credentials never enter an agent configuration.

use crate::cli::{
    caller_policy::{self, Operation, Scope},
    config::{self, Config, io_error},
    managed_seats,
    org::seats,
    owner_commands, owner_for_board_quiet,
    participant::Session,
};
use malak::Error;
use malak_core::HandoverFile;
use nix::fcntl::OFlag;
use serde_json::{Value, json};
use std::{io::IsTerminal, path::Path, time::Duration};

pub(in crate::cli) fn pending(explicit: Option<std::path::PathBuf>) -> Result<bool, Error> {
    for board in crate::cli::board_names::discover(&crate::cli::board_list::directory()?, explicit)
    {
        if let Some(roles) = super::migration::read(&board.primary().path)?
            && roles.owner_missing
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in crate::cli) fn upgrade(explicit: Option<std::path::PathBuf>) -> Result<(), Error> {
    for board in crate::cli::board_names::discover(&crate::cli::board_list::directory()?, explicit)
    {
        let config = &board.primary().path;
        if let Some(roles) = super::migration::read(config)?
            && roles.owner_missing
        {
            if roles.top_verified {
                ensure(config)?;
            } else {
                super::migration::report(
                    config,
                    &std::collections::BTreeSet::from(["owner order seat".into()]),
                )?;
            }
        }
    }
    Ok(())
}

pub(in crate::cli) fn setup(config: &Path) -> Result<(), Error> {
    caller_policy::command(
        Some(config.into()),
        Operation::OwnerOrderSeat,
        "owner",
        Scope::OwnerOnly,
    )?;
    ensure(config)
}

pub(super) fn read(
    config: &Path,
) -> Result<
    (
        Session,
        String,
        crate::cli::mailbox::reader::Reader,
        std::sync::Arc<caller_policy::owner_reader::Authority>,
    ),
    Error,
> {
    let authority = caller_policy::owner_reader::Authority::capture(Some(config.into()))?;
    let roster = seats::find(config)?
        .ok_or_else(|| Error::refused("owner orders require an organisation roster"))?;
    let id = roster
        .owner
        .ok_or_else(|| Error::refused("owner order seat is missing; run upgrade"))?
        .id;
    let reader = crate::cli::mailbox::reader::Reader::acquire(config, &authority)?;
    let session = reader.open()?;
    Ok((session, id, reader, authority))
}

pub(in crate::cli) fn refuse_agent(
    config: Option<&Path>,
    seat: &HandoverFile,
) -> Result<(), Error> {
    if let Some(source) = config
        .map(Path::to_owned)
        .or_else(|| crate::cli::caller::source(seat))
        && seats::load(&source)?
            .and_then(|roster| roster.owner)
            .is_some_and(|owner| owner.id == seat.id().as_str())
    {
        return Err(Error::refused(
            "the owner order seat is opened only by interactive, unseated owner order commands",
        ));
    }
    Ok(())
}

pub(in crate::cli) fn refuse_path(config: Option<&Path>, path: &Path) -> Result<(), Error> {
    if path.file_name().is_none_or(|name| name != "owner.seat") {
        return Ok(());
    }
    let mut configs = config.map(Path::to_owned).into_iter().collect::<Vec<_>>();
    configs.extend(
        crate::cli::board_names::list_quiet()?
            .into_iter()
            .map(|entry| entry.path),
    );
    for config in configs {
        if let Some(owner) = seats::load(&config)?.and_then(|roster| roster.owner)
            && (path == owner.seat
                || path
                    .canonicalize()
                    .ok()
                    .is_some_and(|path| owner.seat.canonicalize().ok().as_ref() == Some(&path)))
        {
            return Err(Error::refused(
                "the owner order seat is opened only by interactive, unseated owner order commands",
            ));
        }
    }
    Ok(())
}

/// The caller has already checked the exact owner setup/upgrade action.
pub(in crate::cli) fn ensure(config: &Path) -> Result<(), Error> {
    let settings = Config::read(Some(config.into()))?.board;
    let directory = config::private_directory(&settings.state.join("org"))?;
    let lock = directory
        .open_file("roster.lock", OFlag::O_RDWR | OFlag::O_CREAT)
        .map_err(io_error)?;
    lock.lock().map_err(io_error)?;
    let path = settings.state.join("org/roster.json");
    let Some(mut roster) = managed_seats::read::<Value>(&path)? else {
        return Ok(());
    };
    let pin = crate::cli::board_id::read(config)?;
    if crate::cli::board_id::from_record(&roster, "top_board_id", "top").as_deref()
        != Some(pin.as_str())
    {
        return Err(Error::refused(
            "owner order seat requires the pinned top board",
        ));
    }
    if roster["owner"].is_object() {
        return Ok(());
    }
    let mut change = |client: &mut owner_commands::Client| -> Result<(), Error> {
        let status = owner_commands::status(client, &[])?;
        if status["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|person| person["name"] == "owner" && person["revoked"] == false)
        {
            return Err(Error::refused(
                "an unregistered participant is already named owner; resolve it before owner seat setup",
            ));
        }
        let destination = settings.state.join("owner.seat");
        let grant = crate::cli::grant(&[
            "orders:send,read,get".into(),
            "peers:send,get".into(),
            "lead:get".into(),
            "to/*:get".into(),
        ])?;
        let registry = managed_seats::Registry::for_state(&settings.state)?;
        let (id, file) = client.enrol_with_session(
            "owner",
            &grant,
            destination
                .to_str()
                .ok_or_else(|| Error::refused("owner seat path must be UTF-8"))?,
            None,
            None,
            None,
        )?;
        registry.record(&id, Path::new(&file))?;
        owner_commands::create_channel_quiet(client, "orders")?;
        owner_commands::create_channel_quiet(client, "peers")?;
        roster["owner"] = json!({"id":id.as_str(),"seat":destination});
        managed_seats::write(&path, &roster)
    };
    if crate::cli::board_group::is_running(&settings)? {
        change(&mut owner_for_board_quiet(&settings)?.0)
    } else {
        crate::cli::board::administer(&settings, change)
    }
}

pub(super) fn open(config: &Path) -> Result<(Session, String), Error> {
    open_for(config, Operation::OwnerOrder)
}

pub(in crate::cli) fn open_peer(config: &Path) -> Result<(Session, String), Error> {
    open_for(config, Operation::OwnerPeer)
}

fn open_for(config: &Path, operation: Operation) -> Result<(Session, String), Error> {
    caller_policy::command(Some(config.into()), operation, "owner", Scope::OwnerOnly)?;
    if !std::io::stdin().is_terminal() {
        return Err(Error::refused(format!(
            "{} commands require an interactive terminal",
            operation.policy().0
        )));
    }
    let roster = seats::load(config)?
        .ok_or_else(|| Error::refused("owner orders require the top board's organisation setup"))?;
    let owner = roster
        .owner
        .ok_or_else(|| Error::refused("owner order seat is missing; run upgrade"))?;
    let settings = Config::read(Some(config.into()))?.board;
    if owner.seat != settings.state.join("owner.seat") {
        return Err(Error::refused(
            "owner order seat is outside its private state",
        ));
    }
    let seat = HandoverFile::read(&owner.seat)?;
    settings.check_seat(&owner.seat, &seat)?;
    if seat.id().as_str() != owner.id || seat.id().is_lead() {
        return Err(Error::refused(
            "owner order seat changed participant identity",
        ));
    }
    Ok((
        Session::open_reader(seat, Duration::from_secs(2))?,
        owner.id,
    ))
}
