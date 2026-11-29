//! Owner proof, candidate capability boundaries and ordinary-brief daily memory.

use super::*;

pub(super) fn command(top: &Fixture, words: &[&str]) -> Command {
    let mut command = top.owner(&["recipe", "top"]);
    top.recipe_environment(&mut command);
    for word in words {
        if *word == "--claim-self" {
            command.args(["--session", &std::process::id().to_string()]);
        } else {
            command.arg(word);
        }
    }
    if words
        .first()
        .is_some_and(|word| ["add", "switch"].contains(word))
    {
        owner_actor::command(command, None)
    } else {
        command
    }
}

pub(super) fn confirmed(command: Command, action: &str, name: &str) -> (bool, String) {
    confirmed_input(command, action, name, name)
}

fn confirmed_input(command: Command, action: &str, name: &str, input: &str) -> (bool, String) {
    terminal_confirmation(
        owner_actor::command(command, None),
        &format!("Type {name} to top {action}:"),
        input,
    )
}

pub(super) fn terminal_confirmation(
    mut command: Command,
    prompt: &str,
    input: &str,
) -> (bool, String) {
    let (master, slave) = terminal::terminal_pair(32, 180);
    command
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    let mut child = command.spawn().unwrap();
    let mut screen = terminal::TerminalOutput::new(master);
    screen.wait_for(prompt);
    screen.press(format!("{input}\n").as_bytes());
    let status = child.wait().unwrap();
    while let Ok(chunk) = screen.chunks.recv_timeout(Duration::from_millis(50)) {
        screen.bytes.extend(chunk);
    }
    (
        status.success(),
        String::from_utf8_lossy(&screen.bytes).into_owned(),
    )
}

fn roster(top: &Fixture) -> Value {
    serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap()
}

pub(super) fn seated(top: &Fixture) -> PathBuf {
    let (success, text) = confirmed(
        command(top, &["add", "candidate", "--claim-self"]),
        "add",
        "candidate",
    );
    assert!(success, "{text}");
    let path = PathBuf::from(roster(top)["candidate"]["handover"].as_str().unwrap());
    run(candidate(
        top,
        &path,
        &["recipe", "top", "ramp", "--step", "seated"],
    ));
    path
}

fn candidate(top: &Fixture, key: &Path, words: &[&str]) -> Command {
    let mut command = top.owner(words);
    top.recipe_environment(&mut command);
    command.env("MALAK_HANDOVER", key);
    command
}

#[test]
fn top_add_refuses_noninteractive_confirmation_without_seating() {
    let (top, _, _) = org::organisation();
    let mut command = command(&top, &["add", "candidate", "--claim-self"]);
    command.stdin(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"candidate\n")
        .unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(roster(&top)["candidate"].is_null());
}

#[test]
fn top_switch_refuses_noninteractive_confirmation() {
    let (top, _, _) = org::organisation();
    let output = command(
        &top,
        &["switch", "candidate", "--expect-lead", &"a".repeat(64)],
    )
    .output()
    .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("typed confirmation"));
}

#[test]
fn a_second_candidate_is_refused() {
    let (top, _, _) = org::organisation();
    seated(&top);
    let before = roster(&top)["candidate"].clone();
    let (success, text) = confirmed(
        command(&top, &["add", "another", "--claim-self"]),
        "add",
        "another",
    );
    assert!(!success, "{text}");
    assert!(text.contains("a candidate already exists"), "{text}");
    assert_eq!(roster(&top)["candidate"], before);
}

