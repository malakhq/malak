//! Configurable CLI slot limits, including reader exemptions and reactivation.

use super::*;
use serde_json::json;
use std::{fs, io::Write};
use std::{os::unix::fs::PermissionsExt, process::Output};

fn limit(board: &Fixture, sub: usize) {
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(&board.config)
        .unwrap();
    writeln!(config, "[board.active_limits]\nsub = {sub}").unwrap();
}

fn enrol(board: &Fixture, name: &str) -> Output {
    board
        .owner_command(&["enrol", name, "--json", "--out"])
        .arg(board.socket.path().join(name))
        .output()
        .unwrap()
}

#[test]
fn a_standalone_board_refuses_activation_past_its_configured_sub_limit() {
    let board = Fixture::new();
    limit(&board, 1);
    assert!(enrol(&board, "first").status.success());
    let refused = enrol(&board, "second");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("active sub limit reached: 1 of 1"));
}

#[test]
fn revocation_frees_a_sub_slot() {
    let board = Fixture::new();
    limit(&board, 1);
    let first: Value = serde_json::from_slice(&enrol(&board, "first").stdout).unwrap();
    run(&mut board.owner_command(&["revoke", first["id"].as_str().unwrap()]));
    assert!(enrol(&board, "second").status.success());
}

#[test]
fn reader_enrolment_and_rekey_stay_exempt_at_a_full_sub_limit() {
    let board = Fixture::new();
    limit(&board, 0);
    let output = board
        .owner_command(&[
            "enrol",
            "reader",
            "--reader-seat",
            "--grant",
            "rail:read,get",
            "--json",
            "--out",
        ])
        .arg(board.socket.path().join("reader"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let reader: Value = serde_json::from_slice(&output.stdout).unwrap();
    run(board
        .owner_command(&["rekey", reader["id"].as_str().unwrap(), "--out"])
        .arg(board.socket.path().join("replacement")));
    assert!(!enrol(&board, "sub").status.success());
}

#[test]
fn finished_subs_free_their_slot_but_rekey_cannot_reactivate_past_the_limit() {
    let board = Fixture::new();
    limit(&board, 1);
    let first: Value = serde_json::from_slice(&enrol(&board, "first").stdout).unwrap();
    let id = first["id"].as_str().unwrap();
    // The stock launcher's verified, owner-only completion reference.
    let directory = board.socket.path().join("st/launches");
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let path = directory.join(format!("{id}.json"));
    fs::write(
        &path,
        json!({"id":id,"phase":"complete","report":{"sent_at":[4_000_000_000u64,0]}}).to_string(),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(enrol(&board, "second").status.success());
    let output = board
        .owner_command(&["rekey", id, "--out"])
        .arg(board.socket.path().join("again"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("active sub limit reached"));
}

#[test]
fn organisation_scope_without_a_roster_is_refused() {
    let board = Fixture::new();
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(&board.config)
        .unwrap();
    writeln!(config, "[board.active_limits]\nsub_scope = 'organisation'").unwrap();
    let output = enrol(&board, "sub");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires an organisation roster"));
}

#[test]
fn the_twenty_first_standalone_sub_is_refused_by_default() {
    let board = Fixture::new();
    for index in 0..20 {
        assert!(enrol(&board, &format!("worker-{index}")).status.success());
    }
    let refused = enrol(&board, "worker-last");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("20 of 20"));
}

#[test]
fn concurrent_enrolments_cannot_overfill_one_sub_slot() {
    let board = Fixture::new();
    limit(&board, 1);
    let mut first = board.owner_command(&["enrol", "first", "--out"]);
    first.arg(board.socket.path().join("first"));
    let mut second = board.owner_command(&["enrol", "second", "--out"]);
    second.arg(board.socket.path().join("second"));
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
    let allowed = usize::from(first.wait().unwrap().success())
        + usize::from(second.wait().unwrap().success());
    assert_eq!(allowed, 1);
}

#[test]
fn every_cli_enrol_takes_activation_before_the_reader_registry() {
    use malak_fs::Directory;
    use nix::fcntl::OFlag;
    for reader in [false, true] {
        let board = Fixture::new();
        let state = Directory::open(&board.socket.path().join("st")).unwrap();
        let activation = state
            .open_file("active-limits.lock", OFlag::O_RDWR | OFlag::O_CREAT)
            .unwrap();
        activation.lock().unwrap();
        let registry = state
            .open_file("reader-seats.lock", OFlag::O_RDWR | OFlag::O_CREAT)
            .unwrap();
        let mut command = board.owner_command(&["enrol", "waiting", "--out"]);
        command.arg(board.socket.path().join("waiting"));
        if reader {
            command.arg("--reader-seat");
        }
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert!(child.try_wait().unwrap().is_none());
        assert!(
            registry.try_lock().is_ok(),
            "enrol held the reader registry while waiting for activation"
        );
        drop(registry);
        drop(activation);
        assert!(child.wait().unwrap().success());
    }
}
