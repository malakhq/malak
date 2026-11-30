use super::*;
use malak_core::{SessionClaim, inspect_session_claim};
use std::io::Write;
use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt};

fn stop(board: &mut Fixture) {
    run(&mut board.owner_command(&["board", "stop"]));
    assert!(board.board.wait().unwrap().success());
}

fn recovery(board: &Fixture) -> Command {
    let mut command = Command::new(MALAK);
    command
        .arg("--config")
        .arg(&board.config)
        .arg("recover")
        .env("HOME", board.socket.path())
        .env("MALAK_BOARD_HOME", board.socket.path().join(".malak"))
        .env_remove("MALAK_SEAT");
    command
}

#[test]
fn offline_bound_lead_cannot_confirm_recovery_after_clearing_its_seat() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    stop(&mut board);
    let (mut input, terminal) = terminal::terminal_pair(25, 100);
    writeln!(input, "{}", crate_board_name(&board.config)).unwrap();

    let result = recovery(&board).stdin(terminal).output().unwrap();

    let errors = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(errors.contains("owner-only"), "{errors}");
    assert!(
        errors.contains(&crate_board_name(&board.config)),
        "{errors}"
    );
    assert!(!errors.contains("Type "), "{errors}");
    let audit = fs::read_to_string(board.socket.path().join("st/launches/attempts.jsonl")).unwrap();
    let last: Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(last["caller"]["participant"], "lead");
    assert_eq!(last["allowed"], false);
}

#[test]
fn unseated_owner_can_still_confirm_offline_recovery() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    stop(&mut board);

    let result = owner_actor::command(recovery(&board), Some(&crate_board_name(&board.config)))
        .output()
        .unwrap();

    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("No stopped channels."));
}

fn own_session() -> malak_core::ProcessIdentity {
    malak_transport_unix::process_identity(std::process::id()).unwrap()
}

fn stored(board: &Fixture) -> SessionClaim {
    inspect_session_claim(board.socket.path().join("st"), own_session())
}

fn tear_claim_journal(board: &Fixture) {
    fs::OpenOptions::new()
        .append(true)
        .open(board.socket.path().join("st/entries-00000000000000000001"))
        .unwrap()
        .write_all(b"\0\x03x")
        .unwrap();
}

#[test]
fn torn_claim_journal_is_unknown() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    stop(&mut board);
    tear_claim_journal(&board);

    assert_eq!(stored(&board), SessionClaim::Unknown);
}

