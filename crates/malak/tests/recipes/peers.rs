//! Peer acceptance scenarios use ordinary CLI clients and disposable boards.

use super::*;

struct OwnerMailbox(Child);

impl Drop for OwnerMailbox {
    fn drop(&mut self) {
        // The native owner parent forwards TERM and waits for its mailbox child.
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(self.0.id().try_into().unwrap()),
            nix::sys::signal::Signal::SIGTERM,
        );
        let _ = self.0.wait();
    }
}

fn peer(top: &Fixture, home: &Fixture, words: &[&str]) -> Command {
    let mut command = top.owner(words);
    home.recipe_environment(&mut command);
    command
}

fn post(top: &Fixture, home: &Fixture, body: &str) -> Value {
    serde_json::from_str(&run(peer(top, home, &["send", "--json", "peers", body]))).unwrap()
}

fn owner_post(top: &Fixture, words: &[&str]) -> Value {
    let mut command = top.owner(&["send", "--json"]);
    top.recipe_environment(&mut command);
    command.args(words);
    serde_json::from_str(&run(owner_actor::command(
        command,
        Some(&recipe_board_name(top)),
    )))
    .unwrap()
}

fn top_reader(top: &Fixture, name: &str) -> String {
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    roster["seats"][format!("lead:{name}")]
        .as_array()
        .unwrap()
        .iter()
        .find(|seat| seat["top"] == true)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}

fn person(top: &Fixture, id: &str) -> Value {
    top.status()["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == id)
        .unwrap()
        .clone()
}

fn without_peer_access(top: &Fixture, id: &str) -> Value {
    orders::without_channel_access(top, id, "peers");
    person(top, id)
}

fn upgrade(top: &Fixture) -> String {
    run(owner_actor::command(
        top.owner(&["upgrade", "--version", env!("CARGO_PKG_VERSION")]),
        Some("upgrade"),
    ))
}

fn has_peer_access(person: &Value, mask: u64) -> bool {
    person["grant"][1]
        .as_array()
        .unwrap()
        .iter()
        .any(|rule| rule == &json!(["peers", mask]))
}

fn reply_words<'a>(receipt: &'a Value, position: &'a str, body: &'a str) -> [&'a str; 6] {
    [
        "--reply-to",
        "peers",
        receipt["creation"].as_str().unwrap(),
        position,
        "peers",
        body,
    ]
}

fn inbox(home: &Fixture) -> Vec<Value> {
    let mut command = home.owner(&["read", "--json", "lead"]);
    home.recipe_environment(&mut command);
    messages(&run(command))
        .into_iter()
        .filter(|record| {
            record["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("peer-"))
        })
        .collect()
}

fn setting(top: &Fixture, key: &str, value: Value) {
    let path = top.state.join("org/roster.json");
    let mut roster: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    roster[key] = value;
    fs::write(path, roster.to_string()).unwrap();
}

fn reseat(top: &Fixture, name: &str) {
    let mut command = top.owner(&["recipe", "org", "reseat", name]);
    top.recipe_environment(&mut command);
    run(owner_actor::command(command, Some(name)));
}

fn chief(top: &Fixture) {
    top.start();
    setting(top, "top_lead", json!({"name":"chief"}));
    reseat(top, "chief");
}

fn pulse(top: &Fixture) -> Value {
    let mut command = top.owner(&["pulse", "--json"]);
    top.recipe_environment(&mut command);
    serde_json::from_str(&run(command)).unwrap()
}

#[test]
fn repeated_mentions_send_one_local_pointer_notice() {
    let (top, a, b) = org::organisation();
    let receipt = post(
        &top,
        &a,
        "@second @second first line\nPrivate second line remains on peers.",
    );
    assert!(receipt["trace"].is_string(), "{receipt}");
    let notices = inbox(&b);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0]["channel"], "lead");
    assert!(notices[0]["text"].as_str().unwrap().contains("malak ("));
    assert!(
        !notices[0]["text"]
            .as_str()
            .unwrap()
            .contains("Private second line")
    );
    assert_eq!(
        notices[0]["headers"]["reply_to"],
        json!(["peers", receipt["creation"], receipt["position"]])
    );
    assert_eq!(notices[0]["headers"]["trace"], receipt["trace"]);
}

