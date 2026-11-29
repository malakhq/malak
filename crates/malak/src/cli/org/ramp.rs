//! Candidate-authored ramp records; progress is always read from board facts.

use super::{calls, records, seats::Reader, typed};
use crate::cli::{briefs, output, participant};
use malak::{Error, Kind};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf};

pub(in crate::cli) fn status(candidate: Option<&str>, ramp: &[Value]) -> (Option<u64>, bool) {
    let seated = ramp
        .iter()
        .filter(|record| candidate.is_some_and(|id| step(record, id).as_deref() == Some("seated")))
        .map(typed::at_ms)
        .max();
    let ready = ramp.iter().any(|record| {
        candidate.is_some_and(|id| step(record, id).as_deref() == Some("ready"))
            && seated.is_some_and(|start| typed::at_ms(record) >= start)
    });
    (seated, ready)
}

fn step(record: &Value, candidate: &str) -> Option<String> {
    if !matches!(record["channel"].as_str(), Some("top/ramp" | "cos/ramp")) {
        return None;
    }
    typed::fields(record, "ramp", candidate)?.remove("Step")
}

pub(in crate::cli) fn is_candidate(config: Option<PathBuf>) -> bool {
    let Ok(key) = participant::preview_handover(config.clone()) else {
        return false;
    };
    if key.id().is_lead() {
        return false;
    }
    super::seats::primary_home(config).ok().is_some()
}

fn send(reader: &Reader, channel: &str, id: String, body: String) -> Result<Value, Error> {
    let mut seat = reader.open_board(None)?;
    let (_, value) = participant::Command::Send {
        channel: channel.into(),
        id: Some(id),
        kind: Kind::Note,
        reply_to: Vec::new(),
        content_type: None,
        max_bytes: None,
        trace: None,
        json: true,
        body: None,
    }
    .execute_reply(&mut seat.session, Some(body.into_bytes()))?;
    Ok(value)
}

