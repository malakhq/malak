//! Interrupted issuance has no temporary send capability.
use super::*;

#[test]
fn interrupted_reader_seat_issue_cannot_leave_cross_board_send_access() {
    let home = Fixture::new();
    let other = home.sibling("other", "d2");
    let top = home.sibling("top", "d3");
    home.start();
    other.start();
    let mut setup = top.owner(&["recipe", "org", "setup", BOARD, "other"]);
    home.recipe_environment(&mut setup);
    recipe_python_startup(
        &home,
        &mut setup,
        br#"import os, pathlib, subprocess
original = subprocess.run
def run(command, *args, **kwargs):
    if 'grant' in command and 'lead:read,get' in command:
        pathlib.Path(os.environ['HOME'], 'grant-failed').touch()
        return subprocess.CompletedProcess(command, 2, '', 'injected T3 grant failure')
    return original(command, *args, **kwargs)
subprocess.run = run
"#,
    );

    let result = output(owner_actor::command(setup, Some("top")));
    assert!(!result.status.success());
    assert!(home.home.path().join("grant-failed").exists());
    let roster: Value =
        serde_json::from_slice(&fs::read(top.state.join("org/roster.json")).unwrap()).unwrap();
    let seat = &roster["seats"][format!("lead:{BOARD}")][0];
    let status = other.status();
    let reader = status["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == seat["id"])
        .expect("the interrupted issue saved its participant for cleanup");

    assert!(
        reader["revoked"] == true
            || reader["grant"][1]
                .as_array()
                .unwrap()
                .iter()
                .all(|rule| rule[1].as_u64().unwrap() & 1 == 0),
        "interrupted T3 issue left an active write grant: {}",
        reader["grant"]
    );
}

#[test]
fn r006_inherited_foreign_lead_is_refused_before_reader_enrolment() {
    let home = Fixture::new();
    home.start();
    let other = home.sibling("other", "d2");
    other.start();
    let top = home.sibling("top", "d3");
    let before = other.status()["participants"].clone();
    let mut setup = top.owner(&["recipe", "org", "setup", BOARD, "other"]);
    home.recipe_environment(&mut setup);
    let result = output(setup);
    assert!(!result.status.success());
    assert_eq!(other.status()["participants"], before);
    assert!(!top.state.join("org/roster.json").exists());
}