#[test]
fn a_peer_reply_notifies_the_original_author() {
    let (top, a, b) = org::organisation();
    let receipt = post(&top, &a, "@second Can you check this?");
    run(peer(
        &top,
        &b,
        &[
            "send",
            "--json",
            "--reply-to",
            "peers",
            receipt["creation"].as_str().unwrap(),
            &receipt["position"].to_string(),
            "peers",
            "Checked.",
        ],
    ));
    let notices = inbox(&a);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0]["text"].as_str().unwrap().contains("Checked."));
}

#[test]
fn a_broadcast_notifies_each_lead_and_the_chief_once() {
    let (top, a, b) = org::organisation();
    chief(&top);
    post(&top, &a, "@all @second Coordination update.");
    assert_eq!(inbox(&a).len(), 1);
    assert_eq!(inbox(&b).len(), 1);
    assert_eq!(inbox(&top).len(), 1);
}

#[test]
fn an_unaddressed_note_sends_no_notice() {
    let (top, a, b) = org::organisation();
    post(&top, &a, "Status for anyone reading the shared channel.");
    assert!(inbox(&a).is_empty());
    assert!(inbox(&b).is_empty());
}

#[test]
fn unknown_mentions_are_refused_before_posting() {
    let (top, a, _) = org::organisation();
    let result = output(peer(&top, &a, &["send", "peers", "@unknown Help."]));
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("@unknown"));
    let records = messages(&run(peer(&top, &a, &["read", "--json", "peers"])));
    assert!(records.is_empty());
}

#[test]
fn peer_tasks_are_refused() {
    let (top, a, _) = org::organisation();
    let result = output(peer(
        &top,
        &a,
        &["send", "--kind", "task", "peers", "@second do this"],
    ));
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("must be notes"));
}

#[test]
fn a_lead_cannot_write_a_peer_note_on_another_lead_board() {
    let (_top, a, b) = org::organisation();
    let result = output(peer(&b, &a, &["send", "peers", "Unshared note."]));
    assert!(!result.status.success());
}

#[test]
fn the_hourly_limit_refuses_the_next_new_post_with_a_time() {
    let (top, a, _) = org::organisation();
    setting(&top, "peers_max_per_hour", json!(2));
    post(&top, &a, "First.");
    post(&top, &a, "Second.");
    let result = output(peer(&top, &a, &["send", "peers", "Third."]));
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("2 per hour") && error.contains("may post again"),
        "{error}"
    );
}

#[test]
fn a_zero_hourly_limit_is_refused_as_invalid_configuration() {
    let (top, a, _) = org::organisation();
    setting(&top, "peers_max_per_hour", json!(0));
    let result = output(peer(&top, &a, &["send", "peers", "Never accepted."]));
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("peers_max_per_hour must be a positive integer"),
        "{error}"
    );
    setting(&top, "peers_max_per_hour", json!(20));
    let records = messages(&run(peer(&top, &a, &["read", "--json", "peers"])));
    assert!(records.is_empty());
}

#[test]
fn owner_posts_are_unlimited_and_do_not_use_chief_slots() {
    let (top, _, _) = org::organisation();
    chief(&top);
    setting(&top, "peers_max_per_hour", json!(1));
    for _ in 0..3 {
        let receipt = owner_post(&top, &["peers", "An owner peer note."]);
        assert!(receipt["trace"].is_string(), "{receipt}");
    }
    post(&top, &top, "The chief's first post.");
    let refused = output(peer(
        &top,
        &top,
        &["send", "peers", "The chief's next post."],
    ));
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("1 per hour"));
}

#[test]
fn replies_to_owner_notes_clear_mentions_without_notifying_the_chief() {
    let (top, a, b) = org::organisation();
    chief(&top);
    setting(&top, "peers_nudge_after_ms", json!(0));
    let receipt = owner_post(&top, &["peers", "@second Please check for the owner."]);
    assert_eq!(inbox(&b).len(), 2);
    assert!(pulse(&top).to_string().contains("unanswered peer mention"));
    let position = receipt["position"].to_string();
    let words = reply_words(&receipt, &position, "Checked for the owner.");
    let mut command = peer(&top, &b, &["send"]);
    command.args(words);
    run(command);
    assert!(inbox(&top).is_empty());
    assert!(inbox(&a).is_empty());
    assert!(!pulse(&top).to_string().contains("unanswered peer mention"));
}