/// A retry uses the candidate enrolment and logical step as its message ID.
/// A candidate never borrows the top lead's key or writes another board.
pub(in crate::cli) fn write(config: Option<PathBuf>, action: &str) -> Result<Value, Error> {
    if !["seated", "asking", "gaps", "ready"].contains(&action) {
        return Err(Error::refused(
            "ramp step must be seated, asking, gaps or ready",
        ));
    }
    let reader = Reader::open(config)?;
    let roster = reader
        .roster
        .as_ref()
        .ok_or_else(|| Error::refused("no organisation roster"))?;
    let identity = participant::preview_handover(Some(reader.home.clone()))?;
    let candidate = roster
        .candidate
        .as_ref()
        .filter(|candidate| candidate["id"] == identity.id().as_str())
        .ok_or_else(|| Error::refused("only the seated candidate may record ramp-up progress"))?;
    if !roster.is_top(&crate::cli::board_id::read(&reader.home)?) {
        return Err(Error::refused("ramp belongs on the top board"));
    }
    let candidate_id = candidate["id"]
        .as_str()
        .ok_or_else(|| Error::refused("candidate has no identity"))?;
    let mut top = reader.open_board(None)?;
    let messages = records::retained(
        &top.config,
        &mut top.session,
        &["top/ramp", "briefs", "questions"],
    )?;
    let (seated, _) = status(Some(candidate_id), &messages);
    let key = |suffix: &str| format!("ramp-{candidate_id}-{suffix}");
    let emit = |suffix: &str, step: &str, text: &str| {
        send(
            &reader,
            "top/ramp",
            key(suffix),
            format!("Type: ramp\nStep: {step}\n\n{text}"),
        )
    };
    if action == "seated" {
        if seated.is_none() {
            emit("seated", "seated", "Candidate seated.")?;
        }
        if let Some(retirement) = candidate.get("retirement") {
            emit(
                "retired-switch",
                "interrupted switch superseded",
                &retirement.to_string(),
            )?;
        }
        if roster.top_lead.is_some() {
            send(&reader, "lead", key("exit-request"), "Please write a Kind: exit brief on the top board: half-made decisions, open threads, and what you were about to do.".into())?;
        }
        return Ok(
            json!({"step":"seated", "next":"Run top ramp --step asking, then read each lead's briefs, seven days of rail and open calls."}),
        );
    }
    let start = seated.ok_or_else(|| Error::refused("record top ramp --step seated first"))?;
    if action == "ready"
        && let Some(question) = messages.iter().find(|record| {
            record["sender"] == candidate_id
                && record["grade"] == "proven"
                && record["channel"] == "questions"
                && record["id"] == key("ready-question")
        })
    {
        let text = typed::text(question);
        let (_, summary) = text
            .split_once("\n\n")
            .ok_or_else(|| Error::refused("stored ready report is invalid"))?;
        emit("ready", "ready", summary)?;
        return Ok(
            json!({"step":"ready","question":{"id":question["id"],"creation":question["creation"],"position":question["position"]}}),
        );
    }
    let active: Vec<_> = roster
        .leads
        .iter()
        .filter(|(_, lead)| lead.active)
        .map(|(name, _)| name.clone())
        .collect();
    if action == "asking" {
        if !messages.iter().any(|record| {
            step(record, candidate_id).as_deref() == Some("asking") && typed::at_ms(record) >= start
        }) {
            emit(
                "asking",
                "asking",
                &format!(
                    "Each lead, please write a Kind: handover brief on your own board: current work, blockers, recent decisions and links to other leads.\nLeads: {}",
                    active.join(", ")
                ),
            )?;
        }
        return Ok(json!({"step":"asking", "leads":active}));
    }
    if !messages.iter().any(|record| {
        step(record, candidate_id).as_deref() == Some("asking") && typed::at_ms(record) >= start
    }) {
        return Err(Error::refused(
            "ask every lead with top ramp --step asking first",
        ));
    }
    let elapsed = output::now_ms().saturating_sub(start);
    let expired = elapsed >= roster.ramp_minutes.saturating_mul(60_000);
    let exit = briefs::kind_since(&messages, "exit", start);
    let mut briefed = Vec::new();
    let mut missing = Vec::new();
    let mut gaps: BTreeSet<_> = messages
        .iter()
        .filter(|record| typed::at_ms(record) >= start)
        .filter_map(|record| {
            step(record, candidate_id)?
                .strip_prefix("gap ")
                .map(str::to_owned)
        })
        .collect();
    for name in &active {
        let fetched = (|| {
            let mut seat = reader.open_board(Some(name))?;
            records::retained(&seat.config, &mut seat.session, &["briefs"])
        })();
        if fetched
            .as_ref()
            .is_ok_and(|records| briefs::kind_since(records, "handover", start))
        {
            briefed.push(name.clone());
        } else {
            missing.push(name.clone());
        }
    }
    if action == "gaps" {
        if !expired {
            return Err(Error::refused(
                "the configured ramp-up window has not passed",
            ));
        }
        if roster.top_lead.is_some() && !exit {
            emit(
                "exit-missing",
                "exit-brief missing",
                "No exit brief arrived within the ramp-up window.",
            )?;
        }
        for name in &missing {
            emit(
                &format!("gap-{name}"),
                &format!("gap {name}"),
                "Continue from this lead's artifacts; its handover brief is missing.",
            )?;
            gaps.insert(name.clone());
        }
        return Ok(json!({"step":"gaps", "briefed":briefed, "gaps":gaps, "exit_brief":exit}));
    }
    if missing.iter().any(|name| !gaps.contains(name)) {
        return Err(Error::refused(format!(
            "every active lead must be briefed or recorded as a gap; missing: {}",
            missing.join(", ")
        )));
    }
    let exit_missing = messages.iter().any(|record| {
        step(record, candidate_id).as_deref() == Some("exit-brief missing")
            && typed::at_ms(record) >= start
    });
    if roster.top_lead.is_some() && !exit && !exit_missing {
        return Err(Error::refused(
            "read the exit brief, or record it missing with top ramp --step gaps after the ramp-up window",
        ));
    }
    // Fetch the prescribed artifact view as the candidate's own reader. Failed
    // boards stay visible as gaps; they do not borrow the owner's read access.
    let mut rail = Vec::new();
    let mut unreadable = Vec::new();
    for name in reader.boards() {
        match super::rail::view(&reader, Some(&name), Some("7d")) {
            Ok(events) => rail.extend(events),
            Err(_) => unreadable.push(name),
        }
    }
    let calls = calls::load(&reader)?.open(None);
    let links: Vec<_> = calls
        .iter()
        .flat_map(|call| call["askers"].as_array().into_iter().flatten())
        .map(|asker| asker["link"].clone())
        .collect();
    let summary = format!(
        "Leads briefed: {}\nLeads read from artifacts (gaps): {}\nExit brief: {}\nOpen calls: {}\nSeven days of rail: {} linked records read. Unreadable boards: {}.",
        briefed.join(", "),
        missing.join(", "),
        if exit {
            "received"
        } else if roster.top_lead.is_some() {
            "missing"
        } else {
            "no outgoing top lead"
        },
        json!(links),
        rail.len(),
        unreadable.join(", ")
    );
    let receipt = send(
        &reader,
        "questions",
        key("ready-question"),
        format!("Type: ready\nFor: owner\n\n{summary}"),
    )?;
    emit("ready", "ready", &summary)?;
    Ok(
        json!({"step":"ready", "question":receipt, "briefed":briefed, "gaps":missing, "exit_brief":exit}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record(sender: &str, step: &str, at: u64) -> Value {
        json!({"sender":sender,"grade":"proven","kind":"note","channel":"top/ramp","sent_at":[at,0],"body":format!("Type: ramp\nStep: {step}").as_bytes()})
    }
    #[test]
    fn a_non_candidate_cannot_forge_ramp_progress() {
        assert_eq!(
            status(Some("candidate"), &[record("forged", "seated", 1)]),
            (None, false)
        );
    }
    #[test]
    fn ready_before_the_latest_seating_does_not_finish_the_ramp() {
        assert_eq!(
            status(
                Some("candidate"),
                &[
                    record("candidate", "ready", 1),
                    record("candidate", "seated", 2)
                ]
            ),
            (Some(2000), false)
        );
    }
}
