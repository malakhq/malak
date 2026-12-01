//! Reject cross-lead launches and show who requested each start.

use super::*;

fn hold_elsewhere(board: &Fixture) -> RunningWorker {
    let process = RunningWorker(Command::new("sleep").arg("120").spawn().unwrap());
    let mut rekey = board.owner(&[
        "rekey",
        "lead",
        "--session",
        &process.0.id().to_string(),
        "--out",
    ]);
    rekey.arg(board.state.join("lead.seat"));
    run(rekey);
    process
}

fn start(board: &Fixture, name: &str) -> Command {
    let mut command = board.owner(&[
        "recipe",
        "worker-start",
        name,
        "--no-watcher",
        "--unbound",
        "--",
        "sh",
        "-ec",
        "test -z \"${MALAK_RECIPE_CALLER+x}\"; printf finished",
    ]);
    board.recipe_environment(&mut command);
    command
}

fn owner_mailbox(board: &Fixture) -> Command {
    let mut command = board.owner(&["mailbox", "--questions", "--json"]);
    board.recipe_environment(&mut command);
    command.env_remove("MALAK_SEAT");
    command
}

fn refused_owner_mailbox(board: &Fixture, participant: &str) {
    let output = owner_mailbox(board).output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("require an unseated owner"),
        "{output:?}"
    );
    assert!(!board.state.join("mailbox/readers").exists());
    let attempts = fs::read_to_string(board.state.join("launches/attempts.jsonl")).unwrap();
    let attempt: Value = serde_json::from_str(attempts.lines().last().unwrap()).unwrap();
    assert_eq!(attempt["recipe"], "owner mailbox reader open");
    assert_eq!(attempt["allowed"], false);
    assert_eq!(attempt["caller"]["participant"], participant);
}

#[test]
fn a_native_lead_clearing_its_seat_gets_only_its_lead_questions_view() {
    let board = Fixture::new();
    board.start();

    let output = owner_mailbox(&board).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!([])
    );
    assert!(!board.state.join("mailbox/readers").exists());
    let mut identity = board.owner(&[
        "recipe",
        "__caller-check",
        r#"{"operation":"fixture identity","name":"lead","confirmation":"malak","prompt":null}"#,
    ]);
    board.recipe_environment(&mut identity);
    identity.env_remove("MALAK_SEAT");
    let caller: Value = serde_json::from_str(&run(identity)).unwrap();
    assert_eq!(caller["caller"]["participant"], "lead");
    let attempts = board.state.join("launches/attempts.jsonl");
    if attempts.exists() {
        for line in fs::read_to_string(attempts).unwrap().lines() {
            let attempt: Value = serde_json::from_str(line).unwrap();
            assert!(
                !attempt["recipe"]
                    .as_str()
                    .unwrap()
                    .starts_with("owner mailbox reader")
            );
        }
    }
}

#[test]
fn a_native_sub_cannot_open_the_owner_mailbox_by_clearing_its_handover() {
    let board = Fixture::new();
    board.start();
    let _lead = hold_elsewhere(&board);
    let seat = board.home.path().join("sub");
    let mut enrol = board.owner(&[
        "enrol",
        "sub",
        "--json",
        "--session",
        &std::process::id().to_string(),
        "--out",
    ]);
    enrol.arg(&seat);
    let sub: Value = serde_json::from_str(&run(enrol)).unwrap();

    refused_owner_mailbox(&board, sub["id"].as_str().unwrap());
}

