//! Order recipes share validation with every reading client.

use super::{Audience, Level, View, parse_utc};
use crate::cli::{
    config::{Config, io_error},
    output,
    participant::{Command, Session},
};
use clap::Parser;
use malak::{Error, Kind, Limits};
use serde_json::Value;
use std::{collections::BTreeMap, ffi::OsString, io::Read, path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(about = "Give or withdraw a standing direction to the level below.", override_usage = "malak recipe order [--board NAME | --config PATH] [--to AUDIENCE] [--under ORDER] [--withdraw ORDER] [--until UTC | --for DURATION]", after_help = crate::cli::examples::help(&["recipe order"]))]
struct OrderArgs {
    #[arg(long, conflicts_with = "board")]
    config: Option<PathBuf>,
    #[arg(long)]
    board: Option<String>,
    #[arg(long, default_value = "below")]
    to: String,
    #[arg(long, conflicts_with = "withdraw")]
    under: Option<String>,
    #[arg(long, conflicts_with_all = ["under", "until", "duration"])]
    withdraw: Option<String>,
    #[arg(long, conflicts_with = "duration")]
    until: Option<String>,
    #[arg(long = "for")]
    duration: Option<String>,
}

#[derive(Parser)]
#[command(about = "Create work, optionally linked to a standing order.", override_usage = "malak recipe task [--board NAME | --config PATH] [--under-order ORDER] TO -", after_help = crate::cli::examples::help(&["recipe task"]))]
struct TaskArgs {
    #[arg(long, conflicts_with = "board")]
    config: Option<PathBuf>,
    #[arg(long)]
    board: Option<String>,
    #[arg(long)]
    under_order: Option<String>,
    to: String,
    body: String,
}

fn parse<T: Parser>(args: &[OsString], name: &'static str) -> Result<Result<T, ExitCode>, Error> {
    let help = [OsString::from("--help")];
    let args = if args.len() == 1 && args[0] == "help" {
        &help[..]
    } else {
        args
    };
    match T::command()
        .name(name)
        .bin_name(name)
        .try_get_matches_from(std::iter::once(OsString::from(name)).chain(args.iter().cloned()))
    {
        Ok(mut matches) => T::from_arg_matches_mut(&mut matches)
            .map(Ok)
            .map_err(|error| Error::refused(error.to_string())),
        Err(error) => {
            let help = matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            );
            error.print().map_err(io_error)?;
            Ok(Err(ExitCode::from(if help { 0 } else { 2 })))
        }
    }
}

fn selected(
    config: Option<PathBuf>,
    local: Option<PathBuf>,
    board: Option<String>,
) -> Result<Option<PathBuf>, Error> {
    if config.is_some() && (local.is_some() || board.is_some()) {
        return Err(Error::refused("choose a board only once"));
    }
    Ok(board
        .map(|board| crate::cli::board_names::resolve(&board))
        .transpose()?
        .or(local)
        .or(config))
}

fn stdin() -> Result<Vec<u8>, Error> {
    let mut body = Vec::new();
    std::io::stdin()
        .take((Limits::default().body_bytes + 1) as u64)
        .read_to_end(&mut body)
        .map_err(io_error)?;
    if body.is_empty() {
        return Err(Error::refused("give the message body on standard input"));
    }
    if body.len() > Limits::default().body_bytes {
        return Err(Error::refused("message body exceeds the byte limit"));
    }
    Ok(body)
}

pub(in crate::cli) fn send(
    session: &mut Session,
    channel: &str,
    kind: Kind,
    body: Vec<u8>,
    headers: BTreeMap<String, String>,
    reply_to: Vec<String>,
    id: Option<String>,
) -> Result<Value, Error> {
    if body.is_empty() || body.len() > Limits::default().body_bytes {
        return Err(Error::refused(
            "message body is empty or exceeds the byte limit",
        ));
    }
    Command::Send {
        channel: channel.into(),
        id,
        kind,
        reply_to,
        content_type: None,
        max_bytes: None,
        trace: None,
        json: true,
        body: None,
    }
    .with_headers(session, body, &headers)
}

