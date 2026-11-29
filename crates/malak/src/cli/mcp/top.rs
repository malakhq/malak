//! Candidate progress and daily memory use the same writers as the recipes.

use super::{Reply, arguments};
use crate::cli::{briefs::daily, org::ramp};
use malak::Error;
use rmcp::model::Tool;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ramp {
    step: String,
}

pub(super) fn call(
    config: Option<PathBuf>,
    name: &str,
    input: Value,
    id: &str,
) -> Result<Reply, Error> {
    if name == "ramp" {
        let args: Ramp = arguments(input)?;
        let value = crate::cli::org::bounded::result(
            vec![ramp::write(config, &args.step)?],
            "Read the candidate's records on top/ramp and its linked ready question with get.",
        );
        return Ok(Reply {
            text: value.to_string(),
            value,
        });
    }
    let result = daily::write(config, arguments(input)?, Some(id.to_owned()))?;
    Ok(Reply {
        text: result.text,
        value: result.value,
    })
}

pub(super) fn candidate_tool(name: &str) -> bool {
    matches!(
        name,
        "inbox" | "ack" | "get" | "report" | "ask" | "rail" | "briefs" | "brief" | "calls" | "ramp"
    )
}

pub(super) fn tools() -> Vec<Tool> {
    [
        ("ramp", "Record seated, asking, gaps or ready as the seated candidate on top/ramp. Gaps require the configured ramp window; ready requires every active lead briefed or recorded as a gap. Uses only your own read seats.", json!({"step":{"type":"string","enum":["seated","asking","gaps","ready"]}}), vec!["step"]),
        ("daily_brief", "Write a short daily archive or index as the current top lead. Supersedes this day's earlier brief of the same kind. Default daily_brief_bytes is 8192, configurable in the local roster. Keep key decisions, goals and owner learnings as an index of links.", json!({"kind":{"type":"string","enum":["archive","index"]},"text":{"type":"string"},"date":{"type":"string","description":"YYYY-MM-DD; defaults to today's date in the owner's local time zone."}}), vec!["kind","text"])
    ].into_iter().map(|(name, description, properties, required)| {
        let Value::Object(schema) = json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}) else { unreachable!("object literal") };
        Tool::new(name, description, schema)
    }).collect()
}