#[test]
fn a_candidate_can_send_only_on_its_three_top_channels() {
    let (top, _, _) = org::organisation();
    let key = seated(&top);
    for channel in ["rail", "briefs", "calls", "top/leads", "orders"] {
        let output = candidate(&top, &key, &["send", channel, "Type: rail\nEvent: forged"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{channel}");
    }
    for channel in ["top/ramp", "lead", "questions"] {
        run(candidate(
            &top,
            &key,
            &["send", channel, "ordinary candidate note"],
        ));
    }
}

#[test]
fn a_candidate_reads_briefs_through_its_own_read_only_seats() {
    let (top, lead, _) = org::organisation();
    let key = seated(&top);
    lead.lead(&[
        "send",
        "briefs",
        "Type: brief\nTitle: state\nKind: handover\nLead: malak\n\nCurrent work.",
    ]);
    let value: Value = serde_json::from_str(&run(candidate(
        &top,
        &key,
        &["briefs", "--board", BOARD, "--json"],
    )))
    .unwrap();
    assert_eq!(value["items"][0]["title"], "state");
    let seats = roster(&top)["seats"]["candidate:candidate"]
        .as_array()
        .unwrap()
        .clone();
    for seat in seats {
        let path = Path::new(seat["handover"].as_str().unwrap());
        let output = candidate(&top, path, &["send", "lead", "Forged order"])
            .output()
            .unwrap();
        assert!(!output.status.success());
    }
}

#[test]
fn a_ready_report_requires_every_lead_briefed_or_recorded_as_a_gap() {
    let (top, _, _) = org::organisation();
    let key = seated(&top);
    run(candidate(
        &top,
        &key,
        &["recipe", "top", "ramp", "--step", "asking"],
    ));
    let output = candidate(&top, &key, &["recipe", "top", "ramp", "--step", "ready"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("every active lead"));
}

pub(super) fn placeholder(board: &Fixture) -> Fixture {
    let top = board.sibling("top", "top-s");
    top.configure("name = 'top'");
    let mut setup = top.owner(&["recipe", "org", "setup"]);
    top.recipe_environment(&mut setup);
    run(owner_actor::command(setup, Some("top")));
    top
}

pub(super) fn daily_top(board: &Fixture) -> Fixture {
    let top = placeholder(board);
    let path = top.state.join("org/roster.json");
    let mut value = roster(&top);
    value["top_lead"] = json!({"name":"coordinator"});
    fs::write(path, value.to_string()).unwrap();
    top
}

fn with_text(mut command: Command, text: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn daily_archive_supersedes_only_the_same_day_and_kind() {
    let board = Fixture::new();
    let top = daily_top(&board);
    let write = |kind: &str, day: &str, text: &str| {
        let output = with_text(
            command(&top, &["daily", "--kind", kind, "--date", day]),
            text,
        );
        assert!(output.status.success(), "{output:?}");
    };
    write("archive", "2026-11-26", "Yesterday");
    write("archive", "2026-11-27", "Initial archive");
    write("index", "2026-11-27", "Key links");
    write("archive", "2026-11-27", "Updated archive");
    let mut listing = top.owner(&["briefs", "--json"]);
    top.recipe_environment(&mut listing);
    let value: Value = serde_json::from_str(&run(listing)).unwrap();
    assert_eq!(value["items"].as_array().unwrap().len(), 3);
    let mut old = top.owner(&["brief", "get", "top", "2", "--json"]);
    top.recipe_environment(&mut old);
    let old: Value = serde_json::from_str(&run(old)).unwrap();
    assert_eq!(old["items"][0]["status"], "superseded");
    assert!(
        old["items"][0]["body"]
            .as_str()
            .unwrap()
            .ends_with("Initial archive")
    );
}

#[test]
fn a_second_config_keeps_the_current_top_leads_daily_role() {
    let board = Fixture::new();
    let top = daily_top(&board);
    let config = board.home.path().join("another-top.toml");
    fs::copy(&top.config, &config).unwrap();
    let alternate = Fixture {
        home: Rc::clone(&top.home),
        config,
        state: top.state.clone(),
    };

    let result = with_text(
        command(&alternate, &["daily", "--kind", "index"]),
        "Board-ID index",
    );

    assert!(result.status.success(), "{result:?}");
    let mut listing = top.owner(&["briefs", "--json"]);
    top.recipe_environment(&mut listing);
    let value: Value = serde_json::from_str(&run(listing)).unwrap();
    assert_eq!(value["items"][0]["kind"], "index");
}

#[test]
fn daily_brief_uses_the_configured_byte_budget() {
    let board = Fixture::new();
    let top = daily_top(&board);
    let path = top.state.join("org/roster.json");
    let mut value = roster(&top);
    value["daily_brief_bytes"] = json!(100);
    fs::write(path, value.to_string()).unwrap();
    let output = with_text(
        command(&top, &["daily", "--kind", "index"]),
        &"a".repeat(101),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("daily_brief_bytes=100"));
}

#[test]
fn an_ordinary_lead_cannot_write_a_top_daily_brief() {
    let (top, lead, _) = org::organisation();
    let mut daily = command(&top, &["daily", "--kind", "archive"]);
    lead.recipe_environment(&mut daily);
    let output = with_text(daily, "No authority");
    assert!(!output.status.success());
}

#[test]
fn the_ramp_window_controls_when_gaps_can_be_recorded() {
    let (top, _, _) = org::organisation();
    let key = seated(&top);
    run(candidate(
        &top,
        &key,
        &["recipe", "top", "ramp", "--step", "asking"],
    ));
    let output = candidate(&top, &key, &["recipe", "top", "ramp", "--step", "gaps"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("window has not passed"));
}

#[test]
fn a_gap_ready_report_is_a_fixed_orange_owner_call() {
    let (top, _, _) = org::organisation();
    let key = seated(&top);
    run(candidate(
        &top,
        &key,
        &["recipe", "top", "ramp", "--step", "asking"],
    ));
    let path = top.state.join("org/roster.json");
    let mut value = roster(&top);
    value["ramp_minutes"] = json!(0);
    fs::write(path, value.to_string()).unwrap();
    run(candidate(
        &top,
        &key,
        &["recipe", "top", "ramp", "--step", "gaps"],
    ));
    run(candidate(
        &top,
        &key,
        &["recipe", "top", "ramp", "--step", "ready"],
    ));
    let mut calls = top.owner(&["calls", "--json"]);
    top.recipe_environment(&mut calls);
    let value: Value = serde_json::from_str(&run(calls)).unwrap();
    assert_eq!(value["items"][0]["level"], "orange");
    let mut mailbox = top.owner(&["mailbox", "--questions", "--json"]);
    top.recipe_environment(&mut mailbox);
    let visible = run(mailbox);
    assert!(visible.contains("Type: ready"), "{visible}");
}

#[cfg(feature = "mcp")]
#[test]
fn a_candidate_records_progress_over_mcp() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let key = seated(&top);
    let replies = calls::tools_as(
        &top,
        Some(&key),
        vec![
            ("ramp", json!({"step":"asking"})),
            ("ramp", json!({"step":"ready"})),
            ("briefs", json!({})),
        ],
    );
    assert_eq!(replies[1]["items"][0]["step"], "ready");
}

#[cfg(feature = "mcp")]
#[test]
fn the_top_lead_writes_a_daily_index_over_mcp() {
    let board = Fixture::new();
    let top = daily_top(&board);
    let replies = calls::tools_as(
        &top,
        None,
        vec![
            (
                "daily_brief",
                json!({"kind":"index","text":"First index","date":"2026-11-27"}),
            ),
            (
                "daily_brief",
                json!({"kind":"index","text":"Updated index","date":"2026-11-27"}),
            ),
            ("briefs", json!({"kind":"index"})),
        ],
    );
    assert_eq!(replies[2]["items"].as_array().unwrap().len(), 1);
    assert_eq!(replies[2]["items"][0]["link"]["position"], 2);
}

#[test]
fn retrying_ready_keeps_the_original_report_without_duplicates() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let key = seated(&top);
    for step in ["asking", "ready", "ready"] {
        run(candidate(
            &top,
            &key,
            &["recipe", "top", "ramp", "--step", step],
        ));
    }
    let questions = top.status()["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "questions")
        .unwrap()
        .clone();
    assert_eq!(questions["head"], 2);
    let ramp = top.status()["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "top/ramp")
        .unwrap()
        .clone();
    assert_eq!(ramp["head"], 4);
}

#[test]
fn revoking_a_candidate_frees_the_candidate_slot() {
    let board = Fixture::new();
    let top = placeholder(&board);
    seated(&top);
    let old = roster(&top)["candidate"]["id"].as_str().unwrap().to_owned();
    run(owner_actor::command(
        top.owner(&["revoke", &old]),
        Some("top"),
    ));
    seated(&top);
    assert_ne!(roster(&top)["candidate"]["id"], old);
}

#[test]
fn the_configured_top_limit_refuses_candidate_activation() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let path = top.state.join("org/roster.json");
    let mut value = roster(&top);
    value["active_limits"] = json!({"top_lead":0});
    fs::write(path, value.to_string()).unwrap();
    let (success, text) = confirmed(
        command(&top, &["add", "candidate", "--claim-self"]),
        "add",
        "candidate",
    );
    assert!(!success);
    assert!(text.contains("active top_lead limit reached"), "{text}");
    assert!(roster(&top)["candidate"].is_null());
}

#[test]
fn a_candidate_handover_cannot_attach_from_another_session() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let mut other = RunningWorker(Command::new("sleep").arg("120").spawn().unwrap());
    let pid = other.0.id().to_string();
    let (success, text) = confirmed(
        command(&top, &["add", "candidate", "--session", &pid]),
        "add",
        "candidate",
    );
    assert!(success, "{text}");
    let key = PathBuf::from(roster(&top)["candidate"]["handover"].as_str().unwrap());
    let output = candidate(&top, &key, &["send", "lead", "Copied handover"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    other.0.kill().unwrap();
    other.0.wait().unwrap();
}

#[test]
fn top_add_refuses_a_mismatched_typed_confirmation() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let (success, text) = confirmed_input(
        command(&top, &["add", "candidate", "--claim-self"]),
        "add",
        "candidate",
        "wrong",
    );
    assert!(!success);
    assert!(text.contains("confirmation did not match"), "{text}");
    assert!(roster(&top)["candidate"].is_null());
}

fn current_fingerprint(top: &Fixture) -> String {
    top.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == "lead")
        .unwrap()["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn switch(top: &Fixture, name: &str, fingerprint: &str) -> (bool, String) {
    confirmed(
        command(top, &["switch", name, "--expect-lead", fingerprint]),
        "switch",
        name,
    )
}

#[test]
fn a_stale_top_fingerprint_is_refused_without_mutation() {
    let board = Fixture::new();
    let top = placeholder(&board);
    seated(&top);
    let before = current_fingerprint(&top);
    let (success, text) = switch(&top, "candidate", &"a".repeat(64));
    assert!(!success);
    assert!(text.contains("stale --expect-lead"), "{text}");
    assert_eq!(current_fingerprint(&top), before);
    assert!(roster(&top)["top_lead"].is_null());
}

#[test]
fn the_first_switch_rekeys_the_placeholder_and_reuses_the_candidate_path() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let key = seated(&top);
    let old = current_fingerprint(&top);
    let worker = top.home.path().join("old-candidate");
    fs::copy(&key, &worker).unwrap();
    let candidate_id = roster(&top)["candidate"]["id"].as_str().unwrap().to_owned();
    let (success, text) = switch(&top, "candidate", &old);
    assert!(success, "{text}");
    assert_ne!(current_fingerprint(&top), old);
    assert_eq!(
        malak_core::HandoverFile::read(&key).unwrap().id().as_str(),
        "lead"
    );
    assert!(!top.state.join("org/switch.json").exists());
    assert_eq!(
        top.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == candidate_id)
            .unwrap()["revoked"],
        true
    );
    assert!(
        !candidate(&top, &worker, &["send", "lead", "Old worker key"])
            .output()
            .unwrap()
            .status
            .success()
    );
    run(candidate(&top, &key, &["send", "lead", "New top lead"]));
    assert!(
        top.lead(&["read", "--json", "rail"])
            .contains("top lead switched")
    );
}

#[test]
fn old_top_calls_print_that_the_seat_moved() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let old = top.home.path().join("old-top");
    fs::copy(top.state.join("lead.handover"), &old).unwrap();
    seated(&top);
    let (success, text) = switch(&top, "candidate", &current_fingerprint(&top));
    assert!(success, "{text}");
    let output = candidate(&top, &old, &["send", "lead", "Old top key"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("your seat moved to the new chief of staff"),
        "{output:?}"
    );
}

#[test]
fn an_interrupted_switch_resumes_after_candidate_revocation() {
    let (top, _, second) = org::organisation();
    let key = seated(&top);
    let fingerprint = current_fingerprint(&top);
    run(second.owner(&["board", "stop"]));
    let (success, text) = switch(&top, "candidate", &fingerprint);
    assert!(!success, "{text}");
    assert!(text.contains("Completed boards"), "{text}");
    let state: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/switch.json")).unwrap()).unwrap();
    assert_eq!(state["step"], "seats");
    let new_fingerprint = current_fingerprint(&top);
    assert_ne!(new_fingerprint, fingerprint);
    run(second.owner(&["board", "start", "--detach"]));
    let (success, text) = switch(&top, "candidate", &fingerprint);
    assert!(success, "{text}");
    assert_eq!(current_fingerprint(&top), new_fingerprint);
    let value: Value = serde_json::from_str(&run(candidate(
        &top,
        &key,
        &["briefs", "--board", "second", "--json"],
    )))
    .unwrap();
    assert!(value["items"].is_array());
}

#[test]
fn lead_up_cannot_activate_the_top_placeholder() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let before = current_fingerprint(&top);
    let mut up = top.owner(&["recipe", "lead-up", "--takeover"]);
    top.recipe_environment(&mut up);
    let output = up.output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("top add and top switch"));
    assert_eq!(current_fingerprint(&top), before);
}