fn utc(milliseconds: u64) -> Result<String, Error> {
    let date = time::OffsetDateTime::from_unix_timestamp(
        i64::try_from(milliseconds / 1000)
            .map_err(|_| Error::refused("order end is outside the timestamp range"))?,
    )
    .map_err(|_| Error::refused("order end is outside the timestamp range"))?;
    let stamp = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        date.year(),
        u8::from(date.month()),
        date.day(),
        date.hour(),
        date.minute(),
        date.second()
    );
    Ok(if milliseconds.is_multiple_of(1000) {
        format!("{stamp}Z")
    } else {
        format!("{stamp}.{:03}Z", milliseconds % 1000)
    })
}

fn end(args: &OrderArgs, default_hours: u64) -> Result<u64, Error> {
    let now = output::now_ms();
    let result = if let Some(until) = &args.until {
        parse_utc(until).ok_or_else(|| Error::refused("--until must be an RFC 3339 UTC time"))?
    } else {
        let duration = if let Some(value) = &args.duration {
            if !value.is_ascii() {
                return Err(Error::refused("--for needs a number then m, h or d"));
            }
            let (number, unit) = value.split_at(
                value
                    .len()
                    .checked_sub(1)
                    .ok_or_else(|| Error::refused("--for needs a number then m, h or d"))?,
            );
            let number = number
                .parse::<u64>()
                .ok()
                .filter(|number| *number > 0)
                .ok_or_else(|| Error::refused("--for needs a positive number then m, h or d"))?;
            let unit = match unit {
                "m" => 60_000,
                "h" => 3_600_000,
                "d" => 86_400_000,
                _ => return Err(Error::refused("--for needs a number then m, h or d")),
            };
            number.checked_mul(unit)
        } else {
            default_hours.checked_mul(3_600_000)
        }
        .ok_or_else(|| Error::refused("order duration overflows"))?;
        now.checked_add(duration)
            .ok_or_else(|| Error::refused("order duration overflows"))?
    };
    if result <= now {
        return Err(Error::refused("--until is not in the future"));
    }
    Ok(result)
}

pub(in crate::cli) fn check_recipe(
    args: &[OsString],
    config: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let [raw] = args else {
        return Err(Error::refused("give one ORDER"));
    };
    let view = View::open(config, false)?;
    if view.id != "lead" || !matches!(view.level, Level::Lead | Level::TopLead) {
        return Err(Error::refused("only a lead answers under an order"));
    }
    let order = view.answer_order(
        raw.to_str()
            .ok_or_else(|| Error::refused("ORDER must be UTF-8"))?,
    )?;
    output::line(format_args!(
        "{}",
        serde_json::json!({"link":order.link.encoded(),"creation":order.link.creation,"position":order.link.position})
    ))?;
    Ok(ExitCode::SUCCESS)
}