#[test]
fn an_unseated_owner_opens_an_audited_exact_reader() {
    let board = Fixture::new();
    board.start();

    let output = owner_actor::command(owner_mailbox(&board), None)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let status = board.status();
    let reader = participant(&status, "owner-reader-1");
    assert_eq!(reader["revoked"], false);
    assert_eq!(
        reader["grant"],
        json!([
            null,
            [
                ["**", 4],
                ["calls", 2],
                ["questions", 2],
                ["briefs", 2],
                ["rail", 2],
                ["orders", 2]
            ]
        ])
    );
    let attempts = fs::read_to_string(board.state.join("launches/attempts.jsonl")).unwrap();
    let enrol: Value = attempts
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|attempt| attempt["recipe"] == "owner mailbox reader enrol")
        .unwrap();
    assert_eq!(enrol["allowed"], true);
    assert!(enrol["caller"]["participant"].is_null());
    assert_eq!(
        enrol["caller"]["owner_reader"]["board_id"],
        run(board.owner(&["recipe", "__board-id"])).trim()
    );
    assert_eq!(
        reader["claim"]["session"]["pid"],
        enrol["caller"]["owner_reader"]["mailbox"]["pid"]
    );
    assert_eq!(
        reader["claim"]["session"]["start_time"],
        enrol["caller"]["owner_reader"]["mailbox"]["start_time"]
    );
}

#[test]
fn another_boards_lead_cannot_start_a_worker_and_the_attempt_names_it() {
    let lead = Fixture::new();
    lead.start();
    let other = lead.sibling("other", "other-s");
    other.configure("name = 'other'");
    other.start();
    let _held = hold_elsewhere(&other);
    let mut command = start(&other, "wrong-board");
    lead.recipe_environment(&mut command);
    let output = command.output().unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("You lead board 'malak'"), "{error}");
    assert!(
        !other.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|person| person["name"] == "wrong-board")
    );
    let mut who = other.owner(&["recipe", "workers", "--who", "wrong-board", "--json"]);
    other.start();
    other.recipe_environment(&mut who);
    let value: Value = serde_json::from_str(&run(who)).unwrap();
    assert_eq!(value["attempts"][0]["allowed"], false);
    assert_eq!(value["attempts"][0]["caller"]["home_board"], BOARD);
    assert_eq!(value["attempts"][0]["caller"]["participant"], "lead");
}

#[test]
fn a_second_config_records_the_registered_board_id_in_start_provenance() {
    let (top, a, _) = org::organisation();
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let config = a.home.path().join("another-member.toml");
    fs::write(
        &config,
        fs::read_to_string(&a.config)
            .unwrap()
            .replace("name = \"malak\"", "name = \"renamed\""),
    )
    .unwrap();
    let alternate = Fixture {
        home: Rc::clone(&a.home),
        config,
        state: a.state.clone(),
    };

    run(start(&alternate, "proof"));

    let mut who = alternate.owner(&["recipe", "workers", "--who", "proof", "--json"]);
    alternate.recipe_environment(&mut who);
    let record: Value = serde_json::from_str(&run(who)).unwrap();
    let caller = &record["workers"][0]["caller"];
    assert_eq!(caller["home_board_id"], roster["leads"][BOARD]["board_id"]);
    assert_eq!(caller["home_board"], BOARD);
    assert_eq!(caller["home_config"], a.config.to_str().unwrap());
}

#[test]
fn a_noninteractive_owner_cannot_confirm_a_start() {
    let board = Fixture::new();
    board.start();
    let _held = hold_elsewhere(&board);
    let mut command = start(&board, "owner-start");
    command.env_remove("MALAK_SEAT").stdin(Stdio::null());
    let output = owner_actor::command(command, None).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("typed confirmation"));
}

#[test]
fn a_terminal_owner_can_start_without_borrowing_the_lead_key() {
    let board = Fixture::new();
    board.start();
    let _held = hold_elsewhere(&board);
    let mut command = start(&board, "owner-start");
    command.env_remove("MALAK_SEAT");
    let (success, text) = top::terminal_confirmation(
        owner_actor::command(command, None),
        "Type malak to start owner-start:",
        BOARD,
    );
    assert!(success, "{text}");
    assert!(text.contains("Report sent to lead"), "{text}");
    assert!(!text.contains("could not be verified"), "{text}");
}

