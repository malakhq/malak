//! The owner's own reading leases and exact, once-confirmed rail cuts.
use super::*;
use crate::cli::{
    mailbox::reader::Reader,
    org::{self, lifecycle::state},
    participant::Session,
};
use std::process::{Command, Stdio};

struct Cut {
    action: actions::Action,
    history: state::State,
    links: Vec<(String, Value)>,
}

pub(in crate::cli) fn run(config: PathBuf, all: bool) -> Result<(), Error> {
    let config = std::path::absolute(config).map_err(io_error)?;
    let caller = capture(&config, None, std::env::args().collect())?;
    let request = Request {
        effect: Effect::Changes,
        config: config.clone(),
        operation: "org trim".into(),
        participant: "rail".into(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: board_names::name(&crate::cli::board_group::Entry::read(config.clone())),
        prompt: None,
        audit_root: None,
    };
    let preflight = decision(&caller, &request).and_then(|authority| {
        if authority == "owner terminal" && !std::io::stdin().is_terminal() {
            Err(Error::refused(
                "org trim requires typed confirmation at an interactive terminal",
            ))
        } else {
            Ok(authority)
        }
    });
    if let Err(error) = &preflight {
        audit(&request, &caller.snapshot, false, &error.to_string())?;
    }
    let owner = preflight? == "owner terminal";
    let _cleanup = super::account::Cleanup(Some(config.clone()));
    audit(
        &request,
        &caller.snapshot,
        true,
        "authorised read-only retention planning",
    )?;
    let roster = org::seats::find(&config)?
        .ok_or_else(|| Error::refused("no organisation roster for this board"))?;
    let mut configs = vec![config.clone()];
    if owner && all {
        configs = vec![org::seats::config_for(
            roster
                .top_board_id
                .as_deref()
                .ok_or_else(|| Error::refused("organisation has no top board pin"))?,
            &roster.top,
        )?];
        for lead in roster.leads.values().filter(|lead| lead.active) {
            configs.push(org::seats::config_for(
                lead.board_id
                    .as_deref()
                    .ok_or_else(|| Error::refused("organisation lead has no board pin"))?,
                &lead.config,
            )?);
        }
    }
    configs.sort();
    configs.dedup();
    let authority = if owner {
        Some(super::owner_reader::Authority::capture(Some(
            config.clone(),
        ))?)
    } else {
        None
    };
    let mut leases = Vec::new();
    if let Some(authority) = &authority {
        for target in &configs {
            leases.push(Reader::acquire(target, authority)?);
        }
    }
    let cutoff = crate::cli::output::now_ms()
        .saturating_sub(roster.rail_age_days.saturating_mul(86_400_000));
    let mut cuts = Vec::new();
    for (index, target) in configs.iter().enumerate() {
        let mut session = if owner {
            leases[index].open()?
        } else {
            Session::open(Some(target.clone()))?
        };
        if let Some(cut) = plan(target, &mut session, cutoff)? {
            cuts.push(cut);
        }
        super::account::record(target, "org trim inspect", "rail", &caller.snapshot, Ok(()))?;
    }
    for cut in &cuts {
        eprintln!(
            "Trim rail on {} in creation {} before position {}",
            cut.action.config.display(),
            cut.action.parameters["creation"],
            cut.action.parameters["position"]
        );
    }
    if cuts.is_empty() {
        eprintln!("No rail messages are old enough to trim.");
    }
    check(&caller, &request)?;
    let permits = actions::issue(
        &caller,
        &request,
        &cuts
            .iter()
            .map(|cut| cut.action.clone())
            .collect::<Vec<_>>(),
    )?;
    for (index, mut cut) in cuts.into_iter().enumerate() {
        for (event, link) in &cut.links {
            cut.history.remember(event, link);
        }
        cut.history.save()?;
        let before = cut.action.parameters["position"]
            .as_u64()
            .unwrap()
            .to_string();
        let creation = cut.action.parameters["creation"].as_str().unwrap();
        let status = Command::new(std::env::current_exe().map_err(io_error)?)
            .arg("--config")
            .arg(&cut.action.config)
            .args(["trim", "--creation", creation, "rail", &before])
            .env("MALAK_CALLER_ACTION", &permits[&format!("action:{index}")])
            .stdin(Stdio::null())
            .status()
            .map_err(io_error)?;
        if !status.success() {
            return Err(Error::unavailable("the confirmed rail trim failed"));
        }
    }
    drop(leases);
    Ok(())
}

fn plan(config: &Path, session: &mut Session, cutoff: u64) -> Result<Option<Cut>, Error> {
    let status = owner_commands::status(&mut owner(Some(config.to_owned()))?, &[])?;
    let Some(channel) = status["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["name"] == "rail")
    else {
        return Ok(None);
    };
    let floor = channel["floor"]
        .as_u64()
        .ok_or_else(|| Error::unavailable("rail has no floor"))?;
    let head = channel["head"]
        .as_u64()
        .ok_or_else(|| Error::unavailable("rail has no head"))?;
    let creation = channel["creation"]
        .as_str()
        .ok_or_else(|| Error::unavailable("rail has no creation"))?;
    let mut before = floor;
    let mut records = Vec::new();
    for position in floor..head {
        let Some(record) = org::records::at_creation(session, "rail", creation, position)? else {
            continue;
        };
        if org::typed::at_ms(&record) >= cutoff {
            break;
        }
        before = position + 1;
        records.push(record);
    }
    if before == floor {
        return Ok(None);
    }
    let board = org::seats::home_label(config)?.0;
    let links = org::rail::project(&board, &records, |link| {
        if link[0] != board {
            return None;
        }
        org::records::at_creation(
            session,
            link[1].as_str()?,
            link[2].as_str()?,
            link[3].as_u64()?,
        )
        .ok()
        .flatten()
    })
    .into_iter()
    .filter(|event| {
        event["type"] == "rail" && matches!(event["event"].as_str(), Some("started" | "finished"))
    })
    .map(|event| {
        (
            event["event"].as_str().unwrap().to_owned(),
            event["link"].clone(),
        )
    })
    .collect();
    let history = match state::State::open(&Config::read(Some(config.into()))?.board.state, floor)?
    {
        state::Open::Ready(state) => state,
        state::Open::Busy => {
            return Err(Error::refused(
                "rail publication history is busy; retry org trim",
            ));
        }
        state::Open::Paused(reason) => {
            return Err(Error::refused(format!(
                "restore rail publication history before org trim: {reason}"
            )));
        }
    };
    Ok(Some(Cut {
        action: actions::Action {
            config: config.into(),
            operation: "trim".into(),
            participant: "rail".into(),
            parameters: json!({"creation":creation,"position":before}),
        },
        history,
        links,
    }))
}
