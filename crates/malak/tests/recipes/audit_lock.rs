//! Audit writers cannot indefinitely block an owner-facing command.

use super::*;
use std::io::{BufRead, BufReader, Read};

fn audit_path(board: &Fixture) -> PathBuf {
    board.state.join("launches/attempts.jsonl")
}

fn stopped_holder(board: &Fixture) -> RunningWorker {
    stopped_writer(board, "")
}

fn stopped_writer(board: &Fixture, fragment: &str) -> RunningWorker {
    let script = r#"
import fcntl, os, signal, sys
with open(sys.argv[1], 'ab') as audit:
    fcntl.flock(audit, fcntl.LOCK_EX)
    audit.write(sys.argv[2].encode())
    audit.flush()
    os.fsync(audit.fileno())
    print('locked', flush=True)
    os.kill(os.getpid(), signal.SIGSTOP)
    sys.stdin.read()
"#;
    let mut holder = RunningWorker(
        Command::new("python3")
            .args(["-B", "-u", "-c", script])
            .arg(audit_path(board))
            .arg(fragment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut ready = String::new();
    BufReader::new(holder.0.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready, "locked\n");
    let stopped = nix::sys::wait::waitpid(
        nix::unistd::Pid::from_raw(holder.0.id().try_into().unwrap()),
        Some(nix::sys::wait::WaitPidFlag::WUNTRACED),
    )
    .unwrap();
    assert!(matches!(
        stopped,
        nix::sys::wait::WaitStatus::Stopped(_, nix::sys::signal::Signal::SIGSTOP)
    ));
    holder
}

fn status_command(board: &Fixture) -> Command {
    let mut command = Command::new(MALAK);
    command
        .arg("--config")
        .arg(&board.config)
        .args(["board", "status", "--json"]);
    board.recipe_environment(&mut command);
    command
}

fn bounded_output(mut command: Command, deadline: Duration) -> Output {
    let mut child = RunningWorker(
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    finish(&mut child, deadline)
}

fn finish(child: &mut RunningWorker, deadline: Duration) -> Output {
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            started.elapsed() < deadline,
            "audited command still waiting after {deadline:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    Output {
        status,
        stdout,
        stderr,
    }
}

fn python_command(board: &Fixture, script: &str) -> Command {
    let mut command = Command::new("python3");
    command
        .args(["-B", "-c", script])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/recipes"))
        .arg(&board.config);
    board.recipe_environment(&mut command);
    command
}

fn audit_entries(board: &Fixture) -> Vec<Value> {
    fs::read_to_string(audit_path(board))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_stopped_audit_holder_cannot_block_a_command_indefinitely() {
    let board = Fixture::new();
    board.start();
    let _holder = stopped_holder(&board);

    let result = bounded_output(status_command(&board), Duration::from_secs(8));

    assert!(!result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("audit record busy"),
        "{result:?}"
    );
}

#[test]
fn the_timeout_names_the_audit_file_and_preserves_the_attempted_operation() {
    let board = Fixture::new();
    board.configure("[board.caller_policy]\naudit_lock_timeout_ms = 150");
    board.start();
    let holder = stopped_holder(&board);
    let before = fs::read(audit_path(&board)).unwrap();
    let mut command = Command::new(MALAK);
    command
        .arg("--config")
        .arg(&board.config)
        .args(["channel", "create", "audit-wait"]);
    board.recipe_environment(&mut command);

    let result = bounded_output(command, Duration::from_secs(3));

    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success(), "{result:?}");
    assert!(stderr.contains("audit record busy"), "{stderr}");
    assert!(
        stderr.contains(audit_path(&board).to_str().unwrap()),
        "{stderr}"
    );
    assert!(
        stderr.contains("try again or stop that process"),
        "{stderr}"
    );
    #[cfg(target_os = "linux")]
    assert!(
        stderr.contains(&format!("held by PID {}", holder.0.id())),
        "{stderr}"
    );
    assert_eq!(fs::read(audit_path(&board)).unwrap(), before);
    drop(holder);
    assert!(
        !board.status()["channels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|channel| channel["name"] == "audit-wait")
    );
}

#[test]
fn the_setting_controls_how_long_the_audit_lock_waits() {
    let board = Fixture::new();
    board.configure("[board.caller_policy]\naudit_lock_timeout_ms = 600");
    board.start();
    let _holder = stopped_holder(&board);

    let started = Instant::now();
    let result = bounded_output(status_command(&board), Duration::from_secs(3));

    assert!(!result.status.success(), "{result:?}");
    assert!(started.elapsed() >= Duration::from_millis(600));
}

#[test]
fn concurrent_native_and_recipe_writers_keep_every_record_whole() {
    let board = Fixture::new();
    board.start();
    let before = audit_entries(&board).len();
    let script = "import sys; sys.path.insert(0,sys.argv[1]); import caller; caller.audit(sys.argv[2],sys.argv[3],'audit-writer',{},True,'x'*32768)";
    let mut writers = Vec::new();
    for index in 0..16 {
        let mut command = if index % 2 == 0 {
            status_command(&board)
        } else {
            let mut command = python_command(&board, script);
            command.arg(format!("writer-{index}"));
            command
        };
        writers.push(RunningWorker(
            command
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        ));
    }

    for writer in &mut writers {
        let result = finish(writer, Duration::from_secs(10));
        assert!(result.status.success(), "{result:?}");
    }

    let entries = audit_entries(&board);
    assert_eq!(entries.len(), before + 16);
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["recipe"] == "audit-writer")
            .count(),
        8
    );
}

fn killed_writer(board: &Fixture) -> Vec<u8> {
    let before = fs::read(audit_path(board)).unwrap();
    let mut holder = stopped_writer(board, "{\"interrupted\":");
    holder.0.kill().unwrap();
    holder.0.wait().unwrap();
    before
}

#[test]
fn a_killed_writer_preserves_earlier_records_and_the_next_native_append() {
    let board = Fixture::new();
    board.start();
    let before = killed_writer(&board);

    let result = bounded_output(status_command(&board), Duration::from_secs(3));

    assert!(result.status.success(), "{result:?}");
    let after = fs::read(audit_path(&board)).unwrap();
    assert!(after.starts_with(&before));
    assert!(after[before.len()..].starts_with(b"{\"interrupted\":\n"));
    let last: Value =
        serde_json::from_slice(after.split(|byte| *byte == b'\n').rev().nth(1).unwrap()).unwrap();
    assert_eq!(last["recipe"], "board status");
}

#[test]
fn a_killed_writer_preserves_the_next_recipe_append() {
    let board = Fixture::new();
    board.start();
    let before = killed_writer(&board);
    let script = "import sys; sys.path.insert(0,sys.argv[1]); import caller; caller.audit(sys.argv[2],'after-crash','audit-writer',{},True,'complete')";

    let result = bounded_output(python_command(&board, script), Duration::from_secs(3));

    assert!(result.status.success(), "{result:?}");
    let after = fs::read(audit_path(&board)).unwrap();
    assert!(after.starts_with(&before));
    assert!(after[before.len()..].starts_with(b"{\"interrupted\":\n"));
    let last: Value =
        serde_json::from_slice(after.split(|byte| *byte == b'\n').rev().nth(1).unwrap()).unwrap();
    assert_eq!(last["name"], "after-crash");
}

#[test]
fn audit_display_skips_damaged_lines_and_reports_their_count() {
    let board = Fixture::new();
    board.start();
    killed_writer(&board);
    run(status_command(&board));
    let mut command = board.recipe("workers");
    command.args(["--who", "board", "--json"]);

    let result = bounded_output(command, Duration::from_secs(5));

    assert!(result.status.success(), "{result:?}");
    let shown: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(!shown["attempts"].as_array().unwrap().is_empty());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("skipped 1 damaged audit line(s)"),
        "{result:?}"
    );
}

#[test]
fn a_stopped_holder_bounds_the_recipe_writer_wait() {
    let board = Fixture::new();
    board.configure("[board.caller_policy]\naudit_lock_timeout_ms = 150");
    board.start();
    let _holder = stopped_holder(&board);
    let script = "import sys; sys.path.insert(0,sys.argv[1]); import caller; caller.audit(sys.argv[2],'waiting','audit-writer',{},True,'waiting')";

    let result = bounded_output(python_command(&board, script), Duration::from_secs(3));

    assert!(!result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("audit record busy"),
        "{result:?}"
    );
}

#[test]
fn a_stopped_holder_bounds_the_recipe_reader_wait() {
    let board = Fixture::new();
    board.configure("[board.caller_policy]\naudit_lock_timeout_ms = 150");
    board.start();
    let _holder = stopped_holder(&board);
    let script = "import sys; sys.path.insert(0,sys.argv[1]); import caller; caller.attempts(sys.argv[2],'board')";

    let result = bounded_output(python_command(&board, script), Duration::from_secs(3));

    assert!(!result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("audit record busy"),
        "{result:?}"
    );
}
