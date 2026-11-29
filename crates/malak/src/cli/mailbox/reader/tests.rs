use super::*;
use malak_testkit::unix_socket::SocketDir;
use std::{
    fs,
    io::Read,
    process::Child,
    thread,
    time::{Duration, Instant},
};

#[path = "../../../../tests/fixtures/board_child.rs"]
mod board_child;

struct Board {
    _process: board_child::BoardChild,
    root: SocketDir,
    config: PathBuf,
    cli: PathBuf,
}

impl Drop for Board {
    fn drop(&mut self) {
        let _ = self._process.kill();
        let _ = self._process.wait();
    }
}

impl Board {
    fn new() -> Self {
        let root = SocketDir::new().unwrap();
        let cli = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("malak");
        let config = root.path().join("board.toml");
        fs::write(
            &config,
            format!(
                "[board]\nstate={:?}\nsocket_folder={:?}\n",
                root.path().join("st"),
                root.path().join("d")
            ),
        )
        .unwrap();
        let mut command = Command::new(&cli);
        command
            .arg("--config")
            .arg(&config)
            .args(["board", "start"])
            .env("HOME", root.path());
        let mut process = board_child::BoardChild::spawn(&mut command);
        process.wait_ready();
        Self {
            _process: process,
            root,
            config,
            cli,
        }
    }
    fn command(&self, words: &[&str], handover: Option<&Path>) -> Command {
        let mut command = Command::new(&self.cli);
        command
            .arg("--config")
            .arg(&self.config)
            .args(words)
            .env("HOME", self.root.path())
            .env_remove("MALAK_HANDOVER");
        if let Some(path) = handover {
            command.env("MALAK_HANDOVER", path);
        }
        command
    }
    fn run(&self, words: &[&str], handover: Option<&Path>) -> Value {
        let output = self.command(words, handover).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn reader(&self) -> Reader {
        Reader::with_executable(&self.config, &self.cli).unwrap()
    }
    fn post(&self, channel: &str) -> Value {
        self.run(
            &["send", "--json", channel, "reader permission fixture"],
            Some(&self.root.path().join("st/lead.handover")),
        )
    }
    fn status(&self) -> Value {
        self.run(&["board", "status", "--json"], None)
    }
    fn holder(&self, number: usize) -> Holder {
        let ready = self.root.path().join(format!("ready-{number}"));
        let process = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::mailbox::reader::tests::hold_reader",
                "--nocapture",
            ])
            .env("MALAK_TEST_READER_CONFIG", &self.config)
            .env("MALAK_TEST_READER_CLI", &self.cli)
            .env("MALAK_TEST_READER_READY", &ready)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut holder = Holder(process);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !ready.exists() {
            assert!(
                holder.0.try_wait().unwrap().is_none(),
                "reader holder exited before readiness"
            );
            assert!(
                Instant::now() < deadline,
                "reader holder did not become ready"
            );
            thread::sleep(Duration::from_millis(10));
        }
        holder
    }
}

struct Holder(Child);
impl Drop for Holder {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn hold_reader() {
    let Some(config) = std::env::var_os("MALAK_TEST_READER_CONFIG") else {
        return;
    };
    let cli = std::env::var_os("MALAK_TEST_READER_CLI").unwrap();
    let reader = Reader::with_executable(Path::new(&config), Path::new(&cli)).unwrap();
    let _session = reader.open().unwrap();
    fs::write(
        std::env::var_os("MALAK_TEST_READER_READY").unwrap(),
        reader.id.as_str(),
    )
    .unwrap();
    let _ = std::io::stdin().read(&mut [0]);
}

#[test]
fn owner_reader_gets_a_link_without_moving_an_ack_cursor() {
    let board = Board::new();
    let receipt = board.post("lead");
    let reader = board.reader();
    let mut session = reader.open().unwrap();

    assert!(
        session
            .get_record(
                "lead",
                receipt["creation"].as_str().unwrap(),
                receipt["position"].as_u64().unwrap(),
                true
            )
            .unwrap()
            .is_some()
    );
    assert!(
        board.status()["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "lead")
            .unwrap()["readers"][reader.id.as_str()]
        .is_null()
    );
}

#[test]
fn owner_reader_cannot_send_a_message() {
    let board = Board::new();
    let reader = board.reader();
    let output = board
        .command(&["send", "lead", "forbidden"], Some(&reader.handover))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("grant does not allow"));
}

#[test]
fn owner_reader_cannot_create_a_channel() {
    let board = Board::new();
    let reader = board.reader();
    let output = board
        .command(
            &["send", "never-created", "forbidden"],
            Some(&reader.handover),
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        board.status()["channels"]
            .as_array()
            .unwrap()
            .iter()
            .all(|channel| channel["name"] != "never-created")
    );
}

#[test]
fn owner_reader_cannot_ack_a_message_it_read() {
    let board = Board::new();
    let receipt = board.post("questions");
    let reader = board.reader();
    assert!(
        board
            .command(&["read", "--json", "questions"], Some(&reader.handover))
            .output()
            .unwrap()
            .status
            .success()
    );
    let output = board
        .command(
            &[
                "ack",
                "questions",
                &receipt["position"].to_string(),
                "--creation",
                receipt["creation"].as_str().unwrap(),
            ],
            Some(&reader.handover),
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("grant does not allow"));
}

#[test]
fn owner_reader_does_not_attempt_the_foreign_lead_claim() {
    let board = Board::new();
    let mut holder = Holder(Command::new("sleep").arg("60").spawn().unwrap());
    let result = board
        .command(
            &[
                "rekey",
                "lead",
                "--session",
                &holder.0.id().to_string(),
                "--out",
            ],
            None,
        )
        .arg(board.root.path().join("st/lead.handover"))
        .output()
        .unwrap();
    assert!(result.status.success());
    let reader = board.reader();
    let _session = reader.open().unwrap();
    assert_eq!(
        people(&board.status())
            .find(|person| person["id"] == "lead")
            .unwrap()["claim"]["refused"],
        0
    );
    holder.0.kill().unwrap();
    holder.0.wait().unwrap();
}

#[test]
fn four_concurrent_readers_exhaust_the_default_slots() {
    let board = Board::new();
    let _holders: Vec<_> = (0..4).map(|number| board.holder(number)).collect();
    let error = Reader::with_executable(&board.config, &board.cli)
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("all 4 owner reader slots are in use")
    );
}

