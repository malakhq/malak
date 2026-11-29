//! Owner entry points and scoped recipe metadata.
use super::*;

fn lead_command(board: &Fixture, words: &[&str]) -> Command {
    let mut command = Command::new(MALAK);
    command.arg("--config").arg(&board.config).args(words);
    board.recipe_environment(&mut command);
    command
}

fn bound_worker(board: &Fixture, options: &[&str], script: &str) -> Command {
    let mut command = board.recipe("worker-start");
    command
        .args(["alice", "--board", BOARD, "--no-watcher"])
        .args(options)
        .args(["--", "sh", "-ec", script]);
    command
}

#[test]
fn a_detached_bound_launcher_reports_with_the_original_lead_caller() {
    let board = Fixture::new();
    board.start();
    let _worker = super::worker_await::Detached::launch(bound_worker(
        &board,
        &["--detach"],
        "touch ready; while [ ! -f release ]; do sleep 0.05; done; echo finished",
    ));
    wait_for_file(&board, "ready");
    // Simulate work outlasting the launch-time deadline without sleeping.
    let mut deferred = false;
    for entry in fs::read_dir(board.state.join("caller-permits"))
        .unwrap()
        .flatten()
    {
        let Ok(mut ticket) = serde_json::from_slice::<Value>(&fs::read(entry.path()).unwrap())
        else {
            continue;
        };
        if ticket["kind"] == "owner-child-action" && ticket["action"]["operation"] == "worker exit"
        {
            assert!(
                ticket["report_window_ms"]
                    .as_u64()
                    .is_some_and(|window| window > 0)
            );
            ticket["expires"] = json!(0);
            fs::write(entry.path(), serde_json::to_vec(&ticket).unwrap()).unwrap();
            deferred = true;
            break;
        }
    }
    assert!(
        deferred,
        "the launcher retained its exact exit continuation"
    );
    fs::write(board.home.path().join("release"), "").unwrap();
    let mut waiting = board.recipe("await");
    waiting.args(["alice", "--board", BOARD, "--timeout", "30s"]);
    assert!(run(waiting).contains("finished"));
    let entry = attempt(&board, "worker exit");
    assert_eq!(entry["allowed"], true);
    assert_eq!(entry["caller"]["participant"], "lead");
    assert_eq!(entry["caller"]["session"]["pid"], std::process::id());
}

#[test]
fn a_bound_launcher_reuses_its_exact_receipt_after_losing_the_first_reply() {
    let board = Fixture::new();
    board.start();
    let mut worker = bound_worker(&board, &[], "echo finished");
    recipe_python_startup(
        &board,
        &mut worker,
        br#"
import subprocess

class DropFirstExitReceipt(subprocess.Popen):
    dropped = False

    def communicate(self, *args, **kwargs):
        stdout, stderr = super().communicate(*args, **kwargs)
        if (not self.dropped and self.returncode == 0
                and '__worker-exit' in self.args):
            DropFirstExitReceipt.dropped = True
            self.returncode = 75
            return b'', stderr
        return stdout, stderr

subprocess.Popen = DropFirstExitReceipt
"#,
    );
    let launched = run(worker);
    assert!(
        launched.contains("Report already recorded in lead #"),
        "{launched}"
    );
    let reports = messages(&board.lead(&["read", "lead", "--json"]));
    assert_eq!(
        reports
            .iter()
            .filter(|record| record["sender"] == board.worker_id())
            .count(),
        1
    );
    assert_eq!(
        attempt(&board, "worker exit")["caller"]["participant"],
        "lead"
    );
}