#[test]
fn unknown_offline_claims_refuse_recovery_before_confirmation() {
    let mut board = Fixture::new();
    stop(&mut board);
    tear_claim_journal(&board);
    let before = snapshot(board.socket.path());

    let result = owner_actor::command(recovery(&board), Some(&crate_board_name(&board.config)))
        .output()
        .unwrap();

    let errors = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    for text in [
        "session claims are unknown",
        &crate_board_name(&board.config),
        "start the board",
        "terminal not bound to a seat",
    ] {
        assert!(errors.contains(text), "{errors}");
    }
    assert!(!errors.contains("Type "), "{errors}");
    // Only the caller audit may change; recovery never reaches the store.
    let after = snapshot(board.socket.path());
    for (name, original) in before {
        if !name.starts_with("st/launches") {
            assert_eq!(
                after.get(&name),
                Some(&original),
                "{} changed",
                name.display()
            );
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Stored {
    modified: (i64, i64),
    bytes: Vec<u8>,
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Stored> {
    fn visit(root: &Path, path: &Path, files: &mut BTreeMap<PathBuf, Stored>) {
        let metadata = path.symlink_metadata().unwrap();
        files.insert(
            path.strip_prefix(root).unwrap().to_owned(),
            Stored {
                modified: (metadata.mtime(), metadata.mtime_nsec()),
                bytes: if metadata.is_file() {
                    fs::read(path).unwrap()
                } else {
                    Vec::new()
                },
            },
        );
        if metadata.is_dir() {
            for child in fs::read_dir(path).unwrap() {
                visit(root, &child.unwrap().path(), files);
            }
        }
    }
    let mut files = BTreeMap::new();
    for name in ["st", "messages"] {
        let path = root.join(name);
        if path.exists() {
            visit(root, &path, &mut files);
        }
    }
    files
}

#[test]
fn offline_claim_inspection_preserves_all_bytes_mtimes_and_names() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    stop(&mut board);
    let before = snapshot(board.socket.path());

    assert_eq!(stored(&board), SessionClaim::Bound("lead".parse().unwrap()));

    assert_eq!(snapshot(board.socket.path()), before);
}

#[test]
fn offline_participant_inventory_preserves_all_bytes_mtimes_and_names() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    board.enrol("alice");
    stop(&mut board);
    let before = snapshot(board.socket.path());

    malak_core::inspect_participants(board.socket.path().join("st")).unwrap();

    assert_eq!(snapshot(board.socket.path()), before);
}

#[test]
fn offline_participant_inventory_matches_saved_public_authority() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    let (alice, _) = board.enrol("alice");
    let id = alice.strip_prefix("to/").unwrap();
    run(board
        .owner_command(&["rekey", id, "--out"])
        .arg(board.socket.path().join("alice-replaced.seat")));
    let expected = board.status();
    stop(&mut board);

    let actual = malak_core::inspect_participants(board.socket.path().join("st")).unwrap();

    assert_eq!(
        actual.len(),
        expected["participants"].as_array().unwrap().len()
    );
    for person in actual {
        let saved = expected["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|saved| saved["id"] == person.id.as_str())
            .unwrap();
        assert_eq!(saved["name"], person.name.as_str());
        assert_eq!(saved["fingerprint"].as_str(), person.fingerprint.as_deref());
        assert_eq!(saved["revoked"].as_bool(), Some(person.revoked));
        assert_eq!(person.connections, 0);
        assert_eq!(
            saved["claim"]["state"].as_str(),
            person.claim.as_ref().map(|claim| claim.state.as_str())
        );
    }
}

#[test]
fn offline_participant_inventory_does_not_omit_revoked_participants() {
    let mut board = Fixture::new();
    let (alice, _) = board.enrol("alice");
    let id = alice.strip_prefix("to/").unwrap();
    run(&mut board.owner_command(&["revoke", id]));
    stop(&mut board);

    let people = malak_core::inspect_participants(board.socket.path().join("st")).unwrap();

    let alice = people
        .iter()
        .find(|person| person.id.as_str() == id)
        .unwrap();
    assert!(alice.revoked);
    assert!(alice.fingerprint.is_none());
}

#[test]
fn torn_participant_inventory_is_unknown() {
    let mut board = Fixture::new();
    stop(&mut board);
    tear_claim_journal(&board);

    assert!(malak_core::inspect_participants(board.socket.path().join("st")).is_err());
}

#[test]
fn missing_participant_inventory_creates_nothing() {
    let home = BoardHome::new();
    let missing = home.path().join("missing");

    assert!(malak_core::inspect_participants(&missing).is_err());
    assert!(!missing.exists());
}

#[test]
fn offline_sub_claim_refuses_owner_fallback() {
    let mut board = Fixture::new();
    let (inbox, _) = board.enrol("alice");
    let id = inbox.strip_prefix("to/").unwrap();
    run(board
        .owner_command(&[
            "rekey",
            id,
            "--session",
            &std::process::id().to_string(),
            "--out",
        ])
        .arg(board.socket.path().join("alice-reissued.seat")));
    stop(&mut board);

    let result = recovery(&board).output().unwrap();

    assert_eq!(stored(&board), SessionClaim::Bound(id.parse().unwrap()));
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("a sub Seat cannot perform owner operations")
    );
}

#[test]
fn released_offline_claim_does_not_bind_the_session() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    let mut release = Command::new(MALAK);
    release
        .arg("--config")
        .arg(&board.config)
        .args(["release", "lead"])
        .env("HOME", board.socket.path())
        .env_remove("MALAK_SEAT");
    run(&mut owner_actor::command(release, Some("lead")));
    stop(&mut board);

    assert_eq!(stored(&board), SessionClaim::Unbound);
}

#[test]
fn revoked_offline_claim_does_not_bind_the_session() {
    let mut board = Fixture::new();
    let (inbox, _) = board.enrol("alice");
    let id = inbox.strip_prefix("to/").unwrap();
    run(board
        .owner_command(&[
            "rekey",
            id,
            "--session",
            &std::process::id().to_string(),
            "--out",
        ])
        .arg(board.socket.path().join("alice-reissued.seat")));
    run(&mut board.owner_command(&["revoke", id]));
    stop(&mut board);

    assert_eq!(stored(&board), SessionClaim::Unbound);
}

#[test]
fn offline_claim_inspection_includes_archived_claims() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    stop(&mut board);
    compact(&board);
    let before = snapshot(board.socket.path());

    assert_eq!(stored(&board), SessionClaim::Bound("lead".parse().unwrap()));

    assert_eq!(snapshot(board.socket.path()), before);
}

fn compact(board: &Fixture) {
    let loaded = malak_journal::StateFolder::acquire_existing(board.socket.path().join("st"))
        .unwrap()
        .inspect()
        .unwrap();
    let archive = loaded.archive_payload().unwrap();
    let mut writer = loaded.activate().unwrap();
    writer.compact(&archive).unwrap();
    drop(writer);
}