#[test]
fn a_crashed_mailbox_reopens_with_the_same_reader_id() {
    let board = Board::new();
    let mut holder = board.holder(0);
    let previous = fs::read_to_string(board.root.path().join("ready-0")).unwrap();
    holder.0.kill().unwrap();
    holder.0.wait().unwrap();
    let reader = board.reader();
    assert_eq!(reader.id.as_str(), previous);
    assert!(reader.open().is_ok());
}

#[test]
fn dropping_a_reader_releases_only_its_own_claim() {
    let board = Board::new();
    let reader = board.reader();
    let id = reader.id.to_string();
    drop(reader);
    assert_eq!(
        people(&board.status())
            .find(|person| person["id"] == id)
            .unwrap()["claim"]["state"],
        "released"
    );
}

#[test]
fn a_live_holder_refusal_stops_after_one_attempt() {
    let board = Board::new();
    let reader = board.reader();
    let holder = Holder(Command::new("sleep").arg("60").spawn().unwrap());
    let output = board
        .command(
            &[
                "rekey",
                reader.id.as_str(),
                "--session",
                &holder.0.id().to_string(),
                "--out",
            ],
            None,
        )
        .arg(&reader.handover)
        .output()
        .unwrap();
    assert!(output.status.success());
    let first = reader.open().err().unwrap();
    assert!(first.to_string().contains("stopped retrying"));
    assert_eq!(reader.open().err().unwrap(), first);
    assert_eq!(
        people(&board.status())
            .find(|person| person["id"] == reader.id.as_str())
            .unwrap()["claim"]["refused"],
        1
    );
}

#[test]
fn an_old_mailbox_does_not_release_an_explicit_new_holder() {
    let board = Board::new();
    let reader = board.reader();
    let id = reader.id.to_string();
    let holder = Holder(Command::new("sleep").arg("60").spawn().unwrap());
    let output = board
        .command(
            &[
                "rekey",
                &id,
                "--session",
                &holder.0.id().to_string(),
                "--out",
            ],
            None,
        )
        .arg(&reader.handover)
        .output()
        .unwrap();
    assert!(output.status.success());
    reader.release();
    assert_eq!(
        people(&board.status())
            .find(|person| person["id"] == id)
            .unwrap()["claim"]["state"],
        "bound"
    );
}

#[test]
fn lowering_the_limit_counts_holders_in_higher_numbered_slots() {
    let board = Board::new();
    let first = board.reader();
    let _second = board.reader();
    drop(first);
    let mut source = fs::read_to_string(&board.config).unwrap();
    source.push_str("\n[board.mailbox]\nreader_slots=1\n");
    fs::write(&board.config, source).unwrap();
    let error = Reader::with_executable(&board.config, &board.cli)
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("all 1 owner reader slots are in use")
    );
}

#[test]
fn a_reader_never_adopts_an_unrecorded_participant_name() {
    let board = Board::new();
    let other = board.root.path().join("other.handover");
    let receipt = board.run(
        &[
            "enrol",
            "owner-reader-1",
            "--json",
            "--out",
            other.to_str().unwrap(),
        ],
        None,
    );
    let id = receipt["id"].as_str().unwrap();
    let before = people(&board.status())
        .find(|person| person["id"] == id)
        .unwrap()
        .clone();
    let error = Reader::with_executable(&board.config, &board.cli)
        .err()
        .unwrap();
    assert!(error.to_string().contains("not recorded as ours"));
    let after = people(&board.status())
        .find(|person| person["id"] == id)
        .unwrap()
        .clone();
    assert_eq!(before["fingerprint"], after["fingerprint"]);
    assert_eq!(before["claim"], after["claim"]);
}
