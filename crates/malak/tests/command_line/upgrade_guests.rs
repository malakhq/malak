//! Upgrade fixtures carry public registration metadata, never copied seats.

use super::*;
use serde_json::json;

struct Upgrade {
    install: CargoInstall,
    source: PathBuf,
    board: Fixture,
    inbox: String,
    seat: PathBuf,
}

impl Upgrade {
    fn new(recorded: bool) -> Self {
        let install = upgrade_fixture();
        change_build(&install);
        cargo(&install, INSTALL);
        let source = checkout(&install.home, VERSION);
        let board = old_board(&install);
        let (inbox, seat) = board.enrol("outside-sender");
        let id = inbox.strip_prefix("to/").unwrap();
        run(board
            .owner_command(&[
                "rekey",
                id,
                "--session",
                &std::process::id().to_string(),
                "--out",
            ])
            .arg(&seat));
        if recorded {
            let key = HandoverFile::read(&seat).unwrap();
            let pin: String = key
                .board_key()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            Self::private(
                &board,
                &format!("launches/{id}.json"),
                &json!({"id":id,"board":pin,"phase":"guest","name":"outside-sender","ready":false}),
            );
        }
        let fixture = Self {
            install,
            source,
            board,
            inbox,
            seat,
        };
        fixture.wait_for_setup_witness();
        fixture
    }