#[test]
fn the_owner_mailbox_lists_a_qualified_peer_reply_pointer() {
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;

    let (top, _, b) = org::organisation();
    chief(&top);
    let original = owner_post(&top, &["peers", "@second Please check for the owner."]);
    let position = original["position"].to_string();
    let mut command = peer(&top, &b, &["send", "--json"]);
    command.args(reply_words(
        &original,
        &position,
        "Checked for the owner.\nSecond line stays behind the link.",
    ));
    let receipt: Value = serde_json::from_str(&run(command)).unwrap();
    assert_eq!(receipt["trace"], original["trace"]);
    let mut command = top.owner(&["mailbox", "--plain"]);
    top.recipe_environment(&mut command);
    let mut watcher = OwnerMailbox(
        owner_actor::command(command, None)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = watcher.0.stdout.take().unwrap();
    let (send, receive) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            text.push_str(&line);
            text.push('\n');
            if text.contains("Peer reply from") && line.starts_with("Link ") {
                let _ = send.send(text);
                break;
            }
        }
    });
    let text = receive
        .recv_timeout(TEST_WATCHDOG)
        .expect("the owner mailbox did not show its qualified peer reply");
    reader.join().unwrap();
    assert!(text.contains("Checked for the owner."), "{text}");
    assert!(
        !text.contains("Second line stays behind the link."),
        "{text}"
    );
    assert!(
        text.contains(receipt["creation"].as_str().unwrap()),
        "{text}"
    );
    assert!(inbox(&top).is_empty());
}

#[test]
fn an_owner_reply_does_not_answer_a_chiefs_pending_mention() {
    let (top, a, _) = org::organisation();
    chief(&top);
    setting(&top, "peers_nudge_after_ms", json!(0));
    let receipt = post(&top, &a, "@chief Please check this.");
    assert_eq!(inbox(&top).len(), 2);
    assert!(pulse(&top).to_string().contains("unanswered peer mention"));
    let position = receipt["position"].to_string();
    owner_post(
        &top,
        &reply_words(&receipt, &position, "Owner context only."),
    );
    assert!(pulse(&top).to_string().contains("unanswered peer mention"));
    let mut command = peer(&top, &top, &["send"]);
    command.args(reply_words(&receipt, &position, "The chief answered."));
    run(command);
    assert!(!pulse(&top).to_string().contains("unanswered peer mention"));
}

#[test]
fn retrying_a_post_at_the_limit_uses_its_original_slot() {
    let (top, a, _) = org::organisation();
    setting(&top, "peers_max_per_hour", json!(1));
    let words = ["send", "--json", "--id", "peer-retry", "peers", "Once."];
    run(peer(&top, &a, &words));
    let retry: Value = serde_json::from_str(&run(peer(&top, &a, &words))).unwrap();
    assert_eq!(retry["duplicate"], true);
}

#[test]
fn an_unanswered_mention_gets_only_one_reminder() {
    let (top, a, b) = org::organisation();
    setting(&top, "peers_nudge_after_ms", json!(0));
    post(&top, &a, "@second Please reply.");
    assert_eq!(inbox(&b).len(), 2);
    let mut command = b.owner(&["read", "--ack", "lead"]);
    b.recipe_environment(&mut command);
    run(command);
    assert!(inbox(&b).is_empty());
}

#[test]
fn broadcasts_do_not_get_reminders() {
    let (top, a, b) = org::organisation();
    setting(&top, "peers_nudge_after_ms", json!(0));
    post(&top, &a, "@all Please read.");
    assert_eq!(inbox(&b).len(), 1);
}

#[test]
fn a_nudged_mention_stays_on_pulse_until_its_recipient_replies() {
    let (top, a, b) = org::organisation();
    chief(&top);
    setting(&top, "peers_nudge_after_ms", json!(0));
    let receipt = post(&top, &a, "@second Please reply.");
    let notices = inbox(&b);
    let before = pulse(&top);
    assert!(
        before.to_string().contains("unanswered peer mention"),
        "pulse: {before}; notices: {notices:?}"
    );
    run(peer(
        &top,
        &b,
        &[
            "send",
            "--reply-to",
            "peers",
            receipt["creation"].as_str().unwrap(),
            &receipt["position"].to_string(),
            "peers",
            "Answered.",
        ],
    ));
    assert!(!pulse(&top).to_string().contains("unanswered peer mention"));
}

