use super::*;
use serde_json::json;

fn record(sender: &str, channel: &str, position: u64, second: u64, headers: Value) -> Value {
    json!({"sender":sender,"grade":"proven","kind":"note","channel":channel,"creation":"cccccccccccccccccccccccccccccccc","position":position,"sent_at":[second,0],"headers":headers,"body":b"Keep the direction."})
}

fn direction(sender: &str, audience: &str, second: u64) -> Value {
    record(
        sender,
        "orders",
        1,
        second,
        json!({"x-order-audience":audience,"x-order-until":"2099-01-01T00:00:00Z"}),
    )
}

fn local() -> (String, String, Index) {
    let board = "a".repeat(64);
    let sub = "d".repeat(32);
    let order = direction("lead", "subs", 1);
    let link = Link::of(&board, &order).unwrap();
    let mut task = record(
        "lead",
        &format!("to/{sub}"),
        1,
        3,
        json!({"x-order":link.encoded()}),
    );
    task["kind"] = json!("task");
    let mut index = Index {
        facts: BTreeMap::from([(board.clone(), vec![order, task])]),
        ..Default::default()
    };
    index.project(8);
    (board, sub, index)
}

#[test]
fn a_forged_order_from_a_sub_stays_a_note() {
    let message = direction(&"d".repeat(32), "subs", 1);
    assert!(Order::parse(&"a".repeat(64), Level::Sub, &message).is_none());
}

#[test]
fn an_unproven_order_stays_a_note() {
    let mut message = direction("lead", "subs", 1);
    message["grade"] = json!("link_only");
    assert!(Order::parse(&"a".repeat(64), Level::Lead, &message).is_none());
}

#[test]
fn a_lead_author_can_link_a_task_to_an_addressed_sub() {
    let (board, _, index) = local();
    assert!(
        index
            .verified_link(&board, &index.facts[&board][1], "x-order")
            .is_some()
    );
}

#[test]
fn an_author_cannot_link_a_task_to_someone_outside_the_audience() {
    let (board, _, mut index) = local();
    index.orders.values_mut().next().unwrap().audience = Audience::NamedSubs(vec!["e".repeat(32)]);
    assert!(
        index
            .verified_link(&board, &index.facts[&board][1], "x-order")
            .is_none()
    );
}

#[test]
fn a_sub_verifies_its_leads_local_order_without_reading_the_parent() {
    let (board, sub, mut index) = local();
    index.orders.values_mut().next().unwrap().parent = Some(Link {
        board: "b".repeat(64),
        creation: "c".repeat(32),
        position: 1,
    });
    assert!(
        index
            .verified_link(&board, &index.facts[&board][1], "x-order")
            .is_none()
    );
    index.local_sub = Some((board.clone(), sub));
    assert!(
        index
            .verified_link(&board, &index.facts[&board][1], "x-order")
            .is_some()
    );
}

#[test]
fn a_withdrawal_from_another_proven_seat_is_only_a_note() {
    let (board, sub, mut index) = local();
    let link = index.orders.keys().next().unwrap().encoded();
    let withdrawal = record(&sub, "orders", 2, 4, json!({"x-order-withdraws":link}));
    withdrawals(&mut index.orders, &board, &[withdrawal]);
    assert_eq!(
        index.orders.values().next().unwrap().state(4_000),
        "in force"
    );
}

#[test]
fn withdrawing_keeps_a_previously_created_tasks_verified_link() {
    let (board, _, mut index) = local();
    let link = index.orders.keys().next().unwrap().encoded();
    let withdrawal = record("lead", "orders", 2, 4, json!({"x-order-withdraws":link}));
    withdrawals(&mut index.orders, &board, &[withdrawal]);
    let order = index
        .verified_link(&board, &index.facts[&board][1], "x-order")
        .unwrap();
    assert_eq!(order.state(4_000), "withdrawn");
}

#[test]
fn a_task_created_after_withdrawal_has_an_unverified_link() {
    let (board, _, mut index) = local();
    let link = index.orders.keys().next().unwrap().encoded();
    let withdrawal = record("lead", "orders", 2, 2, json!({"x-order-withdraws":link}));
    withdrawals(&mut index.orders, &board, &[withdrawal]);
    assert!(
        index
            .verified_link(&board, &index.facts[&board][1], "x-order")
            .is_none()
    );
}

fn restated() -> (String, String, Index) {
    let top = "a".repeat(64);
    let lead = "b".repeat(64);
    let owner = "e".repeat(32);
    let root = direction(&owner, "leads", 1);
    let root_link = Link::of(&top, &root).unwrap();
    let mut child = direction("lead", "subs", 2);
    child["headers"]["x-order-parent"] = json!(root_link.encoded());
    let child_link = Link::of(&lead, &child).unwrap();
    let mut task = record(
        "lead",
        &format!("to/{}", "d".repeat(32)),
        1,
        3,
        json!({"x-order":child_link.encoded()}),
    );
    task["kind"] = json!("task");
    let roster = serde_json::from_value(json!({"top":"/top/board.toml","top_board_id":top,"owner":{"id":owner,"seat":"/top/owner.seat"},"leads":{"build":{"config":"/build/board.toml","board_id":lead,"active":true}},"seats":{},"rail_age_days":30,"lead_silent_minutes":60,"work_stale_minutes":30,"ramp_minutes":10})).unwrap();
    let mut index = Index {
        roster: Some(roster),
        facts: BTreeMap::from([(top.clone(), vec![root]), (lead.clone(), vec![child, task])]),
        ..Default::default()
    };
    index.project(8);
    (top, lead, index)
}

#[test]
fn tracing_an_order_finds_tasks_under_a_proven_restatement() {
    let (top, _, index) = restated();
    let root = index.orders.keys().find(|link| link.board == top).unwrap();
    assert_eq!(index.tasks(&index.descendants(root)).len(), 1);
}

#[test]
fn a_restatement_without_parent_authority_cannot_authorise_tasks() {
    let (top, lead, mut index) = restated();
    index
        .orders
        .values_mut()
        .find(|order| order.link.board == top)
        .unwrap()
        .audience = Audience::NamedLeads(vec!["f".repeat(64)]);
    assert!(
        index
            .verified_link(&lead, &index.facts[&lead][1], "x-order")
            .is_none()
    );
}

#[test]
fn withdrawing_above_does_not_withdraw_a_restatement() {
    let (top, lead, mut index) = restated();
    let root = index
        .orders
        .values()
        .find(|order| order.link.board == top)
        .unwrap();
    let withdrawal = record(
        &root.sender,
        "orders",
        2,
        4,
        json!({"x-order-withdraws":root.link.encoded()}),
    );
    withdrawals(&mut index.orders, &top, &[withdrawal]);
    assert_eq!(
        index
            .orders
            .values()
            .find(|order| order.link.board == lead)
            .unwrap()
            .state(4_000),
        "in force"
    );
}