    fn wait_for_setup_witness(&self) {
        // Readiness precedes the independent witness task. These setup
        // authority changes are synced; finish their publication before
        // upgrade inspects the journal without taking custody.
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(journal) =
                malak_journal::ReadOnlyJournal::inspect(self.board.socket.path().join("st"))
            {
                let mut changed = 0;
                let mut published = 0;
                for (at, bytes) in journal.accepted_entries().unwrap() {
                    let mut entry = minicbor::Decoder::new(bytes);
                    entry.array().unwrap();
                    assert_eq!(entry.u8().unwrap(), 1);
                    match entry.u8().unwrap() {
                        19 => (), // Handing off a witness does not trigger another.
                        20 => published = published.max(entry.u64().unwrap()),
                        _ => changed = at.sequence,
                    }
                }
                if published >= changed {
                    return;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "setup witness did not catch up before upgrade"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn private(board: &Fixture, relative: &str, value: &Value) {
        let path = board.socket.path().join("st").join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::set_permissions(path.parent().unwrap(), Permissions::from_mode(0o700)).unwrap();
        fs::write(&path, value.to_string()).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
    }

    fn id(&self) -> &str {
        self.inbox.strip_prefix("to/").unwrap()
    }

    fn run(&mut self) -> String {
        let output = run(command(&self.install, &["upgrade", "--path"]).arg(&self.source));
        assert!(self.board.board.wait().unwrap().success());
        output
    }

    fn person(&self) -> Value {
        self.board.status()["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["id"] == self.id())
            .unwrap()
            .clone()
    }
}

#[test]
fn upgrade_revokes_a_recorded_guest_and_releases_its_claim() {
    let mut fixture = Upgrade::new(true);
    fixture.run();
    let person = fixture.person();
    assert_eq!(person["revoked"], true);
    assert_eq!(person["claim"]["state"], "released");
    let refused = Command::new(MALAK)
        .env("MALAK_SEAT", &fixture.seat)
        .args(["send", "lead", "refused after upgrade"])
        .output()
        .unwrap();
    assert!(!refused.status.success(), "{refused:?}");
    run(&mut fixture.board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_keeps_the_recorded_guests_past_messages() {
    let mut fixture = Upgrade::new(true);
    let receipt: Value = serde_json::from_str(&call(
        &fixture.seat,
        &["send", "--json", "lead", "Retain this note."],
    ))
    .unwrap();
    call(
        &fixture.board.lead(),
        &["send", &fixture.inbox, "Retain this reply."],
    );
    fixture.run();
    let note = messages(&call(
        &fixture.board.lead(),
        &[
            "get",
            "--json",
            "lead",
            receipt["position"].as_u64().unwrap().to_string().as_str(),
        ],
    ));
    assert_eq!(note[0]["creation"], receipt["creation"]);
    assert_eq!(note[0]["text"], "Retain this note.");
    let reply = messages(&call(
        &fixture.board.lead(),
        &["read", "--json", &fixture.inbox],
    ));
    assert_eq!(reply[0]["text"], "Retain this reply.");
    run(&mut fixture.board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_keeps_unclassified_legacy_grants_for_owner_review() {
    let mut fixture = Upgrade::new(false);
    let output = fixture.run();
    assert_eq!(fixture.person()["revoked"], false);
    assert!(output.contains("outside-sender"), "{output}");
    assert!(output.contains(fixture.id()), "{output}");
    assert!(
        output.contains(&format!("revoke {}", fixture.id())),
        "{output}"
    );
    let notices = messages(&call(&fixture.board.lead(), &["read", "--json", "lead"]));
    assert!(
        notices.iter().any(|notice| notice["text"]
            .as_str()
            .is_some_and(|text| text.contains("1 participant looks like an old guest"))),
        "{notices:?}"
    );
    run(&mut fixture.board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_preserves_a_recorded_org_reader() {
    let mut fixture = Upgrade::new(true);
    Upgrade::private(
        &fixture.board,
        "reader-grant-limits.json",
        &json!({fixture.id():"t4"}),
    );
    fixture.run();
    assert_eq!(fixture.person()["revoked"], false);
    run(&mut fixture.board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_retires_a_guest_recorded_only_on_its_home_board() {
    let mut fixture = Upgrade::new(false);
    let mut home = old_board(&fixture.install);
    let key = HandoverFile::read(&fixture.seat).unwrap();
    Upgrade::private(
        &home,
        "guest-inboxes/inboxes.json",
        &json!([
            {"board":"receiving", "pin":key.board_key(), "inbox":fixture.inbox, "seat":fixture.seat}
        ]),
    );
    fixture.run();
    home.board.wait().unwrap();
    assert_eq!(fixture.person()["revoked"], true);
    assert!(
        !home
            .socket
            .path()
            .join("st/guest-inboxes/inboxes.json")
            .exists()
    );
    run(&mut fixture.board.owner_command(&["board", "stop"]));
    run(&mut home.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_recovers_a_guest_revoked_before_its_receipt_save() {
    let mut fixture = Upgrade::new(true);
    Upgrade::private(
        &fixture.board,
        "upgrade/guest-removal.json",
        &json!({
            "revoked_ids": [], "at": "1970-01-01T00:00:00.000Z"
        }),
    );
    run(&mut fixture.board.owner_command(&["revoke", fixture.id()]));
    fixture.run();
    let receipt: Value = serde_json::from_slice(
        &fs::read(
            fixture
                .board
                .socket
                .path()
                .join("st/upgrade/guest-removal.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(receipt["revoked_ids"], json!([fixture.id()]));
    run(&mut fixture.board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_records_the_guest_removal_notice_once() {
    let mut fixture = Upgrade::new(true);
    fixture.run();
    let before = messages(&call(&fixture.board.lead(), &["read", "--json", "lead"]));
    let notice = before
        .iter()
        .find(|message| message["sender_name"] == "owner")
        .unwrap();
    assert!(
        notice["text"]
            .as_str()
            .unwrap()
            .contains("Removed 1 guest seat; their past messages are kept.")
    );
    let path = fixture
        .board
        .socket
        .path()
        .join("st/upgrade/guest-removal.json");
    let receipt = fs::read(&path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    run(&mut command(
        &fixture.install,
        &["upgrade", "--version", VERSION],
    ));
    assert_eq!(
        messages(&call(&fixture.board.lead(), &["read", "--json", "lead"])),
        before
    );
    assert_eq!(fs::read(path).unwrap(), receipt);
    run(&mut fixture.board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_revokes_recorded_guests_on_a_stopped_board() {
    let mut fixture = Upgrade::new(true);
    run(&mut fixture.board.owner_command(&["board", "stop"]));
    fixture.board.board.wait().unwrap();
    run(command(&fixture.install, &["upgrade", "--path"]).arg(&fixture.source));
    let people = malak_core::inspect_participants(fixture.board.socket.path().join("st")).unwrap();
    assert!(
        people
            .iter()
            .find(|person| person.id.as_str() == fixture.id())
            .unwrap()
            .revoked
    );
    assert!(
        !fixture
            .board
            .raw_owner_command(&["board", "status"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn guest_migration_leaves_a_replacement_run_started_during_installation_alone() {
    let fixture = Upgrade::new(true);
    let before = fixture.board.status();
    install_that_replaces_the_board_run(&fixture.install);
    let result = command(&fixture.install, &["upgrade", "--path"])
        .arg(&fixture.source)
        .env("MALAK_TEST_BOARD", &fixture.board.config)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(3), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("the board run changed after the plan"),
        "{result:?}"
    );
    let after = fixture.board.status();
    assert_ne!(after["run"], before["run"]);
    assert_eq!(after["board_build"], before["board_build"]);
    assert_eq!(fixture.person()["revoked"], false);
    run(&mut fixture.board.owner_command(&["board", "stop"]));
}
