//! Short daily archives and indexes use ordinary immutable briefs.

use super::{PutArgs, ResultView, model, projection, put};
use crate::cli::{
    config::io_error,
    org::{records, seats::Reader},
    participant,
};
use malak::Error;
use malak_fs::Directory;
use nix::fcntl::OFlag;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use time::{Date, OffsetDateTime, UtcOffset};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::cli) struct Args {
    pub kind: String,
    pub text: String,
    pub date: Option<String>,
}

pub(in crate::cli) fn write(
    config: Option<PathBuf>,
    args: Args,
    id: Option<String>,
) -> Result<ResultView, Error> {
    let reader = Reader::open(config)?;
    if !reader.chief {
        return Err(Error::refused(
            "only the top board's current top lead may write a daily brief",
        ));
    }
    if !["archive", "index"].contains(&args.kind.as_str()) {
        return Err(Error::refused("daily kind must be archive or index"));
    }
    let day = date(args.date.as_deref())?;
    let title = format!("Daily {} {day}", args.kind);
    let roster = reader
        .roster
        .as_ref()
        .ok_or_else(|| Error::refused("no organisation roster"))?;
    let board = crate::cli::config::Config::read(Some(reader.home.clone()))?.board;
    let root = Directory::open(&board.state)
        .and_then(|root| root.child("org".as_ref()))
        .map_err(io_error)?;
    let lock = root
        .open_file("daily.lock", OFlag::O_RDWR | OFlag::O_CREAT)
        .map_err(io_error)?;
    lock.lock().map_err(io_error)?;
    let mut seat = reader.open_board(None)?;
    if let Some(id) = &id {
        // A dropped MCP reply must return its original receipt, even when a
        // later invocation already superseded that brief.
        if let Some(record) = records::retained(&seat.config, &mut seat.session, &["briefs"])?
            .iter()
            .find(|record| record["sender"] == "lead" && record["id"] == *id)
        {
            let value =
                json!({"id":id,"creation":record["creation"],"position":record["position"]});
            return Ok(ResultView {
                text: value.to_string(),
                value,
            });
        }
    }
    let previous = projection(&mut seat)?.into_iter().rev().find(|brief| {
        brief.current()
            && brief.kind.as_deref() == Some(&args.kind)
            && brief.title.as_deref() == Some(&title)
    });
    let body = model::body(
        &title,
        &args.kind,
        &reader.name,
        &args.text,
        previous.as_ref().map(|brief| &brief.link),
    )?;
    if body.len() > roster.daily_brief_bytes {
        return Err(Error::refused(format!(
            "daily brief exceeds daily_brief_bytes={} (default 8192, configurable); keep a short index of links",
            roster.daily_brief_bytes
        )));
    }
    let id = id.or(Some(participant::random_id()?));
    put(
        Some(reader.home),
        PutArgs {
            title,
            kind: args.kind,
            body: args.text,
            replaces: previous.map(|brief| brief.link.position),
        },
        id,
    )
}

fn date(input: Option<&str>) -> Result<String, Error> {
    let Some(input) = input else {
        let now = OffsetDateTime::now_utc();
        return Ok(now
            .to_offset(UtcOffset::local_offset_at(now).unwrap_or(UtcOffset::UTC))
            .date()
            .to_string());
    };
    let invalid = || Error::refused("daily date must be a valid YYYY-MM-DD date");
    if input.len() != 10
        || input.as_bytes()[4] != b'-'
        || input.as_bytes()[7] != b'-'
        || !input
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return Err(invalid());
    }
    let year = input[..4].parse().map_err(|_| invalid())?;
    let month: u8 = input[5..7].parse().map_err(|_| invalid())?;
    let day = input[8..].parse().map_err(|_| invalid())?;
    let date = Date::from_calendar_date(year, month.try_into().map_err(|_| invalid())?, day)
        .map_err(|_| invalid())?;
    Ok(date.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_daily_dates_are_refused() {
        for input in ["2026-02-30", "2026-1-01", "2026-11-27\n", "２０２６-11-27"] {
            assert!(date(Some(input)).is_err());
        }
    }
}
