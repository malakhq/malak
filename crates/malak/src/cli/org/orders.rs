//! Orders are proven notes addressed down the organisation, separate from tasks.

use crate::cli::board_id;
use malak::{CreationId, ParticipantId};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use time::{Date, Month, PrimitiveDateTime, Time};

mod migration;
pub(in crate::cli) mod owner;
mod reader;
#[cfg(test)]
mod records_tests;
pub(in crate::cli) mod upgrade;
pub(in crate::cli) mod watch;
mod write;
pub(in crate::cli) use reader::{Index, View, list, list_view, trace, trace_ancestry};
pub(in crate::cli) use write::{answer_recipe, check_recipe, recipe, task, task_recipe};

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::cli) struct Options {
    pub default_hours: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self { default_hours: 8 }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::cli) enum Audience {
    Below,
    TopLead,
    Leads,
    NamedLeads(Vec<String>),
    Subs,
    NamedSubs(Vec<String>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::cli) enum Level {
    Owner,
    TopLead,
    Lead,
    Sub,
}

impl Audience {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "below" => Self::Below,
            "top-lead" => Self::TopLead,
            "leads" => Self::Leads,
            "subs" => Self::Subs,
            _ => {
                let (kind, ids) = value.split_once(':')?;
                let ids: Vec<_> = ids.split(',').map(str::to_owned).collect();
                match kind {
                    "leads" if ids.iter().all(|id| board_id::valid(id)) => Self::NamedLeads(ids),
                    "subs"
                        if ids.iter().all(|id| {
                            id.parse::<ParticipantId>().is_ok_and(|id| !id.is_lead())
                        }) =>
                    {
                        Self::NamedSubs(ids)
                    }
                    _ => return None,
                }
            }
        })
    }

    pub fn allowed(&self, sender: Level) -> bool {
        match sender {
            Level::Owner => matches!(
                self,
                Self::Below | Self::TopLead | Self::Leads | Self::NamedLeads(_)
            ),
            Level::TopLead => matches!(self, Self::Below | Self::Leads | Self::NamedLeads(_)),
            Level::Lead => matches!(self, Self::Below | Self::Subs | Self::NamedSubs(_)),
            Level::Sub => false,
        }
    }

    pub fn includes(&self, sender: Level, receiver: Level, board: &str, participant: &str) -> bool {
        if !self.allowed(sender) {
            return false;
        }
        match self {
            Self::Below => matches!(
                (sender, receiver),
                (Level::Owner, Level::TopLead | Level::Lead)
                    | (Level::TopLead, Level::Lead)
                    | (Level::Lead, Level::Sub)
            ),
            Self::TopLead => receiver == Level::TopLead,
            Self::Leads => receiver == Level::Lead,
            Self::NamedLeads(ids) => receiver == Level::Lead && ids.iter().any(|id| id == board),
            Self::Subs => receiver == Level::Sub,
            Self::NamedSubs(ids) => {
                receiver == Level::Sub && ids.iter().any(|id| id == participant)
            }
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::cli) struct Link {
    pub board: String,
    pub creation: String,
    pub position: u64,
}

impl Link {
    pub fn parse(value: &str) -> Option<Self> {
        let mut parts = value.split(':');
        let board = parts.next()?;
        let creation = parts.next()?;
        let position = parts.next()?.parse().ok()?;
        if parts.next().is_some()
            || !board_id::valid(board)
            || creation.parse::<CreationId>().is_err()
            || position == 0
        {
            return None;
        }
        Some(Self {
            board: board.into(),
            creation: creation.into(),
            position,
        })
    }

    pub fn of(board: &str, record: &Value) -> Option<Self> {
        Self::parse(&format!(
            "{board}:{}:{}",
            record["creation"].as_str()?,
            record["position"].as_u64()?
        ))
    }

    pub fn encoded(&self) -> String {
        format!("{}:{}:{}", self.board, self.creation, self.position)
    }
}

pub(in crate::cli) struct Order {
    pub link: Link,
    pub sender: String,
    pub level: Level,
    pub audience: Audience,
    pub audience_text: String,
    pub until: u64,
    pub parent: Option<Link>,
    pub withdrawn: Option<u64>,
    pub text: String,
    pub at: u64,
    pub legacy: bool,
}

impl Order {
    pub fn parse(board: &str, level: Level, record: &Value) -> Option<Self> {
        if record["grade"] != "proven" || record["kind"] != "note" || record["channel"] != "orders"
        {
            return None;
        }
        let headers = &record["headers"];
        let audience_text = headers["x-order-audience"].as_str()?;
        let audience = Audience::parse(audience_text)?;
        if !audience.allowed(level) {
            return None;
        }
        let parent = match headers.get("x-order-parent") {
            Some(value) => Some(Link::parse(value.as_str()?)?),
            None => None,
        };
        Some(Self {
            link: Link::of(board, record)?,
            sender: record["sender"].as_str()?.into(),
            level,
            audience,
            audience_text: audience_text.into(),
            until: parse_utc(headers["x-order-until"].as_str()?)?,
            parent,
            withdrawn: None,
            text: super::typed::text(record),
            at: super::typed::at_ms(record),
            legacy: false,
        })
    }

    pub fn legacy(board: &str, record: &Value, hours: u64) -> Option<Self> {
        if record["grade"] != "proven"
            || record["sender"] != "lead"
            || record["kind"] != "note"
            || record["channel"] != "orders"
            || record["headers"]
                .as_object()
                .is_some_and(|headers| headers.keys().any(|name| name.starts_with("x-order")))
        {
            return None;
        }
        let text = super::typed::text(record);
        let at = super::typed::at_ms(record);
        let until = text
            .lines()
            .find_map(|line| line.strip_prefix("Until: "))
            .and_then(|value| parse_utc(value.trim()))
            .unwrap_or_else(|| at.saturating_add(hours.saturating_mul(3_600_000)));
        Some(Self {
            link: Link::of(board, record)?,
            sender: "lead".into(),
            level: Level::Lead,
            audience: Audience::Below,
            audience_text: "below".into(),
            until,
            parent: None,
            withdrawn: None,
            text,
            at,
            legacy: true,
        })
    }

    pub fn receives(&self, level: Level, board: &str, participant: &str) -> bool {
        if (self.level == Level::Lead && level == Level::Sub
            || self.level == Level::Owner && level == Level::TopLead)
            && board != self.link.board
        {
            return false;
        }
        self.audience
            .includes(self.level, level, board, participant)
    }

    pub fn end(&self) -> u64 {
        self.withdrawn.map_or(self.until, |at| at.min(self.until))
    }

    pub fn state(&self, now: u64) -> &'static str {
        if now < self.end() {
            "in force"
        } else if self.withdrawn.is_some_and(|at| at <= self.until) {
            "withdrawn"
        } else {
            "ended"
        }
    }
}