#[test]
fn an_owner_start_with_a_brief_refuses_before_enrolment() {
    let board = Fixture::new();
    board.start();
    let _held = hold_elsewhere(&board);
    let brief = board.home.path().join("owner-brief");
    fs::write(&brief, "Owner work").unwrap();
    let mut command = board.owner(&[
        "recipe",
        "worker-start",
        "owner-start",
        "--no-watcher",
        "--brief",
    ]);
    board.recipe_environment(&mut command);
    command
        .env_remove("MALAK_SEAT")
        .arg(brief)
        .args(["--", "printf", "finished"]);
    let (success, text) = top::terminal_confirmation(
        owner_actor::command(command, None),
        "Type malak to start owner-start:",
        BOARD,
    );
    assert!(!success);
    assert!(text.contains("board lead must post the task"), "{text}");
    assert!(
        !board.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|person| person["name"] == "owner-start")
    );
}

#[test]
fn a_bound_leads_caller_is_in_the_record_notice_and_started_rail() {
    let board = Fixture::new();
    board.start();
    let brief = board.home.path().join("caller-brief");
    fs::write(&brief, "Caller provenance").unwrap();
    let mut command = board.owner(&[
        "recipe",
        "worker-start",
        "caller-child",
        "--no-watcher",
        "--brief",
    ]);
    board.recipe_environment(&mut command);
    command.arg(brief).args([
        "--",
        "sh",
        "-ec",
        "malak read --ack \"$MALAK_TASK_INBOX\"; printf finished",
    ]);
    run(command);
    let id = participant(&board.status(), "caller-child")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let record: Value =
        serde_json::from_slice(&fs::read(board.state.join(format!("launches/{id}.json"))).unwrap())
            .unwrap();
    assert_eq!(record["caller"]["participant"], "lead");
    assert_eq!(record["caller"]["home_board"], BOARD);
    assert!(record["caller"]["session"]["pid"].is_u64());
    let mut read = board.owner(&["read", "--agent", "--json", "lead"]);
    board.recipe_environment(&mut read);
    let value: Value = serde_json::from_str(&run(read)).unwrap();
    assert!(
        value["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|notice| notice["caller"] == record["caller"])
    );
    let mut rail = board.owner(&["rail", "--json"]);
    board.recipe_environment(&mut rail);
    let value: Value = serde_json::from_str(&run(rail)).unwrap();
    assert!(
        value["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"] == "started" && event["caller"] == record["caller"]),
        "{value}"
    );
}

#[test]
fn a_foreign_lead_cannot_use_a_terminal_to_raw_enrol_on_another_board() {
    let lead = Fixture::new();
    lead.start();
    let other = lead.sibling("other", "other-s");
    other.start();
    let mut command = Command::new(MALAK);
    command
        .arg("--config")
        .arg(&other.config)
        .args(["enrol", "forbidden", "--out"])
        .arg(other.home.path().join("forbidden"));
    lead.recipe_environment(&mut command);
    let (_master, slave) = terminal::terminal_pair(32, 180);
    let output = command.stdin(slave).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("You lead board 'malak'"));
    assert!(
        !other.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|person| person["name"] == "forbidden")
    );
}

#[test]
fn a_sub_cannot_use_a_terminal_to_raw_enrol_on_its_home_board() {
    let board = Fixture::new();
    board.start();
    let sub = board.enrol("sub", &["lead:send"]);
    let mut command = Command::new(MALAK);
    command
        .arg("--config")
        .arg(&board.config)
        .args(["enrol", "forbidden", "--out"])
        .arg(board.home.path().join("forbidden"));
    board.recipe_environment(&mut command);
    command.env("MALAK_SEAT", sub);
    let (_master, slave) = terminal::terminal_pair(32, 180);
    let output = command.stdin(slave).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("a sub Seat cannot"));
}

#[test]
fn a_held_lead_seat_cannot_confirm_top_add_at_a_terminal() {
    let (top, lead, _) = org::organisation();
    let mut command = top.owner(&[
        "recipe",
        "top",
        "add",
        "candidate",
        "--session",
        &std::process::id().to_string(),
    ]);
    lead.recipe_environment(&mut command);
    let (_master, slave) = terminal::terminal_pair(32, 180);
    let output = command.stdin(slave).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("You lead board 'malak'"));
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    assert!(roster["candidate"].is_null());
}
