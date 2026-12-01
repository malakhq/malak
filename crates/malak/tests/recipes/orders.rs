//! Standing directions remain notes; their tasks carry checked references.

use super::*;

fn lead_command(board: &Fixture, words: &[&str]) -> Command {
    let mut command = board.owner(words);
    board.recipe_environment(&mut command);
    command
}

fn task(board: &Fixture, order: &str, to: &str) -> Output {
    let path = board.home.path().join("task-body");
    fs::write(&path, "Apply the standing direction.").unwrap();
    let mut command = board.recipe("task");
    command
        .args(["--under-order", order, to, "-"])
        .stdin(fs::File::open(path).unwrap());
    output(command)
}

fn owner_order(top: &Fixture, audience: &str, body: &str) -> Output {
    let mut command = top.owner(&["recipe", "order", "--to", audience]);
    command.env_remove("MALAK_SEAT");
    output(owner_actor::command(
        command,
        Some(&format!("top\n{body}\n\u{4}")),
    ))
}

fn sub_command(board: &Fixture, seat: &Path, words: &[&str]) -> Command {
    let mut command = lead_command(board, words);
    command.env("MALAK_SEAT", seat);
    command
}

#[test]
fn new_orders_store_audience_and_expiry_as_extension_headers() {
    let board = Fixture::new();
    board.start();
    stdout(post_order(&board, &["--to", "subs"], "Use serial checks."));
    let order = messages(&board.lead(&["get", "orders", "1", "--json"])).remove(0);
    assert_eq!(order["kind"], "note");
    assert_eq!(order["headers"]["x-order-audience"], "subs");
    assert!(
        order["headers"]["x-order-until"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
}

#[test]
fn the_board_order_setting_changes_the_default_expiry() {
    let board = Fixture::new();
    board.configure("\n[board.orders]\ndefault_hours = 2");
    board.start();
    let before = in_hours(2);
    stdout(post_order(&board, &[], "Use this default expiry."));
    assert_order_end(&board, &before, &in_hours(2));
}

#[test]
fn an_explicit_fractional_utc_expiry_keeps_its_milliseconds() {
    let board = Fixture::new();
    board.start();
    let until = "2999-01-01T00:00:00.123Z";
    stdout(post_order(
        &board,
        &["--until", until],
        "Preserve the stated end.",
    ));
    let order = messages(&board.lead(&["get", "orders", "1", "--json"])).remove(0);
    assert_eq!(order["headers"]["x-order-until"], until);
    assert!(
        String::from_utf8(body(&order))
            .unwrap()
            .starts_with(&format!("Until: {until}\n"))
    );
}

#[test]
fn a_proven_order_remains_a_note_with_checked_agent_metadata() {
    let board = Fixture::new();
    board.start();
    let seat = board.enrol("alice", &["orders:read,get"]);
    stdout(post_order(
        &board,
        &["--to", "subs"],
        "A standing direction.",
    ));
    let value: Value = serde_json::from_str(&run(sub_command(
        &board,
        &seat,
        &["read", "--agent", "--json", "orders"],
    )))
    .unwrap();
    assert_eq!(value["messages"][0]["kind"], "note");
    assert_eq!(value["messages"][0]["order"]["audience"], "subs");
}

#[test]
fn a_sub_lists_only_orders_in_its_audience() {
    let board = Fixture::new();
    board.start();
    let alice = board.enrol("alice", &["orders:read,get,ack"]);
    let bob = board.enrol("bob", &["orders:read,get,ack"]);
    let id = participant(&board.status(), "alice")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    stdout(post_order(
        &board,
        &["--to", &format!("subs:{id}")],
        "Only Alice's rule.",
    ));
    assert!(run(sub_command(&board, &alice, &["orders"])).contains("Only Alice's rule."));
    assert!(!run(sub_command(&board, &bob, &["orders"])).contains("Only Alice's rule."));
}

#[test]
fn a_lead_order_reaches_nobody_when_only_reader_seats_are_enrolled() {
    let (_, a, _) = org::organisation();
    let receipt = stdout(post_order(&a, &[], "A direction for future subs."));
    assert!(receipt.contains("This order reaches nobody."), "{receipt}");
}

#[test]
fn a_sub_checks_its_local_order_and_names_the_parent_outside_its_grant() {
    let (top, a, _) = org::organisation();
    let alice = a.enrol("alice", &["orders:read,get,ack"]);
    let status = a.status();
    let id = participant(&status, "alice")["id"].as_str().unwrap();
    let inbox = format!("to/{id}");
    run(owner_actor::command(
        a.owner(&[
            "grant",
            id,
            "orders:read,get,ack",
            &format!("{inbox}:read,get,ack"),
        ]),
        Some(BOARD),
    ));
    stdout(owner_order(&top, "leads", "The upper direction."));
    let status = top.status();
    let creation = status["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "orders")
        .unwrap()["creation"]
        .as_str()
        .unwrap();
    let pin = run(top.owner(&["recipe", "__board-id"]));
    let parent = format!("{}:{creation}:1", pin.trim());
    stdout(post_order(
        &a,
        &["--under", &parent],
        "The local direction.",
    ));
    stdout(task(&a, "1", "alice"));
    let shown: Value = serde_json::from_str(&run(sub_command(
        &a,
        &alice,
        &["read", "--agent", "--json", &inbox],
    )))
    .unwrap();
    assert!(shown["messages"][0]["order_link"].is_object(), "{shown}");
    assert!(
        shown["messages"][0].get("unverified_link").is_none(),
        "{shown}"
    );
    let task = messages(&a.lead(&["get", &inbox, "1", "--json"])).remove(0);
    let trace = run(sub_command(
        &a,
        &alice,
        &[
            "trace",
            "--json",
            task["headers"]["trace"].as_str().unwrap(),
        ],
    ));
    assert!(
        trace.contains(&parent) && trace.contains("not visible from this seat"),
        "{trace}"
    );
    assert!(!trace.contains("Unverified link"), "{trace}");
}

#[test]
fn a_lead_task_links_its_own_order_for_an_addressed_sub() {
    let board = Fixture::new();
    board.start();
    board.enrol("alice", &["lead:send"]);
    stdout(post_order(&board, &[], "Use serial checks."));
    stdout(task(&board, "1", "alice"));
    let id = participant(&board.status(), "alice")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let messages = messages(&board.lead(&["read", "--json", &format!("to/{id}")]));
    assert_eq!(messages[0]["kind"], "task");
    assert!(
        messages[0]["headers"]["x-order"]
            .as_str()
            .unwrap()
            .ends_with(":1")
    );
}

#[test]
fn an_order_task_publishes_only_its_addresses_without_starting_work() {
    let board = Fixture::new();
    board.start();
    board.enrol("alice", &["lead:send"]);
    stdout(post_order(&board, &[], "The order body stays on orders."));
    stdout(task(&board, "1", "alice"));
    let records = messages(&board.lead(&["read", "rail", "--json"]));
    let publication = String::from_utf8(body(&records[0])).unwrap();
    assert!(
        publication.starts_with("Type: rail\nSubject: "),
        "{publication}"
    );
    assert!(publication.contains("\nLink: ["), "{publication}");
    assert!(!publication.contains("Event:"), "{publication}");
    assert!(
        !publication.contains("The order body")
            && !publication.contains("Apply the standing direction"),
        "{publication}"
    );
    let shown: Value =
        serde_json::from_str(&run(lead_command(&board, &["rail", "--json"]))).unwrap();
    assert_eq!(shown["items"][0]["type"], "note", "{shown}");
}

#[test]
fn the_owner_mailbox_counts_published_tasks_without_opening_unpublished_traffic() {
    let (top, a, _) = org::organisation();
    stdout(owner_order(&top, "leads", "The owner's counted direction."));
    let listing = run(lead_command(&a, &["orders"]));
    let order = listing.split_whitespace().nth(1).unwrap();
    a.lead(&["send", "lead", "UNPUBLISHED_AGENT_BODY_DO_NOT_SHOW"]);
    stdout(task(&a, order, "lead"));
    let mut command = Command::new(MALAK);
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"MALAK_") {
            command.env_remove(name);
        }
    }
    top.recipe_environment(&mut command);
    command.arg("mailbox");
    let (child, mut screen) = examples::terminal(owner_actor::command(command, None));
    screen.wait_for("Orders:");
    screen.press(b"5");
    screen.wait_for("The owner's counted direction.");
    // Reopen the tab as independent board snapshots arrive. Crossterm emits
    // only changed digits for the global heading, rather than whole lines.
    let mut counted = false;
    for _ in 0..30 {
        let start = screen.bytes.len();
        screen.press(b"15");
        let until = Instant::now() + Duration::from_millis(200);
        while let Ok(chunk) = screen
            .chunks
            .recv_timeout(until.saturating_duration_since(Instant::now()))
        {
            screen.bytes.extend(chunk);
        }
        if terminal::terminal_text(&screen.bytes[start..]).contains("1tasks") {
            counted = true;
            break;
        }
    }
    assert!(counted, "{}", terminal::terminal_text(&screen.bytes));
    assert!(!terminal::terminal_text(&screen.bytes).contains("UNPUBLISHED_AGENT_BODY_DO_NOT_SHOW"));
    examples::quit_mailbox(child, screen);
}

#[test]
fn a_withdrawn_order_refuses_new_tasks() {
    let board = Fixture::new();
    board.start();
    board.enrol("alice", &["lead:send"]);
    stdout(post_order(&board, &[], "Use serial checks."));
    let mut withdraw = board.recipe("order");
    withdraw.args(["--withdraw", "1"]);
    run(withdraw);
    let result = task(&board, "1", "alice");
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("withdrawn"));
}