#[test]
fn a_config_copy_cannot_activate_the_top_placeholder() {
    let board = Fixture::new();
    let top = placeholder(&board);
    let config = board.home.path().join("alternate-top.toml");
    fs::copy(&top.config, &config).unwrap();
    let before = current_fingerprint(&top);
    let mut command = Command::new(MALAK);
    command
        .arg("--config")
        .arg(config)
        .args(["recipe", "lead-up", "--takeover"]);
    top.recipe_environment(&mut command);

    let refused = output(command);

    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(current_fingerprint(&top), before);
}

#[test]
fn competing_switch_retries_rekey_the_lead_only_once() {
    let board = Fixture::new();
    let top = placeholder(&board);
    seated(&top);
    let fingerprint = current_fingerprint(&top);
    let mut first = owner_actor::command(
        command(
            &top,
            &["switch", "candidate", "--expect-lead", &fingerprint],
        ),
        Some("candidate"),
    );
    let mut second = owner_actor::command(
        command(
            &top,
            &["switch", "candidate", "--expect-lead", &fingerprint],
        ),
        Some("candidate"),
    );
    let mut first = first
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut second = second
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(
        usize::from(first.wait().unwrap().success())
            + usize::from(second.wait().unwrap().success())
            >= 1
    );
    let status = top.status();
    let lead = participant(&status, "lead");
    assert_ne!(lead["fingerprint"], fingerprint);
    assert_eq!(
        lead["claim"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["event"] == "issued")
            .count(),
        1
    );
}

