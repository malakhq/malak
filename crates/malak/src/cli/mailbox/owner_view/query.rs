//! One-shot owner queries reuse the same seats and projections as the live view.

use super::*;

fn once(config: Option<PathBuf>) -> Result<(Watch, PathBuf, Snapshot, identity::Index), Error> {
    let authority = Authority::capture(config.clone())?;
    check(config.clone())?;
    let path = config.map_or_else(config::default_path, Ok)?;
    let entry = Entry::read(path.clone());
    let watch = Watch::start(path.clone(), board_names::name(&entry), authority)?;
    let identities = identity::Index::read(Some(&path))?;
    watch.snapshot.lock().unwrap().name_unique = identities.unique(&board_names::name(&entry));
    loop {
        let current = watch.snapshot.lock().unwrap().clone();
        if current.issue.as_deref() != Some("connecting…") {
            if let Some(issue) = &current.issue {
                return Err(current
                    .failure
                    .clone()
                    .unwrap_or_else(|| Error::unavailable(issue.clone())));
            }
            return Ok((watch, path, current, identities));
        }
        std::thread::sleep(REFRESH);
    }
}

pub(in crate::cli::mailbox) fn questions(
    config: Option<PathBuf>,
    plain: bool,
    json: bool,
) -> Result<(), Error> {
    use super::super::{
        messages,
        model::{Address, QuestionKind},
        questions,
    };
    use std::{cmp::Reverse, collections::HashMap};
    let (_watch, path, board, identities) = once(config)?;
    let model = project(&[(path, board.clone())], &identities, output::now_ms())?;
    let mut asked = Vec::new();
    for record in board.facts.iter().filter(|record| {
        record["channel"] == "questions" && record["headers"]["reply_to"][0] != "questions"
    }) {
        let preview = messages::preview_json(record)?;
        let address = Address {
            channel: "questions".into(),
            creation: record["creation"].as_str().unwrap().into(),
            position: record["position"].as_u64().unwrap(),
        };
        let link = calls::Link(
            board.id.clone(),
            address.channel.clone(),
            address.creation.clone(),
            address.position,
        );
        if model.calls.answers.contains_key(&link) {
            continue;
        }
        let kind = if preview.sender == "lead" {
            QuestionKind::Owner
        } else {
            QuestionKind::Agent
        };
        asked.push(questions::question(address, &preview, kind));
    }
    asked.sort_by_key(|question| !question.for_owner());
    if json {
        return output::line(format_args!("{}", json!(asked)));
    }
    if !plain {
        asked.sort_by_key(|question| (!question.for_owner(), Reverse(question.order())));
    }
    let names: HashMap<_, _> = board.status["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|person| {
            Some((
                person["id"].as_str()?.to_owned(),
                person["name"].as_str()?.to_owned(),
            ))
        })
        .collect();
    questions::print_open(&asked, &names, output::now_ms(), plain)
}

pub(in crate::cli::mailbox) fn trace(
    config: Option<PathBuf>,
    trace: String,
    plain: bool,
    json: bool,
) -> Result<(), Error> {
    output::diagnostic(
        &format!("Trace {trace} is a label any sender can set."),
        &[],
    );
    if json {
        let (_watch, _, board, _) = once(config)?;
        let mut records: Vec<_> = board
            .facts
            .iter()
            .filter(|record| {
                super::super::reader::CHANNELS.contains(&record["channel"].as_str().unwrap_or(""))
                    && record["headers"]["trace"] == trace
            })
            .collect();
        records.sort_by_key(|record| {
            (
                typed::at_ms(record),
                record["channel"].to_string(),
                record["position"].as_u64(),
            )
        });
        for record in records {
            output::line(format_args!("{}", data::wire_record(record)))?;
        }
        return Ok(());
    }
    run(
        Some(config.map_or_else(config::default_path, Ok)?),
        plain,
        Some(trace),
    )
}