#[test]
fn the_home_watcher_surfaces_peer_notices() {
    let (top, a, b) = org::organisation();
    post(&top, &a, "@second Watch this.");
    let mut command = b.owner(&[
        "mailbox",
        "--plain",
        "--for",
        "lead",
        "--next",
        "--timeout",
        "2",
    ]);
    b.recipe_environment(&mut command);
    let watched = run(command);
    assert!(watched.contains("Watch this."), "{watched}");
}

#[test]
fn a_running_home_watcher_surfaces_a_new_peer_notice() {
    use std::io::Read;

    let (top, a, b) = org::organisation();
    let mut command = b.owner(&[
        "mailbox",
        "--plain",
        "--for",
        "lead",
        "--next",
        "--timeout",
        "10",
    ]);
    b.recipe_environment(&mut command);
    let mut watcher = RunningWorker(
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let door = fs::File::open(b.home.path().join("s2/o")).unwrap();
    wait_for_event("the peer recipient's live watcher", || {
        match door.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => Some(()),
            Ok(()) => {
                door.unlock().unwrap();
                None
            }
            Err(error) => panic!("could not check watcher lock: {error}"),
        }
    });
    post(&top, &a, "@second New while watching.");
    assert!(watcher.0.wait().unwrap().success());
    let mut watched = String::new();
    watcher
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut watched)
        .unwrap();
    assert!(watched.contains("New while watching."), "{watched}");
}

#[test]
fn a_reply_reaches_its_author_after_the_authors_top_seat_is_replaced() {
    let (top, a, b) = org::organisation();
    let receipt = post(&top, &a, "@second Please check.");
    reseat(&top, BOARD);
    run(peer(
        &top,
        &b,
        &[
            "send",
            "--reply-to",
            "peers",
            receipt["creation"].as_str().unwrap(),
            &receipt["position"].to_string(),
            "peers",
            "Checked after your restart.",
        ],
    ));
    let notices = inbox(&a);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0]["text"]
            .as_str()
            .unwrap()
            .contains("Checked after your restart.")
    );
}

#[test]
fn a_replacement_recipient_can_answer_an_old_mention() {
    let (top, a, b) = org::organisation();
    chief(&top);
    setting(&top, "peers_nudge_after_ms", json!(0));
    let receipt = post(&top, &a, "@second Please check.");
    reseat(&top, "second");
    assert_eq!(inbox(&b).len(), 2);
    assert!(pulse(&top).to_string().contains("unanswered peer mention"));
    run(peer(
        &top,
        &b,
        &[
            "send",
            "--reply-to",
            "peers",
            receipt["creation"].as_str().unwrap(),
            &receipt["position"].to_string(),
            "peers",
            "Checked with the new seat.",
        ],
    ));
    assert!(!pulse(&top).to_string().contains("unanswered peer mention"));
}

#[test]
fn replacing_a_top_seat_does_not_reset_its_leads_posting_limit() {
    let (top, a, _) = org::organisation();
    setting(&top, "peers_max_per_hour", json!(1));
    post(&top, &a, "First.");
    reseat(&top, BOARD);
    let result = output(peer(&top, &a, &["send", "peers", "Second."]));
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("peer posting limit"));
}

#[test]
fn rekeying_a_recipient_keeps_its_retained_peer_conversation() {
    let (top, a, b) = org::organisation();
    let receipt = post(&top, &a, "@second Please check before rotation.");
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let seat = roster["seats"]["lead:second"]
        .as_array()
        .unwrap()
        .iter()
        .find(|seat| seat["top"] == true)
        .unwrap();
    let id = seat["id"].as_str().unwrap();
    let path = seat["seat"].as_str().unwrap();
    run(top.owner(&[
        "rekey",
        id,
        "--session",
        &std::process::id().to_string(),
        "--out",
        path,
    ]));
    assert_eq!(inbox(&b).len(), 1);
    run(peer(
        &top,
        &b,
        &[
            "send",
            "--reply-to",
            "peers",
            receipt["creation"].as_str().unwrap(),
            &receipt["position"].to_string(),
            "peers",
            "Checked after rotation.",
        ],
    ));
    assert_eq!(inbox(&a).len(), 1);
}

