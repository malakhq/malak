//! Reserved message IDs, explicit reissue and caller permission cases.

use super::*;

#[test]
fn worker_cannot_preempt_its_exit_report_id() {
    let board = Fixture::new();
    board.start();
    let script = r#"
import json, os, subprocess, sys
malak, config = sys.argv[1:]
status = json.loads(subprocess.check_output([malak, '--config', config, 'recipe', '__board-status']))
worker = next(person for person in status['participants'] if person['id'] == os.environ['MALAK_PARTICIPANT_ID'])
issued = next(event['at_ms'] for event in reversed(worker['claim']['history']) if event['event'] == 'issued')
identifier = f"claim-{worker['id']}-{issued}-ended"
result = subprocess.run([malak, '--config', config, 'send', '--id', identifier, 'lead', 'Unrelated worker note'], capture_output=True)
print('preempt attempt exit:', result.returncode)
"#;
    let mut launch = board.recipe("worker-start");
    launch.args([
        "collision",
        "--board",
        BOARD,
        "--no-watcher",
        "--",
        "xargs",
        "-0",
        "python3",
        "-c",
        script,
        MALAK,
    ]);
    launch.arg(&board.config);

    let result = output(launch);

    let diagnostic = String::from_utf8_lossy(&result.stderr);
    let worker_error = diagnostic
        .lines()
        .find_map(|line| line.trim().strip_prefix("Worker stderr").map(str::trim))
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default();
    assert!(
        result.status.success(),
        "a worker message blocked the genuine exit report: {diagnostic}\n{worker_error}"
    );
}

fn fresh_session_enrolment_cannot_inherit_old_grants(released: bool) {
    use malak::{Action, Grant};
    use malak_core::{LocalClient, OwnerCredential};
    use malak_transport_unix::UnixTransport;
    use std::sync::Arc;

    let board = Fixture::new();
    board.start();
    let mut previous = RunningWorker(Command::new("sleep").arg("120").spawn().unwrap());
    let old_pid = previous.0.id().to_string();
    let mut first = board.owner(&[
        "enrol",
        "reusable",
        "--session",
        &old_pid,
        "--grant",
        "**:send,read,get,ack,create",
        "--out",
    ]);
    first.arg(board.home.path().join("old.handover"));
    run(first);
    let expected_state = if released {
        let pid = std::process::id().to_string();
        let mut bind = board.owner(&["rekey", "lead", "--session", &pid, "--out"]);
        bind.arg(board.state.join("lead.handover"));
        run(bind);
        run(board.owner(&["release", "reusable"]));
        "released"
    } else {
        previous.0.kill().unwrap();
        previous.0.wait().unwrap();
        "ended"
    };
    wait_for_event("the prior enrolment to stop being bound", || {
        (participant(&board.status(), "reusable")["claim"]["state"] == expected_state).then_some(())
    });
    let mut requested = Grant::default();
    requested.allow("lead".parse().unwrap(), [Action::Send]);
    // Deliberately exercise the owner protocol on our disposable fixture:
    // a CLI-only allocation lock cannot resolve the core's fresh-ENROL gap.
    let credential = OwnerCredential::read(&board.state).unwrap();
    let mut owner = LocalClient::owner(Arc::new(UnixTransport::default()), credential).unwrap();
    let destination = board.home.path().join("new.handover");

    let result = owner.enrol_with_session(
        "reusable",
        &requested,
        destination.to_str().unwrap(),
        None,
        None,
        Some(std::process::id()),
    );
    let after = participant(&board.status(), "reusable")["grant"].clone();

    assert!(
        result.is_err() || after == json!([null, [["lead", 1]]]),
        "fresh ENROL after {expected_state} succeeded with unrequested old grants: {after}"
    );
}

#[test]
fn fresh_enrolment_cannot_inherit_an_ended_participants_grants() {
    fresh_session_enrolment_cannot_inherit_old_grants(false);
}

#[test]
fn fresh_enrolment_cannot_inherit_a_released_participants_grants() {
    fresh_session_enrolment_cannot_inherit_old_grants(true);
}

#[test]
fn explicit_reissue_replaces_the_complete_grant_and_records_its_caller() {
    let board = Fixture::new();
    board.start();
    board.enrol("reusable", &["**:send,read,get,ack,create"]);
    let before = board.status();
    let id = participant(&before, "reusable")["id"].as_str().unwrap();
    let mut command = board.owner(&["reissue", "reusable", "--grant", "lead:send", "--out"]);
    command.arg(board.home.path().join("replacement"));
    board.recipe_environment(&mut command);

    run(command);

    let after = board.status();
    let person = participant(&after, "reusable");
    assert_eq!(person["id"], id);
    assert_eq!(person["grant"], json!([null, [["lead", 1]]]));
    let entries = fs::read_to_string(board.state.join("launches/attempts.jsonl")).unwrap();
    let entry = entries
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["recipe"] == "reissue")
        .unwrap();
    assert_eq!(entry["allowed"], true);
    assert_eq!(entry["caller"]["participant"], "lead");
    assert!(entry["caller"]["session"]["pid"].is_u64());
}

#[test]
fn an_ended_guest_is_reused_through_explicit_reissue() {
    ended_guest_reissue(false);
}

#[test]
fn a_confirmed_owner_can_reissue_an_ended_guest_without_another_prompt() {
    ended_guest_reissue(true);
}

fn ended_guest_reissue(owner: bool) {
    let board = Fixture::new();
    board.start();
    let mut session = RunningWorker(Command::new("sleep").arg("120").spawn().unwrap());
    let handover = board.home.path().join("guest");
    let mut command = board.recipe("guest");
    command.args(["sender", "--out"]).arg(&handover);
    command.args(["--session", &session.0.id().to_string()]);
    run(if owner {
        owner_actor::command(command, Some(BOARD))
    } else {
        command
    });
    let before = board.status();
    let id = participant(&before, "sender")["id"].clone();
    session.0.kill().unwrap();
    session.0.wait().unwrap();
    wait_for_event("the guest session to end", || {
        (participant(&board.status(), "sender")["claim"]["state"] == "ended").then_some(())
    });
    let mut command = board.recipe("guest");
    command.args(["sender", "--out"]).arg(&handover);
    command.args(["--session", &std::process::id().to_string()]);

    run(if owner {
        owner_actor::command(command, Some(BOARD))
    } else {
        command
    });

    let after = board.status();
    assert_eq!(participant(&after, "sender")["id"], id);
    assert_eq!(participant(&after, "sender")["claim"]["state"], "bound");
    let entries = fs::read_to_string(board.state.join("launches/attempts.jsonl")).unwrap();
    assert!(
        entries
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["recipe"] == "reissue")
    );
}

#[test]
fn a_sub_cannot_reissue_through_the_owner_cli() {
    let board = Fixture::new();
    board.start();
    let handover = board.enrol("sub", &["lead:send"]);
    let before = participant(&board.status(), "sub")["fingerprint"].clone();
    let destination = board.home.path().join("replacement");
    let mut command = board.owner(&[
        "reissue",
        "sub",
        "--grant",
        "**:send,read,get,ack,create",
        "--out",
    ]);
    command.arg(&destination);
    board.recipe_environment(&mut command);
    command.env("MALAK_HANDOVER", handover);

    let result = output(command);

    assert!(!result.status.success());
    assert!(!destination.exists());
    assert_eq!(participant(&board.status(), "sub")["fingerprint"], before);
}