fn attempt(board: &Fixture, operation: &str) -> Value {
    fs::read_to_string(board.state.join("launches/attempts.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .rfind(|entry| entry["recipe"] == operation)
        .unwrap()
}

fn own_sub(board: &Fixture) -> (String, PathBuf) {
    let handover = board.home.path().join("own-sub");
    let mut enrol = board.owner(&[
        "enrol",
        "own-sub",
        "--session",
        &std::process::id().to_string(),
        "--out",
    ]);
    enrol.arg(&handover);
    run(enrol);
    let id = participant(&board.status(), "own-sub")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    (id, handover)
}

fn allowed(operation: &str, action: impl FnOnce(&Fixture, &str) -> Command) {
    let board = Fixture::new();
    board.start();
    let (id, _) = own_sub(&board);
    run(lead_command(&board, &["channel", "create", "scratch"]));
    board.lead(&["send", "scratch", "retained"]);
    run(action(&board, &id));
    let record = attempt(&board, operation);
    assert_eq!(record["allowed"], true);
    assert_eq!(record["caller"]["participant"], "lead");
    assert_eq!(record["caller"]["home_board"], BOARD);
    assert!(record["caller"]["session"]["start_time"].is_number());
    assert!(record["caller"]["cwd"].is_string());
    assert!(record["caller"]["command"].is_array());
}

#[test]
fn a_bound_lead_can_grant_its_own_sub() {
    allowed("grant", |b, id| {
        lead_command(b, &["grant", id, "lead:send"])
    });
}
#[test]
fn a_bound_lead_can_revoke_its_own_sub() {
    allowed("revoke", |b, id| lead_command(b, &["revoke", id]));
}
#[test]
fn a_bound_lead_can_release_its_own_sub() {
    allowed("release", |b, id| lead_command(b, &["release", id]));
}
#[test]
fn a_bound_lead_can_rekey_its_own_sub() {
    allowed("rekey", |b, id| {
        let mut c = lead_command(b, &["rekey", id, "--out"]);
        c.arg(b.home.path().join("replacement"));
        c
    });
}
#[test]
fn a_bound_lead_can_create_its_own_channel() {
    allowed("channel create", |b, _| {
        lead_command(b, &["channel", "create", "extra"])
    });
}
#[test]
fn a_bound_lead_can_remove_its_own_channel() {
    allowed("channel remove", |b, _| {
        lead_command(b, &["channel", "remove", "scratch"])
    });
}
#[test]
fn a_bound_lead_can_trim_its_own_channel() {
    allowed("trim", |b, _| lead_command(b, &["trim", "scratch", "2"]));
}
#[test]
fn a_bound_lead_can_inspect_its_own_board() {
    allowed("board status", |b, _| {
        lead_command(b, &["board", "status", "--json"])
    });
}
#[test]
fn a_bound_lead_cannot_stop_even_its_own_running_board() {
    let board = Fixture::new();
    board.start();
    let result = output(lead_command(&board, &["board", "stop"]));
    assert!(!result.status.success());
    assert_eq!(attempt(&board, "board stop")["allowed"], false);
    assert!(board.status()["run"].is_string());
}

#[test]
fn a_private_child_plan_cannot_promote_a_bound_lead_to_board_owner() {
    let board = Fixture::new();
    board.start();
    let request=json!({"operation":"fixture compound plan","name":"board","owner":false,"top":false,"confirmation":BOARD,"prompt":null,"plan":[],"actions":[{"config":board.config,"operation":"board stop","participant":"board","parameters":null}]}).to_string();
    let result = output(lead_command(
        &board,
        &["recipe", "__caller-check", &request],
    ));
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    let record = attempt(&board, "board stop");
    assert_eq!(record["allowed"], false);
    assert_eq!(record["caller"]["participant"], "lead");
    assert!(board.status()["run"].is_string());
}

#[test]
fn a_bound_lead_can_reissue_its_released_sub() {
    allowed("reissue", |b, id| {
        run(lead_command(b, &["release", id]));
        let mut command = lead_command(b, &["reissue", id, "--grant", "lead:send", "--out"]);
        command.arg(b.home.path().join("reissued"));
        command
    });
}

fn bounded(command: &mut Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("owner command did not refuse: {command:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn a_sub_cannot_open_the_owner_event_stream() {
    let board = Fixture::new();
    board.start();
    let (id, key) = own_sub(&board);
    let result = bounded(lead_command(&board, &["tail", "--json"]).env("MALAK_HANDOVER", key));
    assert!(!result.status.success());
    let entry = attempt(&board, "tail");
    assert_eq!(entry["allowed"], false);
    assert_eq!(entry["caller"]["participant"], id);
}

#[test]
fn a_bound_lead_can_open_its_own_event_stream() {
    let board = Fixture::new();
    board.start();
    let mut child = lead_command(&board, &["tail", "--json"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for_event("the audited tail authorisation", || {
        fs::read_to_string(board.state.join("launches/attempts.jsonl"))
            .ok()?
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|entry| entry["recipe"] == "tail" && entry["allowed"] == true)
    });
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(attempt(&board, "tail")["caller"]["participant"], "lead");
}

#[test]
fn scoped_metadata_returns_only_the_sub_and_its_granted_channels() {
    let board = Fixture::new();
    board.start();
    let (id, key) = own_sub(&board);
    run(lead_command(
        &board,
        &["channel", "create", "private-facts"],
    ));
    let inbox = format!("to/{id}");
    run(lead_command(
        &board,
        &["grant", &id, "lead:send", &format!("{inbox}:read,get,ack")],
    ));
    let mut command = lead_command(&board, &["recipe", "__board-status"]);
    command.env("MALAK_HANDOVER", key);
    let status: Value = serde_json::from_str(&run(command)).unwrap();
    assert_eq!(status["participants"].as_array().unwrap().len(), 1);
    assert_eq!(status["participants"][0]["id"], id);
    assert!(status["lead_session"].is_null());
    assert!(status["repair"].is_null());
    let channels = status["channels"].as_array().unwrap();
    assert!(
        channels
            .iter()
            .all(|channel| channel["name"] == "lead" || channel["name"] == inbox)
    );
    assert!(
        !channels
            .iter()
            .any(|channel| channel["name"] == "private-facts")
    );
    assert_eq!(
        attempt(&board, "recipe board status")["caller"]["participant"],
        id
    );
}

#[test]
fn foreign_metadata_exposes_only_the_callers_recorded_reader() {
    let (_top, home, receiving) = super::org::organisation();
    receiving.enrol("private-worker", &["lead:send"]);
    run(receiving.owner(&["channel", "create", "private-channel"]));
    let mut command = lead_command(&receiving, &["recipe", "__board-status"]);
    home.recipe_environment(&mut command);
    let shown: Value = serde_json::from_str(&run(command)).unwrap();
    let people = shown["participants"].as_array().unwrap();
    assert_eq!(people.len(), 1);
    assert_ne!(people[0]["id"], "lead");
    assert_ne!(people[0]["name"], "private-worker");
    assert!(shown["lead_session"].is_null());
    assert!(
        shown["channels"]
            .as_array()
            .unwrap()
            .iter()
            .all(|channel| channel["name"] != "private-channel")
    );
    let entry = attempt(&receiving, "recipe board status");
    assert_eq!(entry["allowed"], true);
    assert_eq!(entry["caller"]["home_board"], BOARD);
    assert_eq!(entry["caller"]["receiving_participant"], people[0]["id"]);
}

#[test]
fn a_foreign_lead_has_no_metadata_without_a_receiving_reader() {
    let home = Fixture::new();
    home.start();
    let other = home.sibling("other", "s2");
    other.start();
    let mut command = lead_command(&other, &["recipe", "__board-status"]);
    home.recipe_environment(&mut command);
    let result = output(command);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let entry = attempt(&other, "recipe board status");
    assert_eq!(entry["allowed"], false);
    assert_eq!(entry["caller"]["home_board"], BOARD);
}

#[test]
fn stop_all_checks_every_target_before_stopping_any_board() {
    let home = Fixture::new();
    home.start();
    let other = home.sibling("other", "s2");
    other.start();
    let result = output(lead_command(&home, &["board", "stop", "--all"]));
    assert!(!result.status.success());
    assert!(home.status()["run"].is_string());
    assert!(other.status()["run"].is_string());
    assert_eq!(attempt(&home, "board stop")["caller"]["home_board"], BOARD);
    assert_eq!(attempt(&other, "board stop")["allowed"], false);
    assert_eq!(attempt(&other, "board stop")["caller"]["home_board"], BOARD);
}

#[test]
fn a_sub_cannot_report_another_workers_exit() {
    let board = Fixture::new();
    board.start();
    let (id, key) = own_sub(&board);
    let path = board.home.path().join("result");
    fs::write(&path, "claimed result").unwrap();
    let mut command = lead_command(
        &board,
        &[
            "recipe",
            "__worker-exit",
            &id,
            "0",
            path.to_str().unwrap(),
            "",
        ],
    );
    command.env("MALAK_HANDOVER", key);
    assert!(!output(command).status.success());
    let entry = attempt(&board, "worker exit");
    assert_eq!(entry["allowed"], false);
    assert_eq!(entry["caller"]["participant"], id);
}

#[test]
fn worker_commands_do_not_inherit_registration_or_owner_permits() {
    let board = Fixture::new();
    board.start();
    run(board.worker_start(&[],&["sh","-ec","test -z \"${MALAK_CALLER_PERMIT+x}${MALAK_CALLER_PERMITS+x}${MALAK_CALLER_ACTION+x}${MALAK_CALLER_RUN+x}${MALAK_RECIPE_CALLER+x}${MALAK_OWNER_LAUNCH_TOKEN+x}\""]));
}

fn account_attempt(board: &Fixture, operation: &str) -> Value {
    fs::read_to_string(board.home.path().join(".malak/launches/attempts.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .rfind(|entry| entry["recipe"] == operation)
        .unwrap()
}

fn refuse_account(operation: &str) {
    let board = Fixture::new();
    board.start();
    let (id, key) = own_sub(&board);
    let mut command = lead_command(&board, &[operation, "--yes", "--dry-run"]);
    command.env("MALAK_HANDOVER", key);
    let (_master, slave) = terminal::terminal_pair(32, 180);
    command.stdin(slave);
    let result = output(command);
    assert!(!result.status.success());
    let entry = account_attempt(&board, operation);
    assert_eq!(entry["allowed"], false);
    assert_eq!(entry["caller"]["participant"], id);
    assert!(board.status()["run"].is_string());
}

#[test]
fn a_sub_cannot_upgrade_even_at_a_terminal_with_yes() {
    refuse_account("upgrade");
}
#[test]
fn a_sub_cannot_uninstall_even_at_a_terminal_with_yes() {
    refuse_account("uninstall");
}

#[test]
fn an_unseated_nonterminal_owner_cannot_upgrade() {
    let board = Fixture::new();
    board.start();
    let result = output(owner_actor::command(
        lead_command(&board, &["upgrade", "--yes", "--dry-run"]),
        None,
    ));
    assert!(!result.status.success());
    assert_eq!(account_attempt(&board, "upgrade")["allowed"], false);
    assert!(board.status()["run"].is_string());
}

#[test]
fn a_terminal_owner_can_review_a_local_upgrade_plan() {
    let board = Fixture::new();
    board.start();
    let before = board.status()["run"].clone();
    let mut command = lead_command(&board, &["upgrade", "--dry-run", "--path"]);
    command.arg(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap(),
    );
    run(owner_actor::command(command, Some("upgrade")));
    assert_eq!(account_attempt(&board, "upgrade")["allowed"], true);
    assert_eq!(board.status()["run"], before);
}

#[test]
fn a_terminal_owner_can_review_uninstall_without_removing_anything() {
    let board = Fixture::new();
    board.start();
    let before = board.status()["run"].clone();
    run(owner_actor::command(
        lead_command(&board, &["uninstall", "--dry-run"]),
        Some("uninstall"),
    ));
    assert_eq!(account_attempt(&board, "uninstall")["allowed"], true);
    assert_eq!(board.status()["run"], before);
    assert!(Path::new(MALAK).is_file());
}

#[test]
fn a_terminal_owner_can_inspect_offline_recovery() {
    let board = Fixture::new();
    board.start();
    run(board.owner(&["board", "stop"]));
    run(owner_actor::command(
        lead_command(&board, &["recover"]),
        Some(BOARD),
    ));
    let entry = attempt(&board, "recover");
    assert_eq!(entry["allowed"], true);
    assert!(entry["caller"]["participant"].is_null());
}

#[test]
fn private_config_creation_requires_the_terminal_owner() {
    let board = Fixture::new();
    let mut unattended = board.recipe("__board-config");
    unattended
        .args(["direct", "--create"])
        .env_remove("MALAK_HANDOVER");
    let result = output(unattended);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("typed confirmation"));
    let path = board.home.path().join(".malak/direct/board.toml");
    assert!(!path.exists());

    let mut create = board.recipe("__board-config");
    create.args(["direct", "--create"]);
    let shown = run(owner_actor::command(create, Some("direct")));
    assert_eq!(shown.trim(), path.to_str().unwrap());
    assert!(path.is_file());
    assert_eq!(account_attempt(&board, "create board")["allowed"], true);

    board.start();
    let (id, key) = own_sub(&board);
    let mut refused = board.recipe("__board-config");
    refused
        .args(["forbidden", "--create"])
        .env("MALAK_HANDOVER", key);
    assert_eq!(output(refused).status.code(), Some(2));
    assert!(
        !board
            .home
            .path()
            .join(".malak/forbidden/board.toml")
            .exists()
    );
    let entry = account_attempt(&board, "create board");
    assert_eq!(entry["allowed"], false);
    assert_eq!(entry["caller"]["participant"], id);
}

#[test]
fn a_sub_cannot_create_a_named_lead_board() {
    let board = Fixture::new();
    board.start();
    let (id, key) = own_sub(&board);
    let mut command = board.recipe("lead-up");
    command.arg("brand-new").env("MALAK_HANDOVER", key);
    assert!(!output(command).status.success());
    assert!(
        !board
            .home
            .path()
            .join(".malak/brand-new/board.toml")
            .exists()
    );
    let entry = account_attempt(&board, "lead-up");
    assert_eq!(entry["allowed"], false);
    assert_eq!(entry["caller"]["participant"], id);
}

#[test]
fn a_terminal_owner_creates_a_named_lead_with_one_confirmation() {
    let board = Fixture::new();
    let mut command = board.recipe("lead-up");
    command.arg("brand-new");
    let shown = run(owner_actor::command(command, Some("brand-new")));
    let folder = board.home.path().join(".malak/brand-new");
    assert!(folder.join("board.toml").is_file());
    assert!(folder.join("state/lead.handover").is_file());
    assert!(shown.contains("export MALAK_HANDOVER="));
    let entry = account_attempt(&board, "lead-up");
    assert_eq!(entry["allowed"], true);
    assert!(entry["caller"]["participant"].is_null());
}

#[test]
fn a_terminal_owner_creates_an_unclaimed_top_with_one_confirmation() {
    let board = Fixture::new();
    board.start();
    let mut command = board.recipe("org");
    command.args(["setup", BOARD]);
    run(owner_actor::command(command, Some("top")));
    let config = board.home.path().join(".malak/top/board.toml");
    assert!(config.is_file());
    let mut status = Command::new(MALAK);
    status
        .arg("--config")
        .arg(config)
        .args(["board", "status", "--json"]);
    board.recipe_environment(&mut status);
    let status: Value =
        serde_json::from_str(&run(owner_actor::command(status, Some("top")))).unwrap();
    assert!(status["lead_session"].is_null());
}

#[test]
fn an_unseated_owner_starts_a_new_board_without_a_terminal_or_prompt() {
    let board = Fixture::new();
    let result = output(owner_actor::command(
        lead_command(&board, &["board", "start", "--detach"]),
        None,
    ));
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    let audit = board.home.path().join(".malak/launches/attempts.jsonl");
    let entries = fs::read_to_string(audit).unwrap();
    assert!(
        entries
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|entry| entry["recipe"] == "board start"
                && entry["allowed"] == true
                && entry["caller"]["participant"].is_null())
    );
}

#[test]
fn concurrent_unprompted_starts_cannot_reuse_the_fresh_state_exception() {
    let board = Fixture::new();
    let start =
        || owner_actor::command(lead_command(&board, &["board", "start", "--detach"]), None);
    let first = start()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let second = start()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let results = [
        first.wait_with_output().unwrap(),
        second.wait_with_output().unwrap(),
    ];
    assert_eq!(
        results
            .iter()
            .filter(|result| result.status.success())
            .count(),
        1,
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .filter(|result| !result.status.success())
            .all(|result| result.status.code() == Some(2))
    );
    assert!(board.status()["run"].is_string());
}

#[test]
fn an_existing_state_path_cannot_use_the_new_board_prompt_exception() {
    let board = Fixture::new();
    fs::create_dir(&board.state).unwrap();
    fs::set_permissions(&board.state, fs::Permissions::from_mode(0o700)).unwrap();
    let result = output(owner_actor::command(
        lead_command(&board, &["board", "start", "--detach"]),
        None,
    ));
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("interactive terminal"));
    assert_eq!(attempt(&board, "board start")["allowed"], false);
    assert!(
        !board
            .state
            .join(malak_core::OwnerCredential::FILE_NAME)
            .exists()
    );
}

#[test]
fn a_seated_lead_cannot_use_a_fresh_board_prompt_exception() {
    let home = Fixture::new();
    home.start();
    let target = home.sibling("fresh-target", "d2");
    let mut command = lead_command(&target, &["board", "start", "--detach"]);
    home.recipe_environment(&mut command);
    let result = output(command);
    assert_eq!(result.status.code(), Some(2));
    let records =
        fs::read_to_string(home.home.path().join(".malak/launches/attempts.jsonl")).unwrap();
    assert!(
        records
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|entry| entry["recipe"] == "board start"
                && entry["allowed"] == false
                && entry["caller"]["participant"] == "lead")
    );
    assert!(!target.state.exists());
}

#[test]
fn an_unseated_owner_can_preview_upgrade_without_a_terminal_when_no_board_runs() {
    let board = Fixture::new();
    let mut command = lead_command(&board, &["upgrade", "--dry-run", "--path"]);
    command.arg(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap(),
    );
    let result = output(owner_actor::command(command, None));
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    assert_eq!(account_attempt(&board, "upgrade")["allowed"], true);
}
