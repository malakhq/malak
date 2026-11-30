//! A process selects its own seat before any default.
use super::*;

fn refused(output: std::process::Output, text: &str) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(text),
        "{output:?}"
    );
}

#[test]
fn explicit_seat_precedes_the_environment() {
    let board = Fixture::new();
    let (_, worker) = board.enrol("worker");
    let output = board
        .owner_command(&["send", "lead", "from worker", "--seat"])
        .arg(&worker)
        .env("MALAK_SEAT", board.socket.path().join("missing"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let message = messages(&call(&board.lead(), &["read", "--json", "lead"])).remove(0);
    assert_eq!(message["sender_name"], "worker");
}

#[test]
fn environment_seat_precedes_the_bound_lead_default() {
    let board = Fixture::new();
    let (_, worker) = board.enrol("worker");
    board.bind_own_lead();
    run(board
        .owner_command(&["send", "lead", "from worker"])
        .env("MALAK_SEAT", worker));
    // Board notices can arrive on `lead` after this message, so find it by text.
    let message = messages(&call(&board.lead(), &["read", "--json", "lead"]))
        .into_iter()
        .find(|message| message["text"] == "from worker")
        .expect("the worker's message is on lead");
    assert_eq!(message["sender_name"], "worker");
}

#[test]
fn a_bound_lead_uses_its_own_board_default() {
    let board = Fixture::new();
    board.bind_own_lead();
    let output = board
        .without_seat(&["send", "lead", "bound default"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn an_unbound_lead_file_is_never_a_default() {
    let board = Fixture::new();
    refused(
        board
            .without_seat(&["send", "lead", "unbound"])
            .output()
            .unwrap(),
        "which seat are you? use --seat",
    );
}

#[test]
fn another_sessions_lead_is_never_a_default() {
    let board = Fixture::new();
    let mut session = Command::new("sleep").arg("30").spawn().unwrap();
    session_binding::bind_lead_to(&board, session.id());
    let output = board
        .without_seat(&["send", "lead", "foreign session"])
        .output()
        .unwrap();
    session.kill().unwrap();
    session.wait().unwrap();
    refused(output, "which seat are you? use --seat");
}

#[test]
fn a_missing_explicit_seat_does_not_fall_back() {
    let board = Fixture::new();
    board.bind_own_lead();
    let output = board
        .owner_command(&[
            "--seat",
            "/nonexistent/malak.seat",
            "send",
            "lead",
            "no fallback",
        ])
        .env("MALAK_SEAT", board.lead())
        .output()
        .unwrap();
    refused(output, "no seat file at /nonexistent/malak.seat");
}

#[test]
fn a_missing_environment_seat_does_not_fall_back() {
    let board = Fixture::new();
    board.bind_own_lead();
    refused(
        board
            .owner_command(&["send", "lead", "no fallback"])
            .env("MALAK_SEAT", "/nonexistent/malak.seat")
            .output()
            .unwrap(),
        "no seat file at /nonexistent/malak.seat",
    );
}

#[test]
fn a_seat_for_another_config_names_both_boards() {
    let home = Fixture::new();
    let other = Fixture::new();
    let output = other
        .owner_command(&["send", "lead", "wrong", "--seat"])
        .arg(home.lead())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let reason = String::from_utf8_lossy(&output.stderr);
    assert!(
        reason.contains(home.socket.path().to_str().unwrap()),
        "{reason}"
    );
    assert!(
        reason.contains(other.socket.path().to_str().unwrap()),
        "{reason}"
    );
}

#[test]
fn the_old_environment_names_the_replacement() {
    let board = Fixture::new();
    refused(
        board
            .owner_command(&["read", "lead"])
            .env("MALAK_HANDOVER", board.lead())
            .output()
            .unwrap(),
        "MALAK_HANDOVER was renamed; use MALAK_SEAT",
    );
}

#[test]
fn the_old_flag_names_the_replacement() {
    refused(
        Command::new(MALAK)
            .args(["--handover", "old", "read", "lead"])
            .output()
            .unwrap(),
        "use --seat",
    );
}

#[test]
fn a_bound_sub_without_a_selector_cannot_take_the_lead_default() {
    let board = Fixture::new();
    run(board
        .owner_command(&[
            "enrol",
            "bound-sub",
            "--session",
            &std::process::id().to_string(),
            "--out",
        ])
        .arg(board.socket.path().join("sub.seat")));
    refused(
        board
            .without_seat(&["send", "lead", "no default"])
            .output()
            .unwrap(),
        "which seat are you? use --seat",
    );
}

#[test]
fn an_owner_reader_with_another_board_names_both_boards() {
    let home = Fixture::new();
    let other = Fixture::new();
    let reader = home.socket.path().join("owner-reader.seat");
    run(home
        .owner_command(&[
            "enrol",
            "owner-reader",
            "--reader-seat",
            "--grant",
            "**:get",
            "--session",
            &std::process::id().to_string(),
            "--out",
        ])
        .arg(&reader));
    let output = Command::new(MALAK)
        .env("HOME", other.socket.path())
        .env("MALAK_BOARD_HOME", other.socket.path().join(".malak"))
        .env("MALAK_SEAT", &reader)
        .args([
            "--board",
            &crate_board_name(&other.config),
            "get",
            "lead",
            "1",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let reason = String::from_utf8_lossy(&output.stderr);
    assert!(
        reason.contains(home.socket.path().to_str().unwrap()),
        "{reason}"
    );
    assert!(
        reason.contains(other.socket.path().to_str().unwrap()),
        "{reason}"
    );
}

#[test]
fn an_unrecorded_old_file_extension_works_with_explicit_seat() {
    let board = Fixture::new();
    let (_, worker) = board.enrol("legacy");
    let old = worker.with_extension("handover");
    std::fs::rename(worker, &old).unwrap();
    let output = board
        .owner_command(&["--seat"])
        .arg(old)
        .args(["send", "lead", "explicit legacy path"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn an_invalid_environment_seat_does_not_fall_back() {
    let board = Fixture::new();
    board.bind_own_lead();
    let invalid = board.socket.path().join("invalid.seat");
    std::fs::write(&invalid, b"invalid fixture").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&invalid, std::fs::Permissions::from_mode(0o600)).unwrap();
    refused(
        board
            .owner_command(&["send", "lead", "no fallback"])
            .env("MALAK_SEAT", invalid)
            .output()
            .unwrap(),
        "invalid seat file",
    );
}

#[test]
fn a_bound_lead_can_watch_without_an_environment_selector() {
    let board = Fixture::new();
    board.bind_own_lead();
    call(&board.lead(), &["read", "--ack", "lead"]);
    let output = board
        .without_seat(&[
            "mailbox",
            "--plain",
            "--for",
            "lead",
            "--next",
            "--timeout",
            "1",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
