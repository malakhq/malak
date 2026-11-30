use super::*;
use malak_core::{HandoverFile, LocalClient};
use malak_transport_unix::UnixTransport;
use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt, sync::Arc};

fn confirmed(board: &Fixture, args: &[&str], word: &str) -> Command {
    owner_actor::command(board.raw_owner_command(args), Some(word))
}

#[derive(Debug, Eq, PartialEq)]
struct FileState {
    modified: (i64, i64),
    bytes: Vec<u8>,
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, FileState> {
    fn walk(root: &Path, path: &Path, files: &mut BTreeMap<PathBuf, FileState>) {
        let metadata = path.symlink_metadata().unwrap();
        files.insert(
            path.strip_prefix(root).unwrap().into(),
            FileState {
                modified: (metadata.mtime(), metadata.mtime_nsec()),
                bytes: if metadata.is_file() {
                    fs::read(path).unwrap()
                } else {
                    Vec::new()
                },
            },
        );
        if metadata.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                walk(root, &entry.unwrap().path(), files);
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}

fn attach(path: &Path) -> Result<LocalClient<UnixTransport>, malak::Error> {
    let seat = HandoverFile::read(path)?;
    let mechanism: Option<Arc<dyn malak_layers::Mechanism>> = (!seat.id().is_lead())
        .then(|| Arc::new(malak_mechanism_key::Key) as Arc<dyn malak_layers::Mechanism>);
    LocalClient::participant_with_wait(
        Arc::new(UnixTransport::default()),
        seat,
        mechanism,
        Duration::from_secs(1),
    )
}

#[test]
fn aggregate_plan_only_changes_no_file_bytes_mtimes_or_names() {
    let mut board = Fixture::new();
    board.enrol("alice");
    run(&mut board.owner_command(&["board", "stop"]));
    assert!(board.board.wait().unwrap().success());
    let before = snapshot(board.socket.path());

    let output =
        run(&mut board.raw_owner_command(&["rekey", "--everywhere", "--dry-run", "--json"]));

    let plan: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(plan["operation"], "rekey");
    assert_eq!(
        plan["boards"][0]["credentials"].as_array().unwrap().len(),
        2
    );
    assert_eq!(snapshot(board.socket.path()), before);
}

#[test]
fn aggregate_rekey_preserves_the_bound_lead_and_retires_a_copy() {
    let board = Fixture::new();
    board.bind_own_lead();
    let copy = board.socket.path().join("copied.seat");
    fs::copy(board.lead(), &copy).unwrap();
    let before = board.status();
    let old = before["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == "lead")
        .unwrap();
    let name = crate_board_name(&board.config);

    run(&mut confirmed(&board, &["rekey", "--lead", &name], "rekey"));

    let after = board.status();
    let lead = after["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == "lead")
        .unwrap();
    assert_ne!(lead["fingerprint"], old["fingerprint"]);
    assert_eq!(lead["claim"], old["claim"]);
    assert!(attach(&board.lead()).is_ok());
    assert!(attach(&copy).is_err());
}

#[test]
fn aggregate_rekey_records_an_owner_attributed_rail_event() {
    let board = Fixture::new();
    let name = crate_board_name(&board.config);

    run(&mut confirmed(&board, &["rekey", "--lead", &name], "rekey"));

    let output = call(&board.lead(), &["read", "rail", "--json"]);
    let records = messages(&output);
    assert!(
        records
            .iter()
            .any(|record| record["sender"] == "malakowner" && record["sender_name"] == "owner")
    );
    let audit = fs::read_to_string(board.socket.path().join("st/launches/attempts.jsonl")).unwrap();
    assert!(
        audit
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|entry| entry["recipe"] == "rekey"
                && entry["name"] == "credential result"
                && entry["allowed"] == true)
    );
}

#[test]
fn a_seated_caller_cannot_use_an_aggregate_plan_as_owner() {
    let board = Fixture::new();
    board.bind_own_lead();
    let before = board.status();

    let result = board
        .raw_owner_command(&["rekey", "--everywhere", "--dry-run"])
        .env("MALAK_SEAT", board.lead())
        .output()
        .unwrap();

    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(!String::from_utf8_lossy(&result.stderr).contains("Type "));
    assert_eq!(
        before["participants"][0]["fingerprint"],
        board.status()["participants"][0]["fingerprint"]
    );
}

#[test]
fn a_stopped_board_rekeys_through_private_owner_custody() {
    let mut board = Fixture::new();
    let name = crate_board_name(&board.config);
    let before = board.status()["participants"][0]["fingerprint"].clone();
    run(&mut board.owner_command(&["board", "stop"]));
    assert!(board.board.wait().unwrap().success());

    run(&mut confirmed(&board, &["rekey", "--lead", &name], "rekey"));

    let stored = malak_core::inspect_participants(board.socket.path().join("st")).unwrap();
    assert_ne!(
        stored
            .iter()
            .find(|person| person.id.is_lead())
            .unwrap()
            .fingerprint
            .as_deref(),
        before.as_str()
    );
    for folder in ["o", "l", "p"] {
        assert!(UnixStream::connect(board.socket.path().join("d").join(folder).join("s")).is_err());
    }
    board.board = launch(&board.config);
    board.wait_until_ready();
    assert!(attach(&board.lead()).is_ok());
}

#[test]
fn lead_revoke_destroys_the_disposable_key_and_releases_the_claim() {
    let board = Fixture::new();
    board.bind_own_lead();
    let copy = board.socket.path().join("copied.seat");
    fs::copy(board.lead(), &copy).unwrap();

    run(&mut confirmed(
        &board,
        &["revoke", "--everywhere", "lead"],
        "revoke",
    ));

    let after = board.status();
    let lead = after["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == "lead")
        .unwrap();
    assert_eq!(lead["claim"]["state"], "released");
    assert!(attach(&copy).is_err());
    assert!(
        !fs::read_dir(board.socket.path().join("st"))
            .unwrap()
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rekey-discard-"))
    );
    assert!(malak_transport_unix::process_identity(std::process::id()).is_some());
}

#[test]
fn restoring_a_released_lead_requires_an_explicit_live_session() {
    let board = Fixture::new();
    board.bind_own_lead();
    run(&mut confirmed(
        &board,
        &["revoke", "--everywhere", "lead"],
        "revoke",
    ));
    let name = crate_board_name(&board.config);
    let out = board.lead();
    let before = board.status()["participants"][0]["fingerprint"].clone();
    let result = confirmed(
        &board,
        &["rekey", "--lead", &name, "--out", out.to_str().unwrap()],
        "rekey",
    )
    .output()
    .unwrap();
    assert!(!result.status.success());
    assert_eq!(board.status()["participants"][0]["fingerprint"], before);
    run(&mut confirmed(
        &board,
        &[
            "rekey",
            "--lead",
            &name,
            "--out",
            out.to_str().unwrap(),
            "--session",
            &std::process::id().to_string(),
        ],
        "rekey",
    ));
    let status = board.status();
    let lead = status["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == "lead")
        .unwrap();
    assert_eq!(lead["claim"]["state"], "bound");
    assert_eq!(lead["claim"]["session"]["pid"], std::process::id());
    assert!(attach(&out).is_ok());
}

#[test]
fn managed_fanout_rewrites_each_registered_path_and_keeps_private_modes() {
    use std::os::unix::fs::PermissionsExt;
    let board = Fixture::new();
    let (inbox, original) = board.enrol("fanout");
    let id = inbox.strip_prefix("to/").unwrap();
    let second = board.socket.path().join("second.seat");
    run(board.owner_command(&["rekey", id, "--out"]).arg(&second));
    // Register both paths at the same public fingerprint, as managed issuance
    // does after publishing several copies for one assigned identity.
    fs::copy(&second, &original).unwrap();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o400)).unwrap();
    let fingerprint = board.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap()["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    let index = board.socket.path().join("st/managed-seats.json");
    fs::write(
        &index,
        serde_json::to_vec(&serde_json::json!([
            {"id":id,"path":original,"fingerprint":fingerprint},
            {"id":id,"path":second,"fingerprint":fingerprint}
        ]))
        .unwrap(),
    )
    .unwrap();
    run(&mut confirmed(&board, &["rekey", "--everywhere"], "rekey"));
    assert_eq!(fs::read(&original).unwrap(), fs::read(&second).unwrap());
    assert_eq!(
        original.metadata().unwrap().permissions().mode() & 0o777,
        0o400
    );
    assert!(attach(&original).is_ok());
    assert!(attach(&second).is_ok());
}

#[test]
fn a_changed_fingerprint_stops_the_plan_before_later_boards() {
    use std::io::Write;
    let first = Fixture::new();
    let middle = Fixture::new();
    let later = Fixture::new();
    // Board names sort by fixture leaf; put both into the first owner's list.
    let inventory = first.socket.path().join(".malak/boards.jsonl");
    fs::write(
        &inventory,
        format!(
            "{}\n{}\n{}\n",
            serde_json::to_string(&first.config).unwrap(),
            serde_json::to_string(&middle.config).unwrap(),
            serde_json::to_string(&later.config).unwrap()
        ),
    )
    .unwrap();
    let mut ordered = [&first, &middle, &later];
    ordered.sort_by_key(|board| crate_board_name(&board.config));
    let completed = ordered[0];
    let completed_before = completed.status()["participants"][0]["fingerprint"].clone();
    let changed = ordered[1];
    let untouched = ordered[2];
    let before = untouched.status()["participants"][0]["fingerprint"].clone();
    let (master, slave) = terminal::terminal_pair(40, 100);
    let mut command =
        owner_actor::command(first.raw_owner_command(&["rekey", "--everywhere"]), None);
    let mut child = command
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();
    let mut output = terminal::TerminalOutput::new(master);
    output.wait_for("Type rekey to rekey this account:");
    run(changed
        .owner_command(&["rekey", "lead", "--out"])
        .arg(changed.lead()));
    output.press(b"rekey\n");
    assert!(!child.wait().unwrap().success());
    assert_eq!(untouched.status()["participants"][0]["fingerprint"], before);
    output.input.write_all(b"\n").ok();
    assert_ne!(
        completed.status()["participants"][0]["fingerprint"],
        completed_before
    );
    assert!(attach(&completed.lead()).is_ok());
    run(&mut confirmed(&first, &["rekey", "--everywhere"], "rekey"));
    assert_ne!(untouched.status()["participants"][0]["fingerprint"], before);
    assert!(attach(&untouched.lead()).is_ok());
}

#[test]
fn an_interrupted_publication_requires_a_fresh_confirmed_repair() {
    let board = Fixture::new();
    let old = board.status()["participants"][0]["fingerprint"].clone();
    let other = board.socket.path().join("newer.seat");
    run(board.owner_command(&["rekey", "lead", "--out"]).arg(&other));
    let pin = malak_core::HandoverFile::read(&other)
        .unwrap()
        .board_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let progress = board.socket.path().join("st/rekey-progress.json");
    fs::write(&progress, serde_json::to_vec(&serde_json::json!({"board_id":pin,"participant_id":"lead","expected_fingerprint":old,"managed_paths":[board.lead()]})).unwrap()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&progress, fs::Permissions::from_mode(0o600)).unwrap();
    let before = board.status()["participants"][0]["fingerprint"].clone();
    let output =
        run(&mut board.raw_owner_command(&["rekey", "--everywhere", "--dry-run", "--json"]));
    let plan: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        plan["boards"][0]["credentials"][0]["repair"]["current_fingerprint"],
        before
    );
    assert!(progress.exists());
    assert_eq!(board.status()["participants"][0]["fingerprint"], before);
    run(&mut confirmed(&board, &["rekey", "--everywhere"], "rekey"));
    assert!(!progress.exists());
    assert!(attach(&board.lead()).is_ok());
    assert!(attach(&other).is_err());
}

#[test]
fn external_sessions_keep_running_until_stop_sessions_is_requested() {
    struct Owned(Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let board = Fixture::new();
    let mut child = Owned(Command::new("/bin/sleep").arg("30").spawn().unwrap());
    let seat = board.socket.path().join("external.seat");
    let receipt = run(board
        .owner_command(&[
            "enrol",
            "external",
            "--session",
            &child.0.id().to_string(),
            "--json",
            "--out",
        ])
        .arg(&seat));
    let person: Value = serde_json::from_str(&receipt).unwrap();
    let id = person["id"].as_str().unwrap();
    run(&mut confirmed(
        &board,
        &["revoke", "--everywhere", id],
        "revoke",
    ));
    assert!(child.0.try_wait().unwrap().is_none());
    let output = run(&mut confirmed(
        &board,
        &["revoke", "--everywhere", "--stop-sessions", id],
        "revoke",
    ));
    assert!(output.contains("received SIGTERM"), "{output}");
    assert!(!child.0.wait().unwrap().success());
}

#[test]
fn session_bound_local_permits_are_kept_on_rekey_and_removed_on_revoke() {
    use std::os::unix::fs::PermissionsExt;
    let board = Fixture::new();
    let directory = board.socket.path().join("st/caller-permits");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let path = directory.join("1234567890abcdef1234567890abcdef.json");
    let pin = HandoverFile::read(board.lead())
        .unwrap()
        .board_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let record = serde_json::to_vec(&serde_json::json!({"kind":"test session permit","path":path,"issuer_board_id":pin,"id":"lead"})).unwrap();
    fs::write(&path, &record).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    run(&mut confirmed(&board, &["rekey", "--everywhere"], "rekey"));
    assert_eq!(fs::read(&path).unwrap(), record);
    run(&mut confirmed(
        &board,
        &["revoke", "--everywhere"],
        "revoke",
    ));
    assert!(!path.exists());
}

#[test]
fn stopped_legacy_seat_rotation_keeps_its_existing_path_until_upgrade_migration() {
    let mut board = Fixture::new();
    let name = crate_board_name(&board.config);
    run(&mut board.owner_command(&["board", "stop"]));
    board.board.wait().unwrap();
    let legacy = board.lead().with_extension("handover");
    let _ = fs::remove_file(board.socket.path().join("st/managed-seats.json"));
    fs::rename(board.lead(), &legacy).unwrap();
    run(&mut confirmed(&board, &["rekey", "--lead", &name], "rekey"));
    assert!(legacy.exists());
    assert!(!board.lead().exists());
}

#[test]
fn a_custom_lead_destination_from_board_start_is_managed() {
    let board = Fixture::start(|config| {
        let root = config.parent().unwrap();
        let mut command = Command::new(MALAK);
        command
            .env("HOME", root)
            .env("MALAK_BOARD_HOME", root.join(".malak"))
            .args(["board", "start", "--config"])
            .arg(config)
            .arg("--lead-seat")
            .arg(root.join("custom.seat"));
        BoardChild::spawn(&mut owner_actor::command(
            command,
            Some(&crate_board_name(config)),
        ))
    });
    let custom = board.socket.path().join("custom.seat");
    let before = board.status()["participants"][0]["fingerprint"].clone();
    run(&mut confirmed(&board, &["rekey", "--everywhere"], "rekey"));
    assert_ne!(board.status()["participants"][0]["fingerprint"], before);
    assert!(attach(&custom).is_ok());
    assert!(!board.lead().exists());
}

#[test]
fn targeted_revoke_includes_other_board_seats_and_permits_for_the_same_native_session() {
    use std::os::unix::fs::PermissionsExt;
    let first = Fixture::new();
    let second = Fixture::new();
    let enrol = |board: &Fixture, name: &str| -> String {
        let text = run(board
            .owner_command(&[
                "enrol",
                name,
                "--session",
                &std::process::id().to_string(),
                "--json",
                "--out",
            ])
            .arg(board.socket.path().join(name)));
        serde_json::from_str::<Value>(&text).unwrap()["id"]
            .as_str()
            .unwrap()
            .into()
    };
    let alice = enrol(&first, "alice");
    let reader = enrol(&second, "linked-reader");
    let (other, _) = second.enrol("unrelated");
    let other = other.strip_prefix("to/").unwrap();
    let list = first.socket.path().join(".malak/boards.jsonl");
    fs::write(
        list,
        format!(
            "{}\n{}\n",
            serde_json::to_string(&first.config).unwrap(),
            serde_json::to_string(&second.config).unwrap()
        ),
    )
    .unwrap();
    let directory = second.socket.path().join("st/caller-permits");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let permit = directory.join("11223344556677881122334455667788.json");
    let pin = HandoverFile::read(second.lead())
        .unwrap()
        .board_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let identity = malak_transport_unix::process_identity(std::process::id()).unwrap();
    fs::write(&permit,serde_json::to_vec(&serde_json::json!({"path":permit,"issuer_board_id":pin,"kind":"linked-session-permit","session":{"pid":identity.pid,"start_time":identity.start_time}})).unwrap()).unwrap();
    fs::set_permissions(&permit, fs::Permissions::from_mode(0o600)).unwrap();
    let output = run(&mut owner_actor::command(
        first.raw_owner_command(&["revoke", "--everywhere", "alice", "--dry-run", "--json"]),
        None,
    ));
    let plan: Value = serde_json::from_str(&output).unwrap();
    let linked = plan["boards"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|board| board["credentials"].as_array().unwrap())
        .find(|person| person["id"] == reader)
        .unwrap();
    assert!(
        linked["included_because"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().starts_with("same session as "))
    );
    run(&mut confirmed(
        &first,
        &["revoke", "--everywhere", "alice"],
        "revoke",
    ));
    for (board, id) in [(&first, alice.as_str()), (&second, reader.as_str())] {
        let state = board.status();
        let person = state["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == id)
            .unwrap();
        assert_eq!(person["revoked"], true);
        assert_eq!(person["claim"]["state"], "released");
    }
    assert_eq!(
        second.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == other)
            .unwrap()["revoked"],
        false
    );
    assert!(!permit.exists());
}

#[test]
fn targeted_revoke_follows_a_recorded_roster_role_without_relying_on_session_equality() {
    use std::os::unix::fs::PermissionsExt;
    let first = Fixture::new();
    let second = Fixture::new();
    let (alice, alice_path) = first.enrol("alice");
    let alice = alice.strip_prefix("to/").unwrap();
    let (reader, reader_path) = second.enrol("role-reader");
    let reader = reader.strip_prefix("to/").unwrap();
    let pin = |board: &Fixture| {
        HandoverFile::read(board.lead())
            .unwrap()
            .board_key()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let org = first.socket.path().join("st/org");
    fs::create_dir(&org).unwrap();
    fs::set_permissions(&org, fs::Permissions::from_mode(0o700)).unwrap();
    let roster = org.join("roster.json");
    fs::write(&roster,serde_json::to_vec(&serde_json::json!({"top":first.config,"top_board_id":pin(&first),"leads":{},"seats":{"lead:holder":[{"id":alice,"board_id":pin(&first),"config":first.config,"seat":alice_path},{"id":reader,"board_id":pin(&second),"config":second.config,"seat":reader_path}]}})).unwrap()).unwrap();
    fs::set_permissions(&roster, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(
        first.socket.path().join(".malak/boards.jsonl"),
        format!(
            "{}\n{}\n",
            serde_json::to_string(&first.config).unwrap(),
            serde_json::to_string(&second.config).unwrap()
        ),
    )
    .unwrap();
    let output = run(&mut owner_actor::command(
        first.raw_owner_command(&["revoke", "--everywhere", "alice", "--dry-run", "--json"]),
        None,
    ));
    let plan: Value = serde_json::from_str(&output).unwrap();
    let linked = plan["boards"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|board| board["credentials"].as_array().unwrap())
        .find(|person| person["id"] == reader)
        .unwrap();
    assert!(
        linked["included_because"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason == "roster role lead:holder")
    );
    run(&mut confirmed(
        &first,
        &["revoke", "--everywhere", "alice"],
        "revoke",
    ));
    assert_eq!(
        second.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == reader)
            .unwrap()["revoked"],
        true
    );
}

#[test]
fn stopped_rotation_preserves_a_bound_native_claim() {
    let mut board = Fixture::new();
    board.bind_own_lead();
    let before = board.status()["participants"][0]["claim"].clone();
    run(&mut board.owner_command(&["board", "stop"]));
    board.board.wait().unwrap();
    let name = crate_board_name(&board.config);
    run(&mut confirmed(&board, &["rekey", "--lead", &name], "rekey"));
    board.board = launch(&board.config);
    board.wait_until_ready();
    assert_eq!(board.status()["participants"][0]["claim"], before);
    assert!(attach(&board.lead()).is_ok());
}