#[test]
fn organisation_wide_rekey_preserves_retained_peer_routing() {
    let (top, a, b) = org::organisation();
    let receipt = post(&top, &a, "@second Please check before rekey.");
    let mut command = top.owner(&[]);
    command.args(["rekey", "--everywhere"]);
    run(owner_actor::command(command, Some("rekey")));
    assert_eq!(inbox(&b).len(), 1);
    run(peer(
        &top,
        &b,
        &[
            "send",
            "--reply-to",
            "peers",
            receipt["creation"].as_str().unwrap(),
            &receipt["position"].to_string(),
            "peers",
            "Checked after organisation rekey.",
        ],
    ));
    let notices = inbox(&a);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0]["text"]
            .as_str()
            .unwrap()
            .contains("Checked after organisation rekey.")
    );
}

#[test]
fn an_interrupted_notice_checkpoint_retries_without_duplicating_mail() {
    let (top, a, b) = org::organisation();
    post(&top, &a, "@second Once, despite a checkpoint retry.");
    assert_eq!(inbox(&b).len(), 1);
    // Model interruption between the accepted local SEND and checkpoint write.
    let path = b.state.join("org/peers-received.json");
    let mut checkpoint: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    checkpoint["next"] = json!(1);
    checkpoint["pending"] = json!({});
    fs::write(path, checkpoint.to_string()).unwrap();
    assert_eq!(inbox(&b).len(), 1);
}

#[test]
fn a_retained_post_recovers_its_slot_after_an_interrupted_rate_checkpoint() {
    let (top, a, _) = org::organisation();
    setting(&top, "peers_max_per_hour", json!(1));
    post(&top, &a, "Accepted before the ledger checkpoint.");
    fs::remove_file(top.state.join("org/peers-rate.json")).unwrap();
    let result = output(peer(&top, &a, &["send", "peers", "Must still be refused."]));
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("peer posting limit"));
}

#[test]
fn a_lost_rate_checkpoint_catches_up_in_bounded_shared_steps() {
    let (top, a, b) = org::organisation();
    top.configure("[board.rail_sync]\ncatchup_batch = 1");
    setting(&top, "peers_max_per_hour", json!(3));
    for _ in 0..3 {
        post(&top, &a, "Accepted before the lost checkpoint.");
    }
    fs::remove_file(top.state.join("org/peers-rate.json")).unwrap();
    let words = ["send", "--id", "after-catchup", "peers", "New from second."];
    for _ in 0..2 {
        let result = output(peer(&top, &b, &words));
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("peers catching up; retry now"), "{error}");
    }
    run(peer(&top, &b, &words));
    let result = output(peer(
        &top,
        &a,
        &["send", "peers", "First is still at its cap."],
    ));
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("3 per hour"));
}

#[test]
fn a_known_accepted_retry_reuses_its_slot_while_the_ledger_catches_up() {
    let (top, a, _) = org::organisation();
    top.configure("[board.rail_sync]\ncatchup_batch = 1");
    let words = ["send", "--json", "--id", "known-retry", "peers", "Once."];
    run(peer(&top, &a, &words));
    for _ in 0..3 {
        owner_post(
            &top,
            &["peers", "Owner traffic while the ledger is behind."],
        );
    }
    let receipt: Value = serde_json::from_str(&run(peer(&top, &a, &words))).unwrap();
    assert_eq!(receipt["duplicate"], true);
}

#[test]
fn owner_posts_skip_a_cold_rate_ledger() {
    let (top, a, _) = org::organisation();
    top.configure("[board.rail_sync]\ncatchup_batch = 1");
    for _ in 0..3 {
        post(&top, &a, "Retained source before a cold ledger.");
    }
    fs::remove_file(top.state.join("org/peers-rate.json")).unwrap();
    setting(&top, "peers_max_per_hour", json!(1));
    for _ in 0..3 {
        owner_post(&top, &["peers", "Owner bypasses ledger catch-up."]);
    }
}