#[test]
fn offline_participant_inventory_includes_archived_authority() {
    let mut board = Fixture::new();
    let (alice, _) = board.enrol("alice");
    let id = alice.strip_prefix("to/").unwrap();
    let expected = board.status();
    stop(&mut board);
    compact(&board);
    let before = snapshot(board.socket.path());

    let people = malak_core::inspect_participants(board.socket.path().join("st")).unwrap();

    let alice = people
        .iter()
        .find(|person| person.id.as_str() == id)
        .unwrap();
    let expected = expected["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap();
    assert_eq!(
        alice.fingerprint.as_deref(),
        expected["fingerprint"].as_str()
    );
    assert_eq!(snapshot(board.socket.path()), before);
}

#[test]
fn successful_enrol_records_only_the_managed_path_and_public_identity() {
    use std::os::unix::fs::PermissionsExt;
    let board = Fixture::new();
    let (inbox, _) = board.enrol("alice");
    let id = inbox.strip_prefix("to/").unwrap();
    let path = board.socket.path().join("st/managed-seats.json");

    let registry: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();

    let entry = registry
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap();
    assert_eq!(
        entry
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["fingerprint", "id", "path"]
    );
    assert_eq!(entry["fingerprint"].as_str().unwrap().len(), 64);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn checksummed_but_undecodable_journal_entry_is_unknown() {
    let mut board = Fixture::new();
    stop(&mut board);
    let mut journal = malak_journal::StateFolder::acquire_existing(board.socket.path().join("st"))
        .unwrap()
        .inspect()
        .unwrap()
        .activate()
        .unwrap();
    journal
        .append(b"not a core journal entry", malak_journal::Save::OnDisk)
        .unwrap();
    drop(journal);

    assert_eq!(stored(&board), SessionClaim::Unknown);
}

#[test]
fn missing_state_inspection_creates_nothing() {
    let home = BoardHome::new();
    let missing = home.path().join("missing");

    assert_eq!(
        inspect_session_claim(&missing, own_session()),
        SessionClaim::Unbound
    );

    assert!(!missing.exists());
}

#[test]
fn reused_pid_does_not_match_an_offline_claim() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    stop(&mut board);
    let mut reused = own_session();
    reused.start_time += 1;

    assert_eq!(
        inspect_session_claim(board.socket.path().join("st"), reused),
        SessionClaim::Unbound
    );
}

fn interrupted_initialization(board: &Fixture) {
    use malak_layers::{Claim, Claimed, Store, Trim};
    // This fixture starts from a completed run. A real pre-first-run store has
    // no witness; the background publisher may already have written one here.
    // Remove only that synthetic post-run witness through the store interface.
    // Keeping it would model rollback, which startup must correctly refuse.
    let store =
        malak_store_markdown::MarkdownStore::new(board.socket.path().join("st/messages"), true);
    let Claimed::Taken(ownership) = store.claim(Claim::Take).unwrap() else {
        panic!("fixture store unavailable");
    };
    store
        .trim(ownership.generation, "_witness", Trim::Keep(1..1))
        .unwrap();
    store
        .claim(Claim::Settle {
            generation: ownership.generation,
            channel: "_witness",
        })
        .unwrap();
    store
        .claim(Claim::Release {
            generation: ownership.generation,
        })
        .unwrap();
    let loaded = malak_journal::StateFolder::acquire_existing(board.socket.path().join("st"))
        .unwrap()
        .inspect()
        .unwrap();
    let mut cursor = malak_journal::Cursor::from_synced(malak_journal::Checkpoint::EMPTY);
    let mut bytes = Vec::new();
    // Keys, local lead and startup-complete survive; the first RUN does not.
    for (_, payload) in loaded.accepted_entries().unwrap().take(3) {
        let entry = cursor.prepare(payload).unwrap();
        bytes.extend_from_slice(entry.bytes());
        let at = entry.written();
        cursor.synced(at.sequence).unwrap();
    }
    drop(loaded);
    fs::write(
        board.socket.path().join("st/entries-00000000000000000001"),
        bytes,
    )
    .unwrap();
}

#[test]
fn never_ran_state_still_requires_typed_owner_confirmation() {
    let mut board = Fixture::new();
    stop(&mut board);
    interrupted_initialization(&board);

    let result = owner_confirmation::owner(&board, &["board", "start", "--detach"], None)
        .output()
        .unwrap();

    assert_eq!(stored(&board), SessionClaim::NeverRan);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    let errors = String::from_utf8_lossy(&result.stderr);
    assert!(errors.contains("typed confirmation"), "{errors}");
    assert!(!errors.contains("Type "), "{errors}");
}

#[test]
fn owner_can_confirm_resume_of_never_ran_state_without_a_flag() {
    let mut board = Fixture::new();
    // Force the old race's losing side: this completed run has really
    // published a witness before the fixture resets it to first startup.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let published = fs::read_dir(board.socket.path().join("st/messages"))
            .unwrap()
            .flatten()
            .any(|entry| {
                entry.path().extension().is_some_and(|ext| ext == "md")
                    && entry.metadata().is_ok_and(|metadata| metadata.len() > 0)
            });
        if published {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "witness was not published"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    stop(&mut board);
    interrupted_initialization(&board);

    assert_eq!(stored(&board), SessionClaim::NeverRan);
    run(&mut board.owner_command(&["board", "start", "--detach"]));

    let audit = fs::read_to_string(board.socket.path().join("st/launches/attempts.jsonl")).unwrap();
    let record = audit
        .lines()
        .rev()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["recipe"] == "board start")
        .unwrap();
    assert_eq!(record["allowed"], true);
    assert!(record["caller"]["session"]["pid"].is_number());
    assert!(board.status()["run"].is_string());
    run(&mut board.owner_command(&["board", "stop"]));
}

#[test]
fn never_ran_state_does_not_allow_an_explicit_seat_to_become_owner() {
    let mut board = Fixture::new();
    stop(&mut board);
    interrupted_initialization(&board);

    let result = recovery(&board)
        .arg("--seat")
        .arg(board.lead())
        .output()
        .unwrap();

    assert_eq!(stored(&board), SessionClaim::NeverRan);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    let errors = String::from_utf8_lossy(&result.stderr);
    assert!(errors.contains("refusing owner fallback"), "{errors}");
    assert!(!errors.contains("Type "), "{errors}");
}

#[test]
fn owner_can_confirm_resume_with_unknown_claims() {
    let mut board = Fixture::new();
    stop(&mut board);
    tear_claim_journal(&board);
    assert_eq!(stored(&board), SessionClaim::Unknown);

    run(&mut board.owner_command(&["board", "start", "--detach", "--claims-unknown"]));

    let audit = fs::read_to_string(board.socket.path().join("st/launches/attempts.jsonl")).unwrap();
    let record = audit
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["recipe"] == "claims-unknown resume")
        .unwrap();
    assert_eq!(record["allowed"], true);
    assert!(record["caller"]["session"]["pid"].is_number());
    assert!(board.status()["run"].is_string());
    run(&mut board.owner_command(&["board", "stop"]));
}

