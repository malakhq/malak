//! Position limits across a roster and winning local configuration.
use super::*;

fn limits(top: &Fixture, values: Value) {
    let path = top.state.join("org/roster.json");
    let mut roster: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    roster["active_limits"] = values;
    fs::write(path, roster.to_string()).unwrap();
}
fn enrol(board: &Fixture, name: &str) -> Output {
    let mut command = board.owner(&["enrol", name, "--out"]);
    command.arg(board.home.path().join(name));
    output(command)
}

#[test]
fn organisation_sub_scope_counts_both_leads_and_excludes_readers() {
    let (top, a, b) = org::organisation();
    limits(&top, json!({"sub":1,"sub_scope":"organisation"}));
    assert!(enrol(&a, "first").status.success());
    let refused = enrol(&b, "second");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("1 of 1 in organisation scope"));
}

#[test]
fn the_roster_records_each_boards_pinned_public_key_as_its_id() {
    let (top, a, b) = org::organisation();
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let pin = |board: &Fixture| {
        malak_core::HandoverFile::read(board.state.join("lead.handover"))
            .unwrap()
            .board_key()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };

    assert_eq!(roster["top_board_id"], pin(&top));
    assert_eq!(roster["leads"][BOARD]["board_id"], pin(&a));
    assert_eq!(roster["leads"]["second"]["board_id"], pin(&b));
}

#[test]
fn an_alternate_config_for_the_same_board_keeps_its_organisation_limit() {
    let (top, a, _) = org::organisation();
    limits(&top, json!({"sub":1,"sub_scope":"organisation"}));
    assert!(enrol(&a, "first").status.success());
    let config = a.home.path().join("alternate.toml");
    fs::copy(&a.config, &config).unwrap();
    let alternate = Fixture {
        home: Rc::clone(&a.home),
        config,
        state: a.state.clone(),
    };

    let refused = enrol(&alternate, "second");

    assert!(!refused.status.success(), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("1 of 1 in organisation scope"));
}

#[test]
fn per_lead_sub_scope_keeps_separate_slots() {
    let (top, a, b) = org::organisation();
    limits(&top, json!({"sub":1,"sub_scope":"lead_board"}));
    assert!(enrol(&a, "first").status.success());
    assert!(enrol(&b, "second").status.success());
    assert!(!enrol(&a, "third").status.success());
}

#[test]
fn a_roster_override_warns_once_and_enforces_its_winning_limit() {
    let (top, a, _) = org::organisation();
    a.configure("[board.active_limits]\nsub = 9");
    limits(&top, json!({"sub":0}));
    let refused = enrol(&a, "sub");
    assert!(!refused.status.success());
    let error = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(error.matches("Warning: organisation roster").count(), 1);
    assert!(error.contains("0 of 0"));
}

#[test]
fn an_unreadable_unrelated_config_does_not_hide_the_roster_limit() {
    use std::os::unix::fs::PermissionsExt;
    let (top, a, _) = org::organisation();
    limits(&top, json!({"sub":0}));
    let unrelated = a.sibling("bad", "unused");
    fs::set_permissions(&unrelated.config, fs::Permissions::from_mode(0o666)).unwrap();

    let refused = enrol(&a, "sub");

    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("0 of 0"),
        "{refused:?}"
    );
}

#[test]
fn a_finished_lead_cannot_reactivate_past_the_roster_lead_limit() {
    let (top, _, b) = org::organisation();
    limits(&top, json!({"lead":1}));
    let mut ended = RunningWorker(Command::new("sleep").arg("120").spawn().unwrap());
    let mut bind = b.owner(&[
        "rekey",
        "lead",
        "--session",
        &ended.0.id().to_string(),
        "--out",
    ]);
    bind.arg(b.state.join("lead.handover"));
    run(bind);
    ended.0.kill().unwrap();
    ended.0.wait().unwrap();
    let mut rekey = b.owner(&[
        "rekey",
        "lead",
        "--session",
        &std::process::id().to_string(),
        "--out",
    ]);
    rekey.arg(b.state.join("lead.handover"));
    let refused = output(rekey);
    assert!(
        !refused.status.success(),
        "{refused:?}; board status after rekey: {}",
        b.status()
    );
    assert!(String::from_utf8_lossy(&refused.stderr).contains("active lead limit reached"));
}