#[test]
fn an_ended_interrupted_candidate_can_be_replaced_with_an_audited_retirement() {
    let (top, _, second) = org::organisation();
    let mut old = RunningWorker(Command::new("sleep").arg("120").spawn().unwrap());
    let (success, text) = confirmed(
        command(
            &top,
            &["add", "old-candidate", "--session", &old.0.id().to_string()],
        ),
        "add",
        "old-candidate",
    );
    assert!(success, "{text}");
    let original = current_fingerprint(&top);
    run(second.owner(&["board", "stop"]));
    let (success, text) = switch(&top, "old-candidate", &original);
    assert!(!success, "{text}");
    let after = current_fingerprint(&top);
    old.0.kill().unwrap();
    old.0.wait().unwrap();
    run(second.owner(&["board", "start", "--detach"]));
    let key = seated(&top);
    assert_eq!(current_fingerprint(&top), after);
    let value = roster(&top);
    assert_eq!(
        value["candidate"]["retirement"]["candidate"],
        "old-candidate"
    );
    assert_eq!(value["candidate"]["retirement"]["step"], "seats");
    assert!(!top.state.join("org/switch.json").exists());
    let (success, text) = switch(&top, "candidate", &after);
    assert!(success, "{text}");
    run(candidate(&top, &key, &["send", "lead", "Replacement top"]));
    let rail = top.lead(&["read", "--json", "rail"]);
    assert!(rail.contains("interrupted switch superseded"));
    assert!(rail.contains("retired_by"));
    let value = roster(&top);
    for seat in value["seats"]["top:old-candidate"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let receiving = if seat["board"] == "second" {
            &second
        } else {
            continue;
        };
        let status = receiving.status();
        assert!(
            status["participants"]
                .as_array()
                .unwrap()
                .iter()
                .find(|person| person["id"] == seat["id"])
                .unwrap()["revoked"]
                == true
        );
    }
}

