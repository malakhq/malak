//! Mention resolution is pure and names only the owner-written roster.

use super::super::seats::Roster;
use malak::{Error, ParticipantId};
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Leads = BTreeMap<String, ParticipantId>;

pub(super) fn leads(roster: &Roster) -> Result<Leads, Error> {
    let mut leads = Leads::new();
    for (name, lead) in &roster.leads {
        if !lead.active {
            continue;
        }
        if name == "all" {
            return Err(Error::refused("all is reserved for peer broadcasts"));
        }
        let seat = roster
            .seats
            .get(&format!("lead:{name}"))
            .into_iter()
            .flatten()
            .find(|seat| seat.top && seat.board_id == roster.top_board_id)
            .ok_or_else(|| {
                Error::refused(format!("lead {name} has no top-board seat; run org reseat"))
            })?;
        leads.insert(name.clone(), seat.id.parse()?);
    }
    if let Some(chief) = &roster.top_lead
        && let Some(name) = chief["name"].as_str()
    {
        if name == "all" {
            return Err(Error::refused("all is reserved for peer broadcasts"));
        }
        if leads
            .insert(name.to_owned(), ParticipantId::lead())
            .is_some()
        {
            return Err(Error::refused(format!(
                "peer label {name} is ambiguous on the roster"
            )));
        }
    }
    Ok(leads)
}

#[derive(Debug, PartialEq)]
pub(super) struct Mentions {
    pub all: bool,
    pub names: BTreeSet<String>,
}

pub(super) fn resolve(text: &str, leads: &Leads) -> Result<Mentions, Error> {
    let mut result = Mentions {
        all: false,
        names: BTreeSet::new(),
    };
    let mut through = 0;
    for (offset, _) in text.match_indices('@') {
        if offset < through {
            continue;
        }
        // An address inside a word (including an email address) is not a mention.
        if !(through != 0 && offset == through)
            && text[..offset]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '@'))
        {
            continue;
        }
        let suffix = &text[offset + 1..];
        let matched = leads
            .keys()
            .map(String::as_str)
            .chain(std::iter::once("all"))
            .filter(|name| {
                suffix.strip_prefix(name).is_some_and(|rest| {
                    rest.chars()
                        .next()
                        .is_none_or(|c| c.is_whitespace() || !c.is_alphanumeric())
                })
            })
            .max_by_key(|name| name.len());
        let Some(name) = matched else {
            let unknown = suffix
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(|c: char| c.is_ascii_punctuation() && c != '-' && c != '_');
            if unknown.is_empty() {
                continue;
            }
            return Err(Error::refused(format!("unknown peer mention @{unknown}")));
        };
        through = offset + 1 + name.len();
        if name == "all" {
            result.all = true;
        } else if leads.contains_key(name) {
            result.names.insert(name.to_owned());
        }
    }
    if result.all {
        result.names.extend(leads.keys().cloned());
    }
    Ok(result)
}

pub(super) fn label<'a>(leads: &'a Leads, id: &str) -> Option<&'a str> {
    leads
        .iter()
        .find(|(_, participant)| participant.as_str() == id)
        .map(|(name, _)| name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn roster() -> Leads {
        [
            ("first".into(), ParticipantId::lead()),
            (
                "second".into(),
                "0123456789abcdef0123456789abcdef".parse().unwrap(),
            ),
        ]
        .into()
    }
    #[test]
    fn repeated_mentions_resolve_once() {
        assert_eq!(
            resolve("@first and (@first).", &roster())
                .unwrap()
                .names
                .len(),
            1
        );
    }
    #[test]
    fn unknown_mentions_name_the_unknown_label() {
        assert!(
            resolve("@unknown", &roster())
                .unwrap_err()
                .to_string()
                .contains("@unknown")
        );
    }
    #[test]
    fn a_broadcast_resolves_every_lead_once() {
        assert_eq!(resolve("@all @first", &roster()).unwrap().names.len(), 2);
    }
    #[test]
    fn email_addresses_do_not_address_peers() {
        assert!(
            resolve(concat!("person", "@", "example.com"), &roster())
                .unwrap()
                .names
                .is_empty()
        );
    }

    #[test]
    fn dotted_roster_labels_are_matched_in_full() {
        let leads = [("my.board".into(), ParticipantId::lead())].into();
        assert!(
            resolve("@my.board, please check.", &leads)
                .unwrap()
                .names
                .contains("my.board")
        );
    }

    #[test]
    fn roster_labels_with_spaces_are_matched_in_full() {
        let leads = [("design team".into(), ParticipantId::lead())].into();
        assert!(
            resolve("@design team: please check.", &leads)
                .unwrap()
                .names
                .contains("design team")
        );
    }

    #[test]
    fn the_longest_label_wins_over_its_shorter_prefix() {
        let leads = [
            ("design".into(), ParticipantId::lead()),
            ("design team".into(), ParticipantId::lead()),
        ]
        .into();
        let result = resolve("@design team.", &leads).unwrap();
        assert_eq!(
            result.names.into_iter().collect::<Vec<_>>(),
            vec!["design team"]
        );
    }

    #[test]
    fn a_label_prefix_without_a_boundary_is_not_a_match() {
        assert!(resolve("@firstly", &roster()).is_err());
    }

    #[test]
    fn adjacent_mentions_use_the_at_sign_as_a_boundary() {
        assert_eq!(resolve("@first@second", &roster()).unwrap().names.len(), 2);
    }
}
