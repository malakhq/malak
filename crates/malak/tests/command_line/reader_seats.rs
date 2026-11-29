//! The CLI reader marker is durable by ID and cannot grant worker authority.

use super::*;
use serde_json::json;
use std::fs;

fn enrol(board: &Fixture, rules: &[&str]) -> Value {
    let mut command = board.owner_command(&["enrol", "reader", "--reader-seat", "--json", "--out"]);
    command.arg(board.socket.path().join("reader"));
    for rule in rules {
        command.args(["--grant", rule]);
    }
    serde_json::from_str(&run(&mut command)).unwrap()
}

fn end_claim(board: &Fixture, id: &str) {
    let mut holder = Command::new("sleep").arg("30").spawn().unwrap();
    run(board
        .owner_command(&["rekey", id, "--session", &holder.id().to_string(), "--out"])
        .arg(board.socket.path().join("ended")));
    holder.kill().unwrap();
    holder.wait().unwrap();
    // Capture the baseline only after the board's asynchronous end notice.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if board.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|person| person["id"] == id && person["claim"]["state"] == "ended")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "session did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_reader_enrolment_is_classified_by_participant_id() {
    let mut board = Fixture::new();
    let result = enrol(&board, &["rail:read,get"]);
    board.restart();
    let ids: Value = serde_json::from_slice(
        &fs::read(board.socket.path().join("st/reader-seats.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(ids, json!([result["id"]]));
}

#[test]
fn a_reader_cannot_be_enrolled_with_worker_sends() {
    let board = Fixture::new();
    let output = board
        .owner_command(&[
            "enrol",
            "reader",
            "--reader-seat",
            "--grant",
            "to/*:send",
            "--out",
        ])
        .arg(board.socket.path().join("reader"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("reader grants only"));
    assert_eq!(board.status()["participants"].as_array().unwrap().len(), 1);
}

#[test]
fn a_fresh_reader_never_reuses_an_ended_workers_name() {
    let board = Fixture::new();
    let mut command = board.owner_command(&[
        "enrol",
        "reader",
        "--json",
        "--grant",
        "**:send,read,get,ack",
        "--out",
    ]);
    command.arg(board.socket.path().join("worker"));
    let receipt: Value = serde_json::from_str(&run(&mut command)).unwrap();
    let id = receipt["id"].as_str().unwrap();
    end_claim(&board, id);
    let before = board.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap()
        .clone();
    let output = board
        .owner_command(&[
            "enrol",
            "reader",
            "--reader-seat",
            "--json",
            "--session",
            &std::process::id().to_string(),
            "--grant",
            "**:get",
            "--out",
        ])
        .arg(board.socket.path().join("fresh-reader"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires an unused name"));
    let after = board.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap()
        .clone();
    assert_eq!(before["fingerprint"], after["fingerprint"]);
    assert_eq!(before["grant"], after["grant"]);
    assert_eq!(before["claim"], after["claim"]);
    assert!(!board.socket.path().join("fresh-reader").exists());
}

#[test]
fn a_fresh_reader_never_adopts_another_classified_reader() {
    let board = Fixture::new();
    let receipt = enrol(&board, &["rail:read,get"]);
    let id = receipt["id"].as_str().unwrap();
    end_claim(&board, id);
    let before = board.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap()["fingerprint"]
        .clone();
    let output = board
        .owner_command(&[
            "enrol",
            "reader",
            "--reader-seat",
            "--json",
            "--session",
            &std::process::id().to_string(),
            "--grant",
            "**:get",
            "--out",
        ])
        .arg(board.socket.path().join("another-reader"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires an unused name"));
    assert_eq!(
        before,
        board.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == id)
            .unwrap()["fingerprint"]
    );
}

#[test]
fn an_invalid_reader_grant_revokes_the_seat() {
    let board = Fixture::new();
    let result = enrol(&board, &["lead:send"]);
    let id = result["id"].as_str().unwrap();
    let output = board
        .owner_command(&["grant", id, "to/*:send"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("seat was revoked"));
    assert_eq!(
        board.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == id)
            .unwrap()["revoked"],
        true
    );
}

#[test]
fn rekey_keeps_the_reader_classification_without_a_flag() {
    let board = Fixture::new();
    let result = enrol(&board, &["rail:read,get"]);
    let id = result["id"].as_str().unwrap();
    run(board
        .owner_command(&["rekey", id, "--out"])
        .arg(board.socket.path().join("replacement")));
    let output = board
        .owner_command(&["grant", id, "lead:send", "top/ramp:send", "top/leads:send"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("seat was revoked"));
}

#[test]
fn a_reader_can_receive_exact_candidate_grants() {
    let board = Fixture::new();
    let result = enrol(&board, &["lead:send"]);
    let id = result["id"].as_str().unwrap();
    run(&mut board.owner_command(&[
        "grant",
        id,
        "lead:send",
        "questions:send,read,get",
        "top/ramp:send,read,get",
        "rail:read,get",
        "briefs:read,get",
        "calls:read,get",
        &format!("to/{id}:read,get,ack"),
    ]));
    assert_eq!(
        board.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == id)
            .unwrap()["revoked"],
        false
    );
}