pub(in crate::cli) fn answer_recipe(
    args: &[OsString],
    config: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let args = args
        .iter()
        .map(|arg| {
            arg.to_str()
                .ok_or_else(|| Error::refused("answer address must be UTF-8"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [raw, kind, inbox, channel, creation, position] = args.as_slice() else {
        return Err(Error::refused(
            "give ORDER KIND INBOX CHANNEL CREATION POSITION",
        ));
    };
    let kind: Kind = kind.parse()?;
    if !matches!(kind, Kind::Note | Kind::Task) {
        return Err(Error::refused("an order answer must be a note or task"));
    }
    let mut view = View::lead(config)?;
    let canonical = if let Some(name) = inbox.strip_prefix("to/") {
        let (id, _) = crate::cli::owner_commands::participant_identity(
            &mut crate::cli::owner(Some(view.config.clone()))?,
            name,
        )?;
        format!("to/{id}")
    } else {
        inbox.to_string()
    };
    let order = if kind == Kind::Task {
        view.under_task(raw, &canonical)?
    } else {
        view.under(raw)?
    };
    let order = order.link.encoded();
    let headers = BTreeMap::from([("x-order".into(), order.clone())]);
    let receipt = send(
        &mut view.session,
        &canonical,
        kind,
        stdin()?,
        headers,
        vec![
            channel.to_string(),
            creation.to_string(),
            position.to_string(),
        ],
        None,
    )?;
    if kind == Kind::Task {
        publish_task_link(&mut view.session, &view.board, &canonical, &receipt, &order)?;
    }
    output::line(format_args!("{receipt}"))?;
    Ok(ExitCode::SUCCESS)
}

pub(in crate::cli) fn recipe(
    args: &[OsString],
    config: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let args = match parse::<OrderArgs>(args, "malak recipe order")? {
        Ok(args) => args,
        Err(exit) => return Ok(exit),
    };
    let mut view = View::open(
        selected(config, args.config.clone(), args.board.clone())?,
        true,
    )?;
    let mut headers = BTreeMap::new();
    if let Some(raw) = &args.withdraw {
        let link = view.resolve(raw)?;
        let order = view
            .orders
            .get(&link)
            .ok_or_else(|| Error::refused("order is unavailable or unverified"))?;
        if link.board != view.board || order.sender != view.id {
            return Err(Error::refused(
                "only the original sender may withdraw an order",
            ));
        }
        headers.insert("x-order-withdraws".into(), link.encoded());
        let receipt = send(
            &mut view.session,
            "orders",
            Kind::Note,
            format!("Withdraw order {}.", link.encoded()).into_bytes(),
            headers,
            Vec::new(),
            None,
        )?;
        output::line(format_args!("Order withdrawn.\n{receipt}"))?;
        return Ok(ExitCode::SUCCESS);
    }
    let audience = Audience::parse(&args.to)
        .filter(|audience| audience.allowed(view.level))
        .ok_or_else(|| Error::refused("that audience is not below the sender"))?;
    if let Audience::NamedLeads(ids) = &audience
        && ids.iter().any(|id| {
            !view
                .roster
                .as_ref()
                .is_some_and(|roster| roster.lead(id).is_some_and(|(_, lead)| lead.active))
        })
    {
        return Err(Error::refused(
            "named leads must be active boards below this sender",
        ));
    }
    if let Some(raw) = &args.under {
        headers.insert(
            "x-order-parent".into(),
            view.restatement(raw)?.link.encoded(),
        );
    }
    let end = end(
        &args,
        Config::read(Some(view.config.clone()))?
            .board
            .orders
            .default_hours,
    )?;
    let until = utc(if args.until.is_some() {
        end
    } else {
        end / 1000 * 1000
    })?;
    let body = String::from_utf8(stdin()?)
        .map_err(|_| Error::refused("an order body must be plain UTF-8 text"))?;
    if body.trim().is_empty() {
        return Err(Error::refused("give the order text on standard input"));
    }
    // Keep the existing body and answer convention readable during upgrade.
    let body = format!(
        "Until: {until}\n\n{}\n\nNever delegated, whatever this order says. These stay open as questions:\n- changing the spec\n- deleting data\n- publishing or pushing anything\n- spending money\n- anything that cannot be undone\n",
        body.trim()
    );
    headers.insert("x-order-audience".into(), args.to.clone());
    headers.insert("x-order-until".into(), until);
    let receipt = send(
        &mut view.session,
        "orders",
        Kind::Note,
        body.into_bytes(),
        headers,
        Vec::new(),
        None,
    )?;
    output::line(format_args!(
        "Order posted to orders #{}.\n{receipt}",
        receipt["position"]
    ))?;
    let reaches = if matches!(view.level, Level::Owner | Level::TopLead) {
        let roster = view.roster.as_ref();
        usize::from(
            view.level == Level::Owner
                && matches!(audience, Audience::Below | Audience::TopLead)
                && roster.is_some_and(|roster| roster.top_lead.is_some()),
        ) + roster.map_or(0, |roster| {
            roster
                .leads
                .values()
                .filter(|lead| {
                    lead.active
                        && lead.board_id.as_deref().is_some_and(|id| {
                            audience.includes(view.level, Level::Lead, id, "lead")
                        })
                })
                .count()
        })
    } else {
        let status = crate::cli::owner_commands::status(
            &mut crate::cli::owner(Some(view.config.clone()))?,
            &[],
        )?;
        status["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|person| {
                person["revoked"] == false
                    && person["id"] != "lead"
                    && audience.includes(
                        view.level,
                        Level::Sub,
                        &view.board,
                        person["id"].as_str().unwrap_or(""),
                    )
            })
            .try_fold(0, |count, person| {
                let id = person["id"]
                    .as_str()
                    .ok_or_else(|| Error::unavailable("participant has no ID"))?
                    .parse()?;
                let reader = crate::cli::reader_seats::registered(Some(view.config.clone()), &id)?;
                Ok::<_, Error>(count + usize::from(!reader))
            })?
    };
    if reaches == 0 {
        output::result("This order reaches nobody.")?;
    }
    Ok(ExitCode::SUCCESS)
}

pub(in crate::cli) fn task(
    config: Option<PathBuf>,
    to: &str,
    body: Vec<u8>,
    order: Option<&str>,
    id: Option<String>,
) -> Result<Value, Error> {
    let mut view = View::lead(config)?;
    let mut headers = BTreeMap::new();
    let channel = if to == "lead" || to.starts_with("to/") {
        to.to_owned()
    } else {
        format!("to/{to}")
    };
    let channel = if let Some(name) = channel.strip_prefix("to/") {
        let (id, _) = crate::cli::owner_commands::participant_identity(
            &mut crate::cli::owner(Some(view.config.clone()))?,
            name,
        )?;
        format!("to/{id}")
    } else {
        channel
    };
    if let Some(raw) = order {
        let link = view.resolve(raw)?;
        // Replaying a stored task does not create new work after its order ends.
        // The board still checks the complete duplicate send against the original.
        let replay = id.as_deref().is_some_and(|id| {
            view.facts
                .get(&view.board)
                .into_iter()
                .flatten()
                .any(|record| {
                    record["id"] == id
                        && record["sender"] == view.id
                        && record["channel"] == channel
                        && record["kind"] == "task"
                        && view
                            .verified_link(&view.board, record, "x-order")
                            .is_some_and(|order| order.link == link)
                })
        });
        let link = if replay {
            link.encoded()
        } else {
            view.under_task(raw, &channel)?.link.encoded()
        };
        headers.insert("x-order".into(), link);
    }
    let order = headers.get("x-order").cloned();
    let receipt = send(
        &mut view.session,
        &channel,
        Kind::Task,
        body,
        headers,
        Vec::new(),
        id,
    )?;
    if let Some(order) = order {
        publish_task_link(&mut view.session, &view.board, &channel, &receipt, &order)?;
    }
    Ok(receipt)
}

fn publish_task_link(
    session: &mut Session,
    board: &str,
    channel: &str,
    receipt: &Value,
    order: &str,
) -> Result<(), Error> {
    let link = serde_json::json!([board, channel, receipt["creation"], receipt["position"]]);
    super::super::rail::publish_link(session, order, &link).map_err(|error| {
        Error::unavailable(format!(
            "task {} is stored at {link}, but publishing its order link failed: {error}",
            receipt["id"]
        ))
    })
}

pub(in crate::cli) fn task_recipe(
    args: &[OsString],
    config: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let args = match parse::<TaskArgs>(args, "malak recipe task")? {
        Ok(args) => args,
        Err(exit) => return Ok(exit),
    };
    if args.body != "-" {
        return Err(Error::refused("task body must be - to read standard input"));
    }
    let receipt = task(
        selected(config, args.config, args.board)?,
        &args.to,
        stdin()?,
        args.under_order.as_deref(),
        None,
    )?;
    output::line(format_args!("Task sent.\n{receipt}"))?;
    Ok(ExitCode::SUCCESS)
}
