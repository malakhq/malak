use super::*;

const NEXT: &[&str] = &["mailbox", "--plain", "--for", "lead", "--next"];

fn tick(board: &Board) -> String {
    board.run(&[NEXT, &["--timeout", "1"]].concat())
}

fn start(board: &Board) -> (Running, Receiver<String>) {
    let mut cmd = command(board.root.path(), NEXT);
    cmd.stderr(Stdio::piped());
    let (mut watcher, lines) = launch_plain(cmd);
    let door = std::fs::File::open(board.root.path().join("d/o")).unwrap();
    let deadline = Instant::now() + WATCHDOG;
    loop {
        match door.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => return (watcher, lines),
            Ok(()) => door.unlock().unwrap(),
            Err(error) => panic!("could not check watcher lock: {error}"),
        }
        assert!(
            watcher.0.try_wait().unwrap().is_none(),
            "watcher exited before waiting"
        );
        assert!(Instant::now() < deadline, "watcher did not register");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn send_report(board: &Board, worker: &Path, body: &str) -> Receipt {
    let mut command = command(
        board.root.path(),
        &["send", "--json", "lead", "--kind", "report", body],
    );
    Receipt::parse(&run(command.env("MALAK_SEAT", worker)))
}

fn reporter(board: &Board) -> PathBuf {
    let (id, worker) = board.enrol("reviewer");
    board.run(&["grant", &id, "lead:send"]);
    worker
}

fn make_mail_reminder_due(board: &Board) {
    let file = board.root.path().join("st/mailbox-next-lead.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let shown = state["reminder"]["at_ms"].as_u64().unwrap();
    state["reminder"]["at_ms"] = (shown - 60 * 60 * 1_000).into();
    std::fs::write(file, serde_json::to_vec(&state).unwrap()).unwrap();
}

#[test]
fn next_prints_waiting_lead_messages_and_exits() {
    let board = Board::start();
    let worker = reporter(&board);
    send_report(&board, &worker, "Waiting report");
    send_report(&board, &worker, "Another waiting report");

    let output = board.run(NEXT);

    assert_in_order(
        &output,
        &[
            "reviewer sent a report to lead #1",
            "Waiting report",
            "reviewer sent a report to lead #2",
            "Another waiting report",
        ],
    );
    assert!(!output.contains("Mailbox activity"), "{output}");
}

#[test]
fn concurrent_next_starts_share_the_delivery_cursor() {
    // Each new board makes all watchers contend to create the delivery lock.
    for _ in 0..12 {
        let board = Board::start();
        let worker = reporter(&board);
        send_report(&board, &worker, "One report for concurrent watchers");

        let start = std::sync::Barrier::new(2);
        let watch = || {
            start.wait();
            tick(&board)
        };
        let output = std::thread::scope(|scope| {
            let peer = scope.spawn(watch);
            [watch(), peer.join().unwrap()]
        });

        assert_eq!(
            output.iter().filter(|text| *text == "No events.\n").count(),
            1,
            "{output:?}"
        );
        assert!(
            output
                .iter()
                .any(|text| text.contains("One report for concurrent watchers")),
            "{output:?}"
        );
    }
}

#[test]
fn next_leaves_the_leads_open_question_in_the_questions_list() {
    let board = Board::start();
    board.send("questions", "note", "Open for the owner");

    assert_eq!(tick(&board), "No events.\n");
    assert!(
        board
            .run(&["mailbox", "--questions"])
            .contains("Open for the owner")
    );
}

#[test]
fn next_waits_silently_then_prints_one_live_message() {
    let board = Board::start();
    let worker = reporter(&board);
    let (mut watcher, lines) = start(&board);
    assert_eq!(
        lines.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );

    send_report(&board, &worker, "New report");

    let message = block_with(&lines, "reviewer sent a report to lead #1");
    assert!(message.contains("New report"), "{message}");
    assert!(watcher.0.wait().unwrap().success());
    assert!(lines.try_iter().next().is_none());
}

#[test]
fn next_waits_for_a_live_order_from_another_participant() {
    let board = Board::start();
    let (id, operator) = board.enrol("operator");
    board.run(&["grant", &id, "orders:send"]);
    let (mut watcher, lines) = start(&board);

    run(command(
        board.root.path(),
        &["send", "orders", "Choose the next check"],
    )
    .env("MALAK_SEAT", operator));

    let message = block_with(&lines, "operator sent a note to orders #1");
    assert!(message.contains("Choose the next check"), "{message}");
    assert!(watcher.0.wait().unwrap().success());
}

#[test]
fn next_ignores_the_leads_live_send() {
    let board = Board::start();
    let worker = reporter(&board);
    let (mut watcher, lines) = start(&board);

    board.send("orders", "note", "My own order");
    send_report(&board, &worker, "New report");

    let first = lines.recv_timeout(WATCHDOG).unwrap();
    assert!(
        first.contains("reviewer sent a report to lead #1"),
        "{first}"
    );
    assert!(watcher.0.wait().unwrap().success());
}

#[test]
fn next_ignores_the_leads_live_recipe_ask() {
    let board = Board::start();
    let worker = reporter(&board);
    let (mut watcher, lines) = start(&board);

    board.recipe_ask(&board.root.path().join("st/lead.seat"), "Ask the owner");
    send_report(&board, &worker, "New report");

    let first = lines.recv_timeout(WATCHDOG).unwrap();
    assert!(
        first.contains("reviewer sent a report to lead #1"),
        "{first}"
    );
    assert!(watcher.0.wait().unwrap().success());
}

#[test]
fn next_reports_a_workers_question_once() {
    let board = Board::start();
    let (_, worker) = board.asker("reviewer");
    let (mut watcher, lines) = start(&board);

    board.ask(&worker, "Ask the lead");

    let message = block_with(&lines, "reviewer sent a note to questions #1");
    assert!(message.contains("Ask the lead"), "{message}");
    assert!(watcher.0.wait().unwrap().success());
    assert_eq!(tick(&board), "No events.\n");
}

#[test]
fn next_catches_up_with_a_workers_question_posted_between_runs() {
    let board = Board::start();
    let (_, worker) = board.asker("reviewer");
    assert_eq!(tick(&board), "No events.\n");
    board.ask(&worker, "Posted between ticks");

    let output = tick(&board);

    assert!(output.contains("Posted between ticks"), "{output}");
}

#[test]
fn next_skips_shown_unacknowledged_mail_after_a_board_restart() {
    let mut board = Board::start();
    let worker = reporter(&board);
    send_report(&board, &worker, "First report");
    assert!(board.run(NEXT).contains("First report"));
    board.restart();

    assert_eq!(tick(&board), "No events.\n");
}

#[test]
fn next_prints_new_waiting_mail_while_a_shown_report_stays_unacknowledged() {
    let board = Board::start();
    let worker = reporter(&board);
    send_report(&board, &worker, "First report");
    assert!(board.run(NEXT).contains("First report"));
    send_report(&board, &worker, "New report");

    let output = board.run(NEXT);

    assert!(output.contains("New report"), "{output}");
    assert!(!output.contains("First report"), "{output}");
}

#[test]
fn next_repeats_unacknowledged_mail_when_the_hourly_reminder_is_due() {
    let board = Board::start();
    let worker = reporter(&board);
    send_report(&board, &worker, "Still waiting");
    assert!(board.run(NEXT).contains("Still waiting"));
    make_mail_reminder_due(&board);

    assert!(tick(&board).contains("Still waiting"));
    assert_eq!(tick(&board), "No events.\n");
}

#[test]
fn next_skips_the_hourly_reminder_for_acknowledged_mail() {
    let board = Board::start();
    let worker = reporter(&board);
    let receipt = send_report(&board, &worker, "Handled");
    assert!(board.run(NEXT).contains("Handled"));
    board.ack_as(&board.root.path().join("st/lead.seat"), "lead", &receipt);
    make_mail_reminder_due(&board);

    assert_eq!(tick(&board), "No events.\n");
}

#[test]
fn next_survives_a_graceful_board_restart() {
    let mut board = Board::start();
    let worker = reporter(&board);
    let (mut watcher, lines) = start(&board);

    board.restart();
    send_report(&board, &worker, "After restart");

    let message = block_with(&lines, "reviewer sent a report to lead #1");
    assert!(message.contains("After restart"), "{message}");
    assert!(watcher.0.wait().unwrap().success());
}

#[test]
fn next_survives_a_restart_longer_than_the_snapshot_attempt() {
    let mut board = Board::start();
    let (id, worker) = board.enrol("reviewer");
    board.run(&["grant", &id, "lead:send"]);
    board.send(&format!("to/{id}"), "task", "Pending worker task");
    let (mut watcher, lines) = start(&board);

    board.run(&["board", "stop"]);
    board.process.wait().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    board.process = launch_board(board.root.path());
    send_report(&board, &worker, "After delayed restart");

    let message = block_with(&lines, "reviewer sent a report to lead #1");
    assert!(message.contains("After delayed restart"), "{message}");
    assert!(watcher.0.wait().unwrap().success());
}

#[test]
fn next_times_out_without_printing_acknowledged_mail_or_historical_orders() {
    let board = Board::start();
    let old = board.send("lead", "note", "Acknowledged mail");
    board.ack_as(&board.root.path().join("st/lead.seat"), "lead", &old);
    board.post_order(None, "Historical order");

    let output = board.run(&[NEXT, &["--timeout", "1"]].concat());

    assert_eq!(output, "No events.\n");
}

#[test]
fn next_returns_a_reason_after_the_board_stays_down() {
    let mut board = Board::start();
    let (watcher, lines) = start(&board);
    board.run(&["board", "stop"]);
    board.process.wait().unwrap();

    assert_disconnected(watcher, lines, WATCHDOG);
}

#[test]
fn auxiliary_views_do_not_delay_the_stopped_boards_reason() {
    let mut board = Board::start();
    board.run(&["channel", "create", "calls"]);
    board.post_order(None, "Historical order");
    board.send("calls", "note", "Historical call note");
    let (watcher, lines) = start(&board);
    board.run(&["board", "stop"]);
    board.process.wait().unwrap();

    // Leave headroom above the tail's 30-second reconnect window, but not
    // enough for the auxiliary views to add their own retry windows.
    assert_disconnected(watcher, lines, Duration::from_secs(45));
}

fn assert_disconnected(mut watcher: Running, lines: Receiver<String>, timeout: Duration) {
    assert_eq!(
        lines.recv_timeout(timeout),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(!watcher.0.wait().unwrap().success());
    let mut diagnostics = String::new();
    watcher
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut diagnostics)
        .unwrap();
    assert!(
        diagnostics.contains("Reason  the link dropped and could not reconnect"),
        "{diagnostics}"
    );
}

#[test]
fn ack_after_next_names_the_read_that_gives_the_message() {
    let board = Board::start();
    let worker = reporter(&board);
    let sent = send_report(&board, &worker, "Shown by the watcher");
    assert!(board.run(NEXT).contains("Shown by the watcher"));

    let ack = ["ack", "lead", sent.position.as_str(), "--creation"];
    let refused = command(
        board.root.path(),
        &[&ack[..], &[sent.creation.as_str()]].concat(),
    )
    .output()
    .unwrap();

    assert_eq!(refused.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    let config = board.root.path().join("board.toml");
    assert!(
        stderr.contains(&format!("malak --config {} read lead", config.display())),
        "{stderr}"
    );
    assert!(
        stderr.contains("show a message without giving it"),
        "{stderr}"
    );
    board.run(&["read", "lead"]);
    board.run(&[&ack[..], &[sent.creation.as_str()]].concat());
}