#[test]
fn a_recreated_peers_channel_does_not_reuse_an_old_message_ids_slot() {
    let (top, a, _) = org::organisation();
    setting(&top, "peers_max_per_hour", json!(1));
    let words = [
        "send",
        "--id",
        "same-id",
        "peers",
        "A new creation is a new post.",
    ];
    run(peer(&top, &a, &words));
    for action in ["remove", "create"] {
        let mut command = top.owner(&["channel", action, "peers"]);
        top.recipe_environment(&mut command);
        run(owner_actor::command(
            command,
            Some(&recipe_board_name(&top)),
        ));
    }
    let result = output(peer(&top, &a, &words));
    assert!(
        !result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("1 per hour"));
}

#[test]
fn catching_up_reads_replies_before_sending_a_reminder() {
    let (top, a, b) = org::organisation();
    b.configure("[board.rail_sync]\ncatchup_batch = 1");
    setting(&top, "peers_nudge_after_ms", json!(0));
    let receipt = post(&top, &a, "@second Please check.");
    run(peer(
        &top,
        &b,
        &[
            "send",
            "--reply-to",
            "peers",
            receipt["creation"].as_str().unwrap(),
            &receipt["position"].to_string(),
            "peers",
            "Already answered.",
        ],
    ));
    post(&top, &a, "@second A newer request.");
    assert_eq!(inbox(&b).len(), 1);
    let notices = inbox(&b);
    let reminders = notices
        .iter()
        .filter(|note| note["id"].as_str().unwrap().starts_with("peer-reminder-"))
        .collect::<Vec<_>>();
    assert_eq!(reminders.len(), 1, "{notices:?}");
    assert!(
        reminders[0]["text"]
            .as_str()
            .unwrap()
            .contains("A newer request.")
    );
}

#[test]
fn pulse_discloses_bounded_peer_catch_up() {
    let (top, a, _) = org::organisation();
    chief(&top);
    top.configure("[board.rail_sync]\ncatchup_batch = 1");
    post(&top, &a, "First.");
    post(&top, &a, "Second.");
    assert!(pulse(&top).to_string().contains("peers catching up"));
    assert!(!pulse(&top).to_string().contains("peers catching up"));
    let checkpoint: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/peers-pulse.json")).unwrap()).unwrap();
    assert_eq!(checkpoint["next"], 3);
}

#[test]
fn trimming_a_local_reminder_does_not_hide_an_unanswered_peer_note() {
    let (top, a, b) = org::organisation();
    chief(&top);
    setting(&top, "peers_nudge_after_ms", json!(0));
    post(&top, &a, "@second Still waiting.");
    assert_eq!(inbox(&b).len(), 2);
    let head = b.status()["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "lead")
        .unwrap()["head"]
        .as_u64()
        .unwrap();
    run(b.owner(&["trim", "lead", &head.to_string()]));
    // The chief has never read the reminder. Only its accepted receipt remains.
    assert!(pulse(&top).to_string().contains("unanswered peer mention"));
}

#[test]
fn trimming_the_peer_source_removes_its_unanswered_pulse_item() {
    let (top, a, b) = org::organisation();
    chief(&top);
    setting(&top, "peers_nudge_after_ms", json!(0));
    post(&top, &a, "@second Wait until answered or trimmed.");
    inbox(&b);
    assert!(pulse(&top).to_string().contains("unanswered peer mention"));
    run(top.owner(&["trim", "peers", "2"]));
    assert!(!pulse(&top).to_string().contains("unanswered peer mention"));
}

#[test]
fn peers_on_a_standalone_board_is_an_ordinary_channel() {
    let board = Fixture::new();
    board.start();
    run(board.owner(&["channel", "create", "peers"]));
    board.lead(&[
        "send",
        "--kind",
        "task",
        "peers",
        "@unknown is opaque here.",
    ]);
    let records = messages(&board.lead(&["read", "--json", "peers"]));
    assert_eq!(records[0]["kind"], "task");
    assert!(!board.state.join("org/peers-rate.json").exists());
}

#[test]
fn a_generic_sub_grant_cannot_read_top_board_peers() {
    let (top, a, _) = org::organisation();
    post(&top, &a, "Shared by leads only.");
    let seat = top.enrol("sub", &["peers:send,read,get"]);
    let mut command = top.owner(&["read", "peers"]);
    command.env("MALAK_SEAT", seat);
    let result = output(command);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("subs and workers have no access"));
}