#[test]
fn watcher_discovery_uses_the_new_claim_before_the_first_lead_send() {
    let board = Fixture::new();
    let top = placeholder(&board);
    seated(&top);
    let (success, text) = switch(&top, "candidate", &current_fingerprint(&top));
    assert!(success, "{text}");
    assert!(top.status()["lead_session"].is_null());
    let code = "import json,sys,importlib.util,importlib.machinery; from pathlib import Path; sys.path.insert(0,sys.argv[1]); loader=importlib.machinery.SourceFileLoader('observe',str(Path(sys.argv[1])/'observe')); spec=importlib.util.spec_from_loader('observe',loader); observe=importlib.util.module_from_spec(spec); loader.exec_module(observe); print(json.dumps([name for name,_,_ in observe.matching_leads(Path(sys.argv[2]),None)]))";
    let mut command = Command::new("python3");
    top.recipe_environment(&mut command);
    command
        .args(["-B", "-c", code])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes"))
        .arg(&top.config);
    let found: Value = serde_json::from_str(&run(command)).unwrap();
    assert_eq!(found, json!(["top"]));
    assert!(top.status()["lead_session"].is_null());
}

#[cfg(feature = "mcp")]
#[test]
fn a_candidate_mcp_connection_follows_its_new_lead_handover() {
    use rmcp::{ServiceExt, model::CallToolRequestParams, transport::TokioChildProcess};
    let board = Fixture::new();
    let top = placeholder(&board);
    let key = seated(&top);
    let mut command = top.owner(&["mcp"]);
    top.recipe_environment(&mut command);
    command.env("MALAK_HANDOVER", key);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let client =
                ().serve(TokioChildProcess::new(tokio::process::Command::from(command)).unwrap())
                    .await
                    .unwrap();
            let names = client.list_all_tools().await.unwrap();
            assert!(names.iter().any(|tool| tool.name == "ramp"));
            assert!(!names.iter().any(|tool| tool.name == "daily_brief"));
            let (success, text) = switch(&top, "candidate", &current_fingerprint(&top));
            assert!(success, "{text}");
            let names = client.list_all_tools().await.unwrap();
            assert!(names.iter().any(|tool| tool.name == "daily_brief"));
            let reply = client
                .call_tool(
                    CallToolRequestParams::new("daily_brief").with_arguments(
                        json!({"kind":"index","text":"MCP followed the switch."})
                            .as_object()
                            .unwrap()
                            .clone(),
                    ),
                )
                .await
                .unwrap();
            assert_ne!(reply.is_error, Some(true), "{reply:?}");
            client.cancel().await.unwrap();
        });
}

