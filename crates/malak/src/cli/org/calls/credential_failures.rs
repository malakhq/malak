//! The fixed board-owned credential notice is also recoverable owner attention.
use super::{
    model::{Link, Projection},
    settings::Settings,
};
use crate::cli::org::typed;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn append(
    result: &mut Projection,
    boards: &BTreeMap<String, Vec<Value>>,
    options: &BTreeMap<String, Settings>,
) {
    let mut latest = BTreeMap::new();
    for (board, records) in boards {
        for record in records {
            if record["channel"] != "rail"
                || !record["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("malak:credentials:"))
            {
                continue;
            }
            let Some(fields) = typed::fields(record, "credentials changed", "malakowner") else {
                continue;
            };
            let (Some(operation), Some(id), Some(name), Some(outcome)) = (
                fields.get("Operation"),
                fields.get("Participant ID"),
                fields.get("Participant name"),
                fields.get("Outcome"),
            ) else {
                continue;
            };
            if !["rekey", "revoke"].contains(&operation.as_str())
                || !["done", "failed"].contains(&outcome.as_str())
            {
                continue;
            }
            let Some(link) = Link::of(board, record) else {
                continue;
            };
            let key = (board.clone(), link.2.clone(), operation.clone(), id.clone());
            if latest
                .get(&key)
                .is_none_or(|(old, _, _, _): &(Link, &Value, String, String)| old.3 < link.3)
            {
                latest.insert(key, (link, record, name.clone(), outcome.clone()));
            }
        }
    }
    for ((board, _, operation, id), (link, record, name, outcome)) in latest {
        if outcome != "failed" {
            continue;
        }
        let settings = options.get(&board).cloned().unwrap_or_default();
        let behaviour = settings.level("red");
        let severity = settings.severity("red");
        let text = format!(
            "{}\nClears after a successful {operation} notice for {id}.",
            typed::text(record)
        );
        let asker = json!({"link":link,"sender":"malakowner","proposed":"red","effective":"red","proposed_delivery":behaviour.delivery,"delivery":behaviour.delivery,"pulse":behaviour.pulse,"severity":severity,"topic":"credentials","proposal_history":[],"level_history":[],"ready":false,"open":true});
        result.calls.push(json!({"type":"call","board":board,"channel":"rail","creation":link.2,"position":link.3,"link":link,"level":"red","delivery":behaviour.delivery,"pulse":behaviour.pulse,"severity":severity,"proposed":"red","subject":format!("Credential {operation} failed for {name}"),"text":text,"askers":[asker],"open":true,"decisions":[],"decision":null,"at_ms":typed::at_ms(record),"fetch":{"tool":"get","board":board,"channel":"rail","creation":link.2,"position":link.3}}));
    }
}
