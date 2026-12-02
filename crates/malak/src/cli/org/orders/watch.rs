//! Watchers retain only delivery state; order text always comes from originals.

use super::{Level, View};
use crate::cli::{output, owner_commands};
use malak::Error;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

pub(in crate::cli) fn notices(
    config: Option<PathBuf>,
    states: &mut BTreeMap<String, String>,
    seen: &BTreeMap<String, u64>,
    remind: bool,
    wait: Option<Duration>,
) -> Result<Vec<Value>, Error> {
    let view = View::open_orders(config, wait)?;
    if view.level == Level::Owner {
        return Ok(Vec::new());
    }
    let status = owner_commands::status(&mut crate::cli::owner(Some(view.config.clone()))?, &[])?;
    let acknowledged = status["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["name"] == "orders")
        .and_then(|channel| channel["readers"][&view.id].as_u64())
        .unwrap_or(0);
    let now = output::now_ms();
    let mut items = Vec::new();
    let mut retained = BTreeMap::new();
    for order in view.orders.values().filter(|order| view.addressed(order)) {
        let link = order.link.encoded();
        let state = order.state(now);
        let signature = format!("{state}:{}", order.end());
        let earlier = states.get(&link);
        let parent_ended = state != "in force"
            && view.orders.values().any(|child| {
                child.sender == view.id
                    && child.link.board == view.board
                    && child.parent.as_ref() == Some(&order.link)
                    && child.end() > now
            });
        let cursor = if order.link.board == view.board {
            acknowledged
        } else {
            seen.get(&format!("{}:{}", order.link.board, order.link.creation))
                .copied()
                .unwrap_or(0)
        };
        let new = earlier.is_none() && order.link.position > cursor;
        if remind && state == "in force"
            || (new && state == "in force")
            || earlier.is_some_and(|earlier| earlier != &signature)
            || earlier.is_none() && parent_ended
        {
            let first = order
                .text
                .lines()
                .find(|line| !line.trim().is_empty() && !line.starts_with("Until: "))
                .unwrap_or("");
            items.push(json!({"order":link,"board":order.link.board,"channel":"orders","creation":order.link.creation,"position":order.link.position,"sender":order.sender,"audience":order.audience_text,"until":order.until,"state":state,"end":order.end(),"text":first}));
        }
        retained.insert(link, signature);
    }
    *states = retained;
    Ok(items)
}

pub(in crate::cli) fn text(items: &[Value]) -> String {
    let mut text = String::new();
    for item in items {
        text.push_str(&format!(
            "Order {} · from {} · audience {} · {} at {}\n{}\n",
            item["order"].as_str().unwrap_or(""),
            item["sender"].as_str().unwrap_or(""),
            item["audience"].as_str().unwrap_or(""),
            item["state"].as_str().unwrap_or(""),
            item["end"],
            output::display(item["text"].as_str().unwrap_or(""))
        ));
    }
    text
}
