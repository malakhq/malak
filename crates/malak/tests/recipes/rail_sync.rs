//! Incremental catch-up and recovery through real private board connections.

use super::*;

fn tick(board: &Fixture) -> Output {
    let mut command = board.owner(&["send", "selftest/lead", "sync tick"]);
    board.recipe_environment(&mut command);
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

fn caught_up(board: &Fixture) {
    // Owner claim notices are posted asynchronously. Include the fixture's
    // accepted-lead notice before asserting that no new messages remain.
    wait_for_event("the bound fixture lead's accepted-claim notice", || {
        messages(&board.lead(&["read", "--json", "lead"]))
            .into_iter()
            .find(|record| {
                record["id"].as_str().is_some_and(|id| {
                    id.starts_with("malak:claim-lead-") && id.ends_with("-accepted")
                })
            })
    });
    tick(board);
    tick(board);
}

fn sync_cost(board: &Fixture, counter: &counted_lead::CountedLead) -> u64 {
    let before = counter.calls();
    tick(board);
    counter.calls() - before - 1
}

fn cursor(board: &Fixture) -> Value {
    serde_json::from_slice(&fs::read(board.state.join("org/rail-sync.json")).unwrap()).unwrap()
}

fn write_cursor(board: &Fixture, value: &Value) {
    fs::write(
        board.state.join("org/rail-sync.json"),
        serde_json::to_vec(value).unwrap(),
    )
    .unwrap();
}

fn retirement_source(board: &Fixture, retirement: &Value) -> Value {
    serde_json::from_str(&board.lead(&[
        "send",
        "--json",
        "top/ramp",
        &format!("Type: ramp\nStep: interrupted switch superseded\n\n{retirement}"),
    ]))
    .unwrap()
}

fn select_top(board: &Fixture, retirement: &Value) {
    let path = board.state.join("org/roster.json");
    let mut roster: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    roster["top_lead"] = json!({"name":"test top", "fingerprint":participant(&board.status(), "lead")["fingerprint"],
        "ramp_id":"lead", "retirement":retirement});
    fs::write(path, serde_json::to_vec(&roster).unwrap()).unwrap();
}

#[test]
fn new_messages_cost_one_get_each_after_a_client_restart() {
    let board = bound_chief();
    completed_worker(&board);
    caught_up(&board);
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    assert_eq!(sync_cost(&board, &counter), 0);
    retained::seed(&board.state.join("lead.handover"), "lead", 3);
    assert_eq!(sync_cost(&board, &counter), 3);
    assert_eq!(sync_cost(&board, &counter), 0);
}

#[test]
fn delayed_exit_evidence_is_resolved_after_the_lead_position_passed() {
    let board = bound_chief();
    completed_worker(&board);
    let launch = fs::read_dir(board.state.join("launches"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .unwrap();
    let evidence = fs::read(&launch).unwrap();
    let mut delayed: Value = serde_json::from_slice(&evidence).unwrap();
    for field in [
        "report",
        "report_receipt",
        "last_report",
        "last_report_receipt",
    ] {
        delayed.as_object_mut().unwrap().remove(field);
    }
    fs::write(&launch, serde_json::to_vec(&delayed).unwrap()).unwrap();
    caught_up(&board);
    let position = cursor(&board)["channels"]["lead"]["next"].clone();
    assert_eq!(
        rail_snapshot(&board).0["items"].as_array().unwrap().len(),
        1
    );
    fs::write(&launch, evidence).unwrap();
    let (snapshot, warning) = rail_snapshot(&board);
    assert!(warning.is_empty(), "{warning}");
    assert_eq!(
        snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["event"] == "finished")
            .count(),
        1
    );
    assert_eq!(cursor(&board)["channels"]["lead"]["next"], position);
}

#[test]
fn a_dropped_get_does_not_advance_saved_positions() {
    let board = bound_chief();
    caught_up(&board);
    retained::seed(&board.state.join("lead.handover"), "lead", 3);
    let before = cursor(&board);
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    counter.drop_reply_after(2);
    assert!(String::from_utf8_lossy(&tick(&board).stderr).contains("Rail publication pending:"));
    assert_eq!(cursor(&board)["channels"], before["channels"]);
    assert_eq!(sync_cost(&board, &counter), 3);
    assert_eq!(sync_cost(&board, &counter), 0);
}

#[test]
fn a_lost_publication_reply_does_not_duplicate_the_rail_note() {
    let board = bound_chief();
    caught_up(&board);
    completed_worker(&board);
    // The two source GETs precede the first lifecycle SEND.
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    counter.drop_reply_after(3);
    assert!(String::from_utf8_lossy(&tick(&board).stderr).contains("Rail publication pending:"));
    assert_eq!(rail_head(&board), 2);
    caught_up(&board);
    let (snapshot, warning) = rail_snapshot(&board);
    assert!(warning.is_empty(), "{warning}");
    let items = snapshot["items"].as_array().unwrap();
    for event in ["started", "finished"] {
        assert_eq!(
            items.iter().filter(|item| item["event"] == event).count(),
            1,
            "{snapshot}"
        );
    }
}

#[test]
fn a_board_run_change_forces_one_rescan() {
    let board = bound_chief();
    completed_worker(&board);
    caught_up(&board);
    let previous_run = cursor(&board)["run"].clone();
    run(board.owner(&["board", "stop"]));
    board.start();
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    assert!(sync_cost(&board, &counter) > 0);
    assert_ne!(cursor(&board)["run"], previous_run);
    assert_eq!(sync_cost(&board, &counter), 0);
    assert_eq!(
        rail_snapshot(&board).0["items"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn invalid_or_foreign_cursor_state_is_rebuilt_once() {
    let board = bound_chief();
    completed_worker(&board);
    caught_up(&board);
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    for damaged in [
        json!(null),
        {
            let mut saved = cursor(&board);
            saved["board"] = json!("0".repeat(64));
            saved
        },
        {
            let mut saved = cursor(&board);
            saved["channels"]["lead"]["next"] = json!(0);
            saved
        },
    ] {
        write_cursor(&board, &damaged);
        let first = sync_cost(&board, &counter);
        if first == 0 {
            let mut saved = cursor(&board);
            saved["budget"] = json!([]); // advance the test's logical budget window
            write_cursor(&board, &saved);
            assert!(sync_cost(&board, &counter) > 0);
        }
        assert_eq!(sync_cost(&board, &counter), 0);
    }
}

#[test]
fn a_missing_ledger_rebuilds_from_rail_even_with_an_existing_cursor() {
    let board = bound_chief();
    completed_worker(&board);
    caught_up(&board);
    let head = rail_head(&board);
    fs::remove_file(board.state.join("org/rail-published.json")).unwrap();
    caught_up(&board);
    assert_eq!(rail_head(&board), head);
    assert_eq!(
        rail_snapshot(&board).0["items"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn partial_rail_rebuild_finishes_before_old_sources_can_publish() {
    let board = bound_chief();
    completed_worker(&board);
    caught_up(&board);
    board.configure("[board.rail_sync]\ncatchup_batch = 1");
    let head = rail_head(&board);
    fs::remove_file(board.state.join("org/rail-published.json")).unwrap();
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    for _ in 0..10 {
        let calls = sync_cost(&board, &counter);
        assert!(
            calls <= 2,
            "one new rail note plus at most one original GET"
        );
        assert_eq!(rail_head(&board), head);
        if calls == 0 {
            break;
        }
    }
    assert_eq!(sync_cost(&board, &counter), 0);
}

#[test]
fn a_malformed_lifecycle_note_does_not_stop_source_catchup() {
    let board = bound_chief();
    let status = board.status();
    let creation = &status["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "lead")
        .unwrap()["creation"];
    board.lead(&[
        "send",
        "rail",
        &format!(
            "Type: rail\nEvent: started\nSubject: invalid\nLink: {}",
            json!([BOARD, "lead", creation, 0])
        ),
    ]);
    completed_worker(&board);
    let (snapshot, warning) = rail_snapshot(&board);
    assert!(warning.is_empty(), "{warning}");
    assert_eq!(
        snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "rail")
            .count(),
        2
    );
}

#[test]
fn a_switch_verifies_its_indexed_original_behind_the_saved_position() {
    let board = bound_chief();
    let retirement = json!({"candidate":"old", "retired_by":{"pid":123}});
    let source = retirement_source(&board, &retirement);
    caught_up(&board);
    assert_eq!(cursor(&board)["ramps"].as_object().unwrap().len(), 1);
    select_top(&board, &retirement);
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    assert_eq!(sync_cost(&board, &counter), 3);
    assert_eq!(cursor(&board)["ramps"], json!({}));
    let snapshot = rail_snapshot(&board).0;
    let event = snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"] == "interrupted switch superseded")
        .unwrap();
    assert_eq!(
        event["link"],
        json!([BOARD, "top/ramp", source["creation"], source["position"]])
    );
    assert_eq!(sync_cost(&board, &counter), 0);
}

#[test]
fn an_evicted_ramp_source_uses_a_bounded_recent_fallback() {
    let board = bound_chief();
    board.configure("[board.rail_sync]\nramp_source_limit = 2");
    let retirement = json!({"candidate":"old", "retired_by":{"pid":123}});
    let original = retirement_source(&board, &retirement);
    for index in 0..4 {
        retirement_source(&board, &json!({"candidate":format!("other-{index}")}));
    }
    caught_up(&board);
    assert_eq!(cursor(&board)["ramps"].as_object().unwrap().len(), 2);
    select_top(&board, &retirement);
    let counter = counted_lead::CountedLead::open(&board.state.join("lead.handover"));
    // Two recent originals, one explanatory note, and two rail notes.
    assert_eq!(sync_cost(&board, &counter), 5);
    let snapshot = rail_snapshot(&board).0;
    let event = snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"] == "interrupted switch superseded")
        .unwrap();
    assert_ne!(event["link"][3], original["position"]);
    assert_eq!(sync_cost(&board, &counter), 0);
}