#[test]
fn a_task_keeps_its_order_link_after_withdrawal() {
    let board = Fixture::new();
    board.start();
    board.enrol("alice", &["lead:send"]);
    stdout(post_order(&board, &[], "Use serial checks."));
    stdout(task(&board, "1", "alice"));
    let order = messages(&board.lead(&["get", "orders", "1", "--json"])).remove(0);
    let pin = run(board.owner(&["recipe", "__board-id"]));
    let link = format!("{}:{}:1", pin.trim(), order["creation"].as_str().unwrap());
    let mut withdraw = board.recipe("order");
    withdraw.args(["--withdraw", "1"]);
    run(withdraw);
    let trace = run(lead_command(&board, &["trace", "--order", &link]));
    assert!(trace.contains("withdrawn"), "{trace}");
    assert!(trace.contains("Apply the standing direction."), "{trace}");
}

#[test]
fn organisation_setup_pins_a_private_owner_order_seat() {
    let (top, _, _) = org::organisation();
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let id = roster["owner"]["id"].as_str().unwrap();
    let owner = participant(&top.status(), "owner").clone();
    assert_eq!(owner["id"], id);
    assert_eq!(
        roster["owner"]["seat"],
        top.state.join("owner.seat").to_str().unwrap()
    );
    assert_eq!(
        fs::metadata(top.state.join("owner.seat"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn a_registered_owner_order_seat_is_refused_before_opening_the_key() {
    let (top, _, _) = org::organisation();
    let path = top.state.join("owner.seat");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
    let result = output(sub_command(&top, &path, &["read", "orders"]));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("only by interactive, unseated owner"),
        "{error}"
    );
    assert!(!error.contains("Permission denied"), "{error}");
}

fn direct_sub_helper(words: &[&str]) -> String {
    let board = Fixture::new();
    board.start();
    let alice = board.enrol("alice", &["orders:read,get,ack"]);
    stdout(post_order(&board, &[], "An existing direction."));
    let result = output(sub_command(&board, &alice, words));
    assert!(!result.status.success());
    assert!(!board.state.join("owner.seat").exists());
    assert_eq!(messages(&board.lead(&["read", "lead", "--json"])).len(), 0);
    String::from_utf8(result.stderr).unwrap()
}

#[test]
fn a_seated_sub_cannot_run_the_private_order_check_directly() {
    let reason = direct_sub_helper(&["recipe", "__order-check", "1"]);
    assert!(reason.contains("only a lead"), "{reason}");
}

#[test]
fn a_seated_sub_cannot_run_the_private_order_answer_directly() {
    let reason = direct_sub_helper(&[
        "recipe",
        "__order-answer",
        "1",
        "note",
        "lead",
        "lead",
        &"c".repeat(32),
        "1",
    ]);
    assert!(reason.contains("only a lead"), "{reason}");
}

#[test]
fn a_seated_sub_cannot_run_private_owner_seat_setup_directly() {
    let reason = direct_sub_helper(&["recipe", "__owner-order-seat"]);
    assert!(
        reason.contains("owner") || reason.contains("sub Seat"),
        "{reason}"
    );
}

#[test]
fn an_unseated_owner_task_refusal_does_not_open_the_owner_order_key() {
    let (top, _, _) = org::organisation();
    let path = top.state.join("owner.seat");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
    let result = output(owner_actor::command(
        top.owner(&["recipe", "task", "lead", "-"]),
        Some("top\nWork\n\u{4}"),
    ));
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!result.status.success());
    let reason = String::from_utf8_lossy(&result.stderr);
    assert!(reason.contains("only a lead"), "{reason}");
    assert!(!reason.contains("Permission denied"), "{reason}");
}

#[test]
fn a_roster_reader_cannot_send_work_through_the_task_recipe() {
    let (top, _, _) = org::organisation();
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let reader = roster["seats"][format!("lead:{BOARD}")]
        .as_array()
        .unwrap()
        .iter()
        .find(|seat| seat["board_id"] == roster["top_board_id"])
        .unwrap();
    let path = Path::new(reader["seat"].as_str().unwrap());
    let body = top.home.path().join("reader-task");
    fs::write(&body, "No task authority.").unwrap();
    let mut command = sub_command(&top, path, &["recipe", "task", "lead", "-"]);
    command.stdin(fs::File::open(body).unwrap());
    let result = output(command);
    assert!(!result.status.success());
    let reason = String::from_utf8_lossy(&result.stderr);
    assert!(reason.contains("only a lead"), "{reason}");
    // Board notices may land on `lead` meanwhile, so check for this task's text, not the head.
    let posted = messages(&top.lead(&["read", "--json", "lead"]));
    assert!(
        posted
            .iter()
            .all(|message| message["text"] != "No task authority."),
        "{posted:?}"
    );
}

#[test]
fn upgrade_adds_only_order_ack_to_existing_managed_workers_once() {
    let board = Fixture::new();
    board.start();
    board.enrol("managed-worker", &["orders:read,get", "custom/*:send"]);
    board.enrol("hand-enrolled", &["orders:read,get", "custom/*:send"]);
    let before = board.status();
    let worker = participant(&before, "managed-worker");
    let id = worker["id"].as_str().unwrap();
    let pin = run(board.owner(&["recipe", "__board-id"]));
    let launches = board.state.join("launches");
    fs::create_dir_all(&launches).unwrap();
    fs::write(
        launches.join(format!("{id}.json")),
        json!({"board":pin.trim(),"id":id,"directory":board.home.path().join("worker-launch")})
            .to_string(),
    )
    .unwrap();
    let upgrade = || {
        let mut command = board.owner(&["upgrade", "--version", env!("CARGO_PKG_VERSION")]);
        command.env_remove("MALAK_SEAT");
        run(owner_actor::command(command, Some("upgrade")))
    };
    let first = upgrade();
    assert!(first.contains("Added order access to 1 seats."), "{first}");
    let after = board.status();
    let new = &participant(&after, "managed-worker")["grant"];
    assert_eq!(new[0], worker["grant"][0]);
    assert_eq!(new[1], json!([["orders", 14], ["custom/*", 1]]));
    assert_eq!(
        participant(&after, "hand-enrolled")["grant"],
        participant(&before, "hand-enrolled")["grant"]
    );
    let audit = fs::read_to_string(launches.join("attempts.jsonl")).unwrap();
    assert!(audit.contains("upgrade order access"), "{audit}");
    let second = upgrade();
    assert!(!second.contains("Added order access"), "{second}");
    assert_eq!(after["participants"], board.status()["participants"]);
}

fn without_order_access(board: &Fixture, id: &str) {
    without_channel_access(board, id, "orders");
}

pub(super) fn without_channel_access(board: &Fixture, id: &str, channel: &str) {
    use malak::{Action, Grant};
    use malak_core::{LocalClient, OwnerCredential};
    use malak_transport_unix::UnixTransport;
    use std::sync::Arc;
    let status = board.status();
    let person = status["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap();
    let mut old = Grant::default();
    for rule in person["grant"][1]
        .as_array()
        .unwrap()
        .iter()
        .filter(|rule| rule[0] != channel)
    {
        let mask = rule[1].as_u64().unwrap();
        old.allow(
            rule[0].as_str().unwrap().parse().unwrap(),
            [
                (Action::Send, 1),
                (Action::Read, 2),
                (Action::Get, 4),
                (Action::Ack, 8),
                (Action::Create, 16),
            ]
            .into_iter()
            .filter(|(_, bit)| mask & bit != 0)
            .map(|(action, _)| action),
        );
    }
    LocalClient::owner(
        Arc::new(UnixTransport::default()),
        OwnerCredential::read(&board.state).unwrap(),
    )
    .unwrap()
    .replace_grant(&id.parse().unwrap(), &old)
    .unwrap();
}

#[test]
fn upgrade_skips_unresolved_reader_roles_and_migrates_verified_readers() {
    let (top, _, _) = org::organisation();
    let path = top.state.join("org/roster.json");
    let mut roster: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let reader = |role: &str| {
        roster["seats"][role]
            .as_array()
            .unwrap()
            .iter()
            .find(|seat| seat["top"] == true)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let unresolved = reader(&format!("lead:{BOARD}"));
    let verified = reader("lead:second");
    let expected = top.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == verified)
        .unwrap()["grant"]
        .clone();
    without_order_access(&top, &unresolved);
    without_order_access(&top, &verified);
    let before = top.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == unresolved)
        .unwrap()
        .clone();
    let seat = roster["seats"][format!("lead:{BOARD}")]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|seat| seat["id"] == unresolved)
        .unwrap();
    seat.as_object_mut().unwrap().remove("board_id");
    seat["config"] = json!(top.home.path().join("missing-reader-alias.toml"));
    fs::write(path, roster.to_string()).unwrap();
    let result = run(owner_actor::command(
        top.owner(&["upgrade", "--version", env!("CARGO_PKG_VERSION")]),
        Some("upgrade"),
    ));
    assert!(
        result.contains("Skipped")
            && result.contains(&format!("lead:{BOARD}"))
            && result.contains(&unresolved),
        "{result}"
    );
    let after = top.status();
    let people = after["participants"].as_array().unwrap();
    assert_eq!(
        people
            .iter()
            .find(|person| person["id"] == unresolved)
            .unwrap(),
        &before
    );
    assert_eq!(
        people
            .iter()
            .find(|person| person["id"] == verified)
            .unwrap()["grant"],
        expected
    );
}

#[test]
fn upgrade_skips_owner_order_enrolment_when_the_top_identity_is_unresolved() {
    let (top, _, _) = org::organisation();
    let path = top.state.join("org/roster.json");
    let mut roster: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    roster.as_object_mut().unwrap().remove("owner");
    roster.as_object_mut().unwrap().remove("top_board_id");
    roster["top"] = json!(top.home.path().join("missing-top-alias.toml"));
    fs::write(&path, roster.to_string()).unwrap();
    let before = top.status()["participants"].clone();
    let result = run(owner_actor::command(
        top.owner(&["upgrade", "--version", env!("CARGO_PKG_VERSION")]),
        Some("upgrade"),
    ));
    assert!(
        result.contains("Skipped") && result.contains("owner order seat"),
        "{result}"
    );
    assert_eq!(top.status()["participants"], before);
    let after: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert!(after["owner"].is_null());
}

#[test]
fn upgrade_adds_orders_to_roster_t4_readers_without_broadening_peers() {
    let (top, a, b) = org::organisation();
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let id = roster["seats"][format!("lead:{BOARD}")]
        .as_array()
        .unwrap()
        .iter()
        .find(|seat| seat["board_id"] == roster["top_board_id"])
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let before = top.status();
    let person = before["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap();
    without_order_access(&top, id);
    let peer_before = b.status()["participants"].clone();
    let result = run(owner_actor::command(
        top.owner(&["upgrade", "--version", env!("CARGO_PKG_VERSION")]),
        Some("upgrade"),
    ));
    assert!(
        result.contains("Added order access to 1 seats."),
        "{result}"
    );
    let after = top.status();
    let new = after["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap();
    assert_eq!(new["grant"], person["grant"]);
    assert_eq!(b.status()["participants"], peer_before);
    stdout(owner_order(&top, "leads", "Available after upgrade."));
    assert!(run(lead_command(&a, &["orders"])).contains("Available after upgrade."));
}

#[test]
fn owner_orders_reach_only_named_lead_boards() {
    let (top, a, b) = org::organisation();
    let pin = run(a.owner(&["recipe", "__board-id"]));
    stdout(owner_order(
        &top,
        &format!("leads:{}", pin.trim()),
        "Only the first lead's rule.",
    ));
    assert!(run(lead_command(&a, &["orders"])).contains("Only the first lead's rule."));
    assert!(!run(lead_command(&b, &["orders"])).contains("Only the first lead's rule."));
}

#[test]
fn a_lead_gets_its_orders_once_again_after_session_restart() {
    let (top, a, _) = org::organisation();
    stdout(owner_order(
        &top,
        "leads",
        "Remember the standing direction.",
    ));
    let watch = || {
        run(lead_command(
            &a,
            &[
                "mailbox",
                "--plain",
                "--for",
                "lead",
                "--next",
                "--timeout",
                "1",
            ],
        ))
    };
    assert!(watch().contains("Remember the standing direction."));
    assert!(!watch().contains("Remember the standing direction."));
    let path = a.state.join("mailbox-next-lead.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["order_session"] = Value::Null;
    fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(watch().contains("Remember the standing direction."));
}

#[test]
fn top_order_acknowledgement_records_seen_only_on_the_home_board() {
    let (top, a, _) = org::organisation();
    run(lead_command(
        &a,
        &[
            "mailbox",
            "--plain",
            "--for",
            "lead",
            "--next",
            "--timeout",
            "1",
        ],
    ));
    stdout(owner_order(&top, "leads", "Seen through the top reader."));
    let mut read = top.owner(&["read", "--ack", "orders"]);
    a.recipe_environment(&mut read);
    run(read);
    let state: Value =
        serde_json::from_slice(&fs::read(a.state.join("mailbox-next-lead.json")).unwrap()).unwrap();
    assert_eq!(
        state["upper_orders"].as_object().unwrap().values().next(),
        Some(&json!(1))
    );
    let after = run(lead_command(
        &a,
        &[
            "mailbox",
            "--plain",
            "--for",
            "lead",
            "--next",
            "--timeout",
            "1",
        ],
    ));
    assert!(!after.contains("Seen through the top reader."), "{after}");
    let readers = top.status()["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "orders")
        .unwrap()["readers"]
        .clone();
    assert!(
        readers
            .as_object()
            .unwrap()
            .values()
            .all(|through| through == 0),
        "{readers}"
    );
}
