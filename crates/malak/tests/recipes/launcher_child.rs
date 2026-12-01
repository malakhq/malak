//! A wrapper retains its PID while a native child executes the worker's tools.
use super::*;
use std::os::unix::process::CommandExt;

fn launch(board: &Fixture, action: &str) -> super::worker_await::Detached {
    fs::write(board.home.path().join("brief"), "Read the wrapper brief.").unwrap();
    let mut command = board.recipe("worker-start");
    command
        .args([
            "alice",
            "--board",
            BOARD,
            "--no-watcher",
            "--detach",
            "--brief",
            "brief",
            "--",
            "sh",
            "-ec",
            "\"$1\" --exact launcher_child::native_client --nocapture & wait",
            "wrapper",
        ])
        .arg(std::env::current_exe().unwrap())
        .env("MALAK_TEST_WRAPPED_ACTION", action);
    super::worker_await::Detached::launch(command)
}

#[test]
fn native_client() {
    let Ok(action) = env::var("MALAK_TEST_WRAPPED_ACTION") else {
        return;
    };
    fs::write("native.pid", std::process::id().to_string()).unwrap();
    let mut tool = (action == "tool").then(|| {
        let child = Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        fs::write("tool.pid", child.id().to_string()).unwrap();
        child
    });
    if action == "read" {
        let inbox = format!("to/{}", env::var("MALAK_PARTICIPANT_ID").unwrap());
        let result = Command::new(MALAK)
            .args(["read", "--ack", &inbox])
            .output()
            .unwrap();
        fs::write("read.stdout", &result.stdout).unwrap();
        fs::write("read.stderr", &result.stderr).unwrap();
        fs::write(
            "read.status",
            result.status.code().unwrap_or(99).to_string(),
        )
        .unwrap();
    }
    fs::write("native.ready", "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !Path::new("release").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    if let Some(tool) = tool.as_mut() {
        let _ = tool.kill();
        let _ = tool.wait();
    }
}

fn native_identity(board: &Fixture) -> malak::ProcessIdentity {
    wait_for_file(board, "native.ready");
    let pid = fs::read_to_string(board.home.path().join("native.pid"))
        .unwrap()
        .parse()
        .unwrap();
    malak_transport_unix::process_identity(pid).unwrap()
}

fn launch_record(board: &Fixture) -> Value {
    serde_json::from_slice(
        &fs::read(
            board
                .state
                .join("launches")
                .join(format!("{}.json", board.worker_id())),
        )
        .unwrap(),
    )
    .unwrap()
}

fn finish(board: &Fixture) {
    let record = launch_record(board);
    let launcher = malak::ProcessIdentity {
        pid: record["launcher_pid"].as_u64().unwrap().try_into().unwrap(),
        start_time: record["launcher_start_time"].as_u64().unwrap(),
    };
    fs::write(board.home.path().join("release"), "").unwrap();
    let mut waiting = board.recipe("await");
    waiting.args(["alice", "--board", BOARD, "--timeout", "30s"]);
    run(waiting);
    wait_for_event("the wrapped worker's launcher to exit", || {
        (malak_transport_unix::process_identity(launcher.pid) != Some(launcher)).then_some(())
    });
}

#[test]
fn a_wrapper_child_reads_and_acknowledges_its_workers_brief() {
    let board = Fixture::new();
    board.start();
    let _worker = launch(&board, "read");
    native_identity(&board);

    let status = fs::read_to_string(board.home.path().join("read.status")).unwrap();
    let errors = fs::read_to_string(board.home.path().join("read.stderr")).unwrap();
    assert_eq!(status, "0", "{errors}");
    assert!(
        fs::read_to_string(board.home.path().join("read.stdout"))
            .unwrap()
            .contains("Read the wrapper brief.")
    );
    let snapshot = board.status();
    let worker = participant(&snapshot, "alice");
    assert_eq!(worker["claim"]["refused"], 0);
    let id = worker["id"].as_str().unwrap();
    let inbox = format!("to/{id}");
    let channel = snapshot["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == inbox)
        .unwrap();
    assert_eq!(channel["readers"][id], 1);
    finish(&board);
}

#[test]
fn an_unrelated_process_with_the_wrapped_workers_seat_is_refused() {
    let board = Fixture::new();
    board.start();
    let _worker = launch(&board, "wait");
    native_identity(&board);
    let record = launch_record(&board);
    let seat = Path::new(record["directory"].as_str().unwrap()).join("seat");

    let result = output(participant_command(
        &seat,
        &["send", "lead", "unrelated process"],
    ));

    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("seat is in use by another session"));
    assert_eq!(participant(&board.status(), "alice")["claim"]["refused"], 1);
    finish(&board);
}

struct Target(malak::ProcessIdentity);

impl Drop for Target {
    fn drop(&mut self) {
        if malak_transport_unix::process_identity(self.0.pid) == Some(self.0) {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(self.0.pid.try_into().unwrap()),
                nix::sys::signal::Signal::SIGTERM,
            );
        }
    }
}

fn revoke_stops(action: &str, target_file: &str) {
    let board = Fixture::new();
    board.start();
    let _worker = launch(&board, action);
    let native = native_identity(&board);
    let pid = fs::read_to_string(board.home.path().join(target_file))
        .unwrap()
        .parse()
        .unwrap();
    let target = Target(malak_transport_unix::process_identity(pid).unwrap());
    if action == "tool" {
        assert_ne!(native.pid, target.0.pid);
        assert_eq!(
            nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(pid.try_into().unwrap())))
                .unwrap()
                .as_raw(),
            i32::try_from(pid).unwrap()
        );
    }
    let id = board.worker_id();
    let planning = board.owner(&[
        "revoke",
        "--everywhere",
        "--stop-sessions",
        &id,
        "--dry-run",
        "--json",
    ]);
    let plan: Value = serde_json::from_str(&run(owner_actor::command(planning, None))).unwrap();
    let processes = plan["boards"][0]["credentials"]
        .as_array()
        .unwrap()
        .iter()
        .find(|credential| credential["id"] == id)
        .unwrap()["processes"]
        .as_array()
        .unwrap();
    assert!(
        processes
            .iter()
            .any(|process| process["pid"] == target.0.pid
                && process["start_time"] == target.0.start_time
                && process["action"] == "will be stopped"),
        "{plan}"
    );

    let result = run(owner_actor::command(
        board.owner(&["revoke", "--everywhere", "--stop-sessions", &id]),
        Some("revoke"),
    ));

    assert!(
        result.contains(&format!("PID {}", target.0.pid)),
        "{result}"
    );
    if action == "tool" {
        assert!(
            result
                .lines()
                .any(|line| line.starts_with(&format!("PID {} (", target.0.pid))
                    && line.contains("received SIGTERM")),
            "{result}"
        );
    }
    assert_ne!(
        malak_transport_unix::process_identity(target.0.pid),
        Some(target.0)
    );
}

#[test]
fn revoke_plans_and_stops_the_wrappers_native_child() {
    revoke_stops("wait", "native.pid");
}

#[test]
fn revoke_stops_a_workers_tool_in_a_separate_process_group() {
    revoke_stops("tool", "tool.pid");
}