#[test]
fn unknown_claim_recovery_override_requires_typed_confirmation() {
    let mut board = Fixture::new();
    stop(&mut board);
    tear_claim_journal(&board);

    let result = owner_actor::command(
        {
            let mut command = recovery(&board);
            command.arg("--claims-unknown");
            command
        },
        None,
    )
    .output()
    .unwrap();

    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("typed confirmation"));
}

#[test]
fn owner_can_confirm_recovery_with_unknown_claims() {
    let mut board = Fixture::new();
    stop(&mut board);
    tear_claim_journal(&board);
    let mut command = recovery(&board);
    command.arg("--claims-unknown");

    let result = owner_actor::command(command, Some(&crate_board_name(&board.config)))
        .output()
        .unwrap();

    assert!(result.status.success(), "{result:?}");
    let audit = fs::read_to_string(board.socket.path().join("st/launches/attempts.jsonl")).unwrap();
    let last: Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(last["recipe"], "claims-unknown recovery");
    assert_eq!(last["allowed"], true);
    assert!(last["caller"]["session"]["pid"].is_number());
}

#[test]
fn explicit_seat_cannot_use_the_unknown_claim_override() {
    let mut board = Fixture::new();
    stop(&mut board);
    tear_claim_journal(&board);
    let result = owner_actor::command(
        {
            let mut command = recovery(&board);
            command.arg("--claims-unknown");
            command
        },
        Some(&crate_board_name(&board.config)),
    )
    .arg("--seat")
    .arg(board.lead())
    .output()
    .unwrap();

    assert_eq!(result.status.code(), Some(2), "{result:?}");
    let errors = String::from_utf8_lossy(&result.stderr);
    assert!(
        errors.contains("refused for a selected or bound seat"),
        "{errors}"
    );
    assert!(!errors.contains("Type "), "{errors}");
}

#[test]
fn proven_offline_binding_cannot_use_the_unknown_claim_override() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    stop(&mut board);

    let result = recovery(&board).arg("--claims-unknown").output().unwrap();

    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("refused for a selected or bound seat")
    );
}