pub(in crate::cli) fn withdrawals(
    orders: &mut BTreeMap<Link, Order>,
    board: &str,
    records: &[Value],
) {
    for record in records {
        if record["grade"] != "proven" || record["kind"] != "note" || record["channel"] != "orders"
        {
            continue;
        }
        let Some(link) = record["headers"]["x-order-withdraws"]
            .as_str()
            .and_then(Link::parse)
        else {
            continue;
        };
        if link.board != board || record["creation"] != link.creation {
            continue;
        }
        if let Some(order) = orders.get_mut(&link)
            && record["sender"] == order.sender
            && record["position"]
                .as_u64()
                .is_some_and(|position| position > link.position)
        {
            let at = super::typed::at_ms(record);
            order.withdrawn = Some(order.withdrawn.map_or(at, |previous| previous.min(at)));
        }
    }
}

/// RFC 3339 UTC, including fractional seconds and the explicit UTC offset.
pub(in crate::cli) fn parse_utc(value: &str) -> Option<u64> {
    let value = value
        .strip_suffix('Z')
        .or_else(|| value.strip_suffix("+00:00"))?;
    let (date_time, fraction) = value
        .split_once('.')
        .map_or((value, None), |(a, b)| (a, Some(b)));
    if date_time.len() != 19 || !date_time.is_ascii() {
        return None;
    }
    if [4, 7, 10, 13, 16]
        .iter()
        .zip(['-', '-', 'T', ':', ':'])
        .any(|(at, expected)| date_time.as_bytes()[*at] != expected as u8)
    {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| date_time.get(range)?.parse::<u32>().ok();
    let date = Date::from_calendar_date(
        i32::try_from(digits(0..4)?).ok()?,
        Month::try_from(u8::try_from(digits(5..7)?).ok()?).ok()?,
        u8::try_from(digits(8..10)?).ok()?,
    )
    .ok()?;
    let time = Time::from_hms(
        u8::try_from(digits(11..13)?).ok()?,
        u8::try_from(digits(14..16)?).ok()?,
        u8::try_from(digits(17..19)?).ok()?,
    )
    .ok()?;
    let milliseconds = if let Some(fraction) = fraction {
        if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        format!("{fraction:0<3}").get(..3)?.parse::<u64>().ok()?
    } else {
        0
    };
    u64::try_from(
        PrimitiveDateTime::new(date, time)
            .assume_utc()
            .unix_timestamp(),
    )
    .ok()?
    .checked_mul(1000)?
    .checked_add(milliseconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_sender_can_order_only_the_level_below() {
        for (audience, owner, top, lead) in [
            ("below", true, true, true),
            ("top-lead", true, false, false),
            ("leads", true, true, false),
            ("subs", false, false, true),
        ] {
            let audience = Audience::parse(audience).unwrap();
            assert_eq!(audience.allowed(Level::Owner), owner);
            assert_eq!(audience.allowed(Level::TopLead), top);
            assert_eq!(audience.allowed(Level::Lead), lead);
            assert!(!audience.allowed(Level::Sub));
        }
    }

    #[test]
    fn named_leads_match_board_ids_not_display_names() {
        let id = "a".repeat(64);
        let audience = Audience::parse(&format!("leads:{id}")).unwrap();
        assert!(audience.includes(Level::Owner, Level::Lead, &id, "lead"));
        assert!(!audience.includes(Level::Owner, Level::Lead, "build", "lead"));
    }

    #[test]
    fn named_subs_match_only_their_participant_id() {
        let id = "a".repeat(32);
        let audience = Audience::parse(&format!("subs:{id}")).unwrap();
        assert!(audience.includes(Level::Lead, Level::Sub, "", &id));
        assert!(!audience.includes(Level::Lead, Level::Sub, "", &"b".repeat(32)));
    }

    #[test]
    fn utc_fractional_seconds_are_kept_to_milliseconds() {
        assert_eq!(parse_utc("1970-01-02T00:00:00.123456Z"), Some(86_400_123));
        assert_eq!(parse_utc("1970-01-02T00:00:00+00:00"), Some(86_400_000));
        assert_eq!(parse_utc("1970-02-30T00:00:00Z"), None);
        assert_eq!(parse_utc("1970-01-02T00:00:00+01:00"), None);
    }
}