#[test]
fn worker_sends_cross_the_switch_with_one_registered_top_lead_key() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let board = Fixture::new();
    let top = placeholder(&board);
    seated(&top);
    let old = current_fingerprint(&top);
    let worker = top.enrol("sender", &["lead:send"]);
    let config = top.config.clone();
    let home = top.home.path().to_path_buf();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let race = std::thread::spawn(move || {
        let mut keys = Vec::new();
        for index in 0..1000 {
            if stop_worker.load(Ordering::Acquire) {
                break;
            }
            let result = Command::new(MALAK)
                .arg("--config")
                .arg(&config)
                .args(["send", "lead", &format!("Racing worker {index}")])
                .env("MALAK_HANDOVER", &worker)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let mut inspect = Command::new(MALAK);
            inspect
                .arg("--config")
                .arg(&config)
                .env("HOME", &home)
                .env("MALAK_BOARD_HOME", home.join(".malak"))
                .args(["board", "status", "--json"]);
            let result = owner_actor::command(inspect, Some("top")).output().unwrap();
            assert!(result.status.success(), "{result:?}");
            let status: Value = serde_json::from_slice(&result.stdout).unwrap();
            let leads: Vec<_> = status["participants"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|person| person["id"] == "lead")
                .collect();
            assert_eq!(leads.len(), 1);
            keys.push(leads[0]["fingerprint"].as_str().unwrap().to_owned());
        }
        keys
    });
    let (success, text) = switch(&top, "candidate", &old);
    stop.store(true, Ordering::Release);
    let keys = race.join().unwrap();
    assert!(success, "{text}");
    let new = current_fingerprint(&top);
    assert!(!keys.is_empty());
    assert!(keys.iter().all(|key| key == &old || key == &new));
}
