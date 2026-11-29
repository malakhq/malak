//! The owner run remains narrow after its read-only Seat binds.
use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn a_planned_owner_launch_uses_only_its_worker_key_and_rejects_replay() {
    let home = BoardHome::new();
    let script = home.path().join("planned_demo.py");
    fs::write(&script, include_bytes!("../fixtures/planned_demo.py")).unwrap();
    let mut command = Command::new("python3");
    command
        .arg("-B")
        .arg(script)
        .arg(home.path())
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes"))
        .env("HOME", home.path())
        .env("MALAK_BOARD_HOME", home.path().join(".malak"))
        .env("XDG_CONFIG_HOME", home.path().join(".malak"))
        .env("MALAK_RECIPE_EXE", MALAK)
        .env("MALAK_CALLER_RUN", std::process::id().to_string());
    let result = owner_actor::command(command, Some("start demo"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("PLANNED DEMO OWNER LAUNCH PASS"));
    assert_eq!(
        fs::metadata(home.path()).unwrap().permissions().mode() & 0o077,
        0
    );
}