#[test]
fn a_lead_can_post_with_its_own_registered_top_seat() {
    let (top, a, b) = org::organisation();
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let seat = roster["seats"][&*format!("lead:{BOARD}")]
        .as_array()
        .unwrap()
        .iter()
        .find(|seat| seat["top"] == true)
        .unwrap();
    let mut command = top.owner(&["send", "peers", "@second From my registered top seat."]);
    command.env("MALAK_SEAT", seat["seat"].as_str().unwrap());
    run(command);
    assert_eq!(inbox(&b).len(), 1);
    assert!(inbox(&a).is_empty());
}

#[test]
fn an_agent_cannot_select_the_owner_seat_for_peer_posts() {
    let (top, a, _) = org::organisation();
    let mut command = peer(&top, &a, &["send", "peers", "Borrowed owner authority."]);
    command.env("MALAK_SEAT", top.state.join("owner.seat"));
    let result = output(command);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("owner order seat"));
    assert!(messages(&run(peer(&top, &a, &["read", "--json", "peers"]))).is_empty());
}

#[test]
fn upgrade_creates_peers_and_restores_only_its_registered_top_access() {
    let (top, a, b) = org::organisation();
    let reader = top_reader(&top, BOARD);
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let owner = roster["owner"]["id"].as_str().unwrap();
    without_peer_access(&top, &reader);
    without_peer_access(&top, owner);
    let other_board = b.status()["participants"].clone();
    let mut command = top.owner(&["channel", "remove", "peers"]);
    top.recipe_environment(&mut command);
    run(owner_actor::command(
        command,
        Some(&recipe_board_name(&top)),
    ));
    let result = upgrade(&top);
    assert!(result.contains("Added peer access to 2 seats."), "{result}");
    assert!(has_peer_access(&person(&top, &reader), 7));
    assert!(has_peer_access(&person(&top, owner), 5));
    assert_eq!(b.status()["participants"], other_board);
    post(&top, &a, "@second Available after upgrade.");
    assert_eq!(inbox(&b).len(), 1);
    owner_post(&top, &["peers", "Owner access after upgrade."]);
    let second = upgrade(&top);
    assert!(!second.contains("Added peer access"), "{second}");
}

#[test]
fn upgrade_skips_an_unresolved_peer_reader_and_migrates_a_verified_one() {
    let (top, _, _) = org::organisation();
    let unresolved = top_reader(&top, BOARD);
    let verified = top_reader(&top, "second");
    let before = without_peer_access(&top, &unresolved);
    without_peer_access(&top, &verified);
    let path = top.state.join("org/roster.json");
    let mut roster: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let seat = roster["seats"][format!("lead:{BOARD}")]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|seat| seat["id"] == unresolved)
        .unwrap();
    seat.as_object_mut().unwrap().remove("board_id");
    seat["config"] = json!(top.home.path().join("missing-peer-alias.toml"));
    fs::write(path, roster.to_string()).unwrap();
    let result = upgrade(&top);
    assert!(
        result.contains("Skipped") && result.contains(&unresolved),
        "{result}"
    );
    assert_eq!(person(&top, &unresolved), before);
    assert!(has_peer_access(&person(&top, &verified), 7));
}

#[test]
fn upgrade_lists_and_skips_peer_owner_access_with_an_unresolved_top() {
    let (top, _, _) = org::organisation();
    let path = top.state.join("org/roster.json");
    let mut roster: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let owner = roster["owner"]["id"].as_str().unwrap().to_owned();
    let before = without_peer_access(&top, &owner);
    roster.as_object_mut().unwrap().remove("top_board_id");
    roster["top"] = json!(top.home.path().join("missing-peer-top.toml"));
    fs::write(path, roster.to_string()).unwrap();
    let result = upgrade(&top);
    assert!(
        result.contains("Skipped") && result.contains(&owner),
        "{result}"
    );
    assert_eq!(person(&top, &owner), before);
}

#[test]
fn a_conflicting_chief_label_is_refused_before_requesting_confirmation() {
    let (top, _, _) = org::organisation();
    let mut command = top.owner(&[
        "recipe",
        "top",
        "add",
        BOARD,
        "--session",
        &std::process::id().to_string(),
    ]);
    top.recipe_environment(&mut command);
    let result = output(owner_actor::command(command, Some(BOARD)));
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("chief of staff 'malak' and lead 'malak'"),
        "{error}"
    );
    assert!(!error.contains("Type malak"), "{error}");
}
