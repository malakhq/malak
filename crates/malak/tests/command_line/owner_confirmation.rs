//! Command effects control prompts, never caller scope.
use super::*;

pub(super) fn owner(board: &Fixture, words: &[&str], confirmation: Option<&str>) -> Command {
    let mut command = Command::new(MALAK);
    command
        .arg("--config")
        .arg(&board.config)
        .args(words)
        .env("HOME", board.socket.path())
        .env("MALAK_BOARD_HOME", board.socket.path().join(".malak"));
    owner_actor::command(command, confirmation)
}

fn inspect(words: &[&str]) {
    let board = Fixture::new();
    let expected = run(&mut owner(
        &board,
        words,
        Some(&crate_board_name(&board.config)),
    ));
    let result = owner(&board, words, None).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(String::from_utf8(result.stdout).unwrap(), expected);
    assert!(!String::from_utf8_lossy(&result.stderr).contains("Type "));
}

#[test]
fn owner_board_status_needs_no_terminal_and_keeps_its_output() {
    inspect(&["board", "status", "--json"]);
}

#[test]
fn owner_recipe_metadata_needs_no_terminal_and_keeps_its_output() {
    inspect(&["recipe", "__board-status"]);
}

fn changing(words: &[&str], operation: &str, participant: &str) {
    let board = Fixture::new();
    let name = crate_board_name(&board.config);
    let result = owner(&board, words, Some("incorrect-confirmation"))
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&result.stderr);
    let expected = if operation == "release" {
        format!("Type {participant} to release its session claim: ")
    } else {
        format!("Type {name} to {operation} {participant}: ")
    };
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(errors.contains(&expected), "{errors}");
    assert!(
        errors.contains("owner confirmation did not match"),
        "{errors}"
    );
    assert!(board.status()["run"].is_string());
}

macro_rules! changing_command {
    ($test:ident, $operation:literal, $participant:literal, [$($word:literal),+]) => {
        #[test]
        fn $test() {
            changing(&[$($word),+], $operation, $participant);
        }
    };
}

changing_command!(
    existing_board_start_keeps_its_prompt,
    "board start",
    "board",
    ["board", "start", "--detach"]
);
changing_command!(
    running_board_stop_keeps_its_prompt,
    "board stop",
    "board",
    ["board", "stop"]
);
changing_command!(
    rekey_keeps_its_prompt,
    "rekey",
    "lead",
    ["rekey", "lead", "--out", "replacement.seat"]
);
changing_command!(
    release_keeps_its_target_prompt,
    "release",
    "lead",
    ["release", "lead"]
);
changing_command!(
    revoke_keeps_its_prompt,
    "revoke",
    "missing",
    ["revoke", "missing"]
);
changing_command!(
    channel_create_keeps_its_prompt,
    "channel create",
    "scratch",
    ["channel", "create", "scratch"]
);
changing_command!(
    channel_remove_keeps_its_prompt,
    "channel remove",
    "lead",
    ["channel", "remove", "lead"]
);
changing_command!(trim_keeps_its_prompt, "trim", "lead", ["trim", "lead", "1"]);
changing_command!(
    grant_keeps_its_prompt,
    "grant",
    "lead",
    ["grant", "lead", "lead:send"]
);
changing_command!(
    recover_inspection_keeps_its_prompt,
    "recover",
    "board",
    ["recover"]
);
changing_command!(
    recover_apply_keeps_its_prompt,
    "recover",
    "board",
    ["recover", "--apply", "plan"]
);
changing_command!(
    recover_withdraw_keeps_its_prompt,
    "recover",
    "board",
    ["recover", "--withdraw", "plan"]
);
changing_command!(
    enrol_keeps_its_prompt,
    "enrol",
    "alice",
    ["enrol", "alice", "--out", "new.seat"]
);
changing_command!(
    reissue_keeps_its_prompt,
    "reissue",
    "lead",
    [
        "reissue",
        "lead",
        "--grant",
        "lead:send",
        "--out",
        "replacement.seat"
    ]
);

#[test]
fn private_board_creation_keeps_its_prompt() {
    let board = Fixture::new();
    let result = owner(
        &board,
        &["recipe", "__board-config", "new-board", "--create"],
        Some("incorrect"),
    )
    .output()
    .unwrap();
    let errors = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(
        errors.contains("Type new-board to create board new-board: "),
        "{errors}"
    );
    assert!(
        errors.contains("owner confirmation did not match"),
        "{errors}"
    );
    assert!(
        !board
            .socket
            .path()
            .join(".malak/new-board/board.toml")
            .exists()
    );
}

fn account(words: &[&str], operation: &str) {
    let board = Fixture::new();
    let result = owner(&board, words, Some("incorrect-confirmation"))
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(
        errors.contains(&format!("Type {operation} to {operation} this account: ")),
        "{errors}"
    );
    assert!(
        errors.contains("owner confirmation did not match"),
        "{errors}"
    );
    assert!(board.status()["run"].is_string());
}

#[test]
fn upgrade_with_a_running_board_keeps_its_prompt() {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    account(
        &[
            "upgrade",
            "--dry-run",
            "--yes",
            "--path",
            checkout.to_str().unwrap(),
        ],
        "upgrade",
    );
}

#[test]
fn uninstall_dry_run_keeps_its_prompt_despite_yes() {
    account(&["uninstall", "--dry-run", "--yes"], "uninstall");
}

#[test]
fn recipe_input_cannot_declare_a_read_only_effect_by_operation_name() {
    let board = Fixture::new();
    let request = serde_json::json!({
        "operation": "board status", "name": "board", "owner": true,
        "confirmation": "confirm-recipe", "prompt": null,
        "plan": [], "actions": []
    })
    .to_string();
    let result = owner(
        &board,
        &["recipe", "__caller-check", &request],
        Some("incorrect"),
    )
    .output()
    .unwrap();
    let errors = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(
        errors.contains("Type confirm-recipe to board status board: "),
        "{errors}"
    );
    assert!(
        errors.contains("owner confirmation did not match"),
        "{errors}"
    );
}

#[test]
fn read_only_status_still_refuses_a_sub_at_a_terminal() {
    let board = Fixture::new();
    let (_, seat) = board.enrol("alice");
    let result = owner(&board, &["board", "status", "--json"], Some("unused"))
        .env("MALAK_SEAT", seat)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(
        errors.contains("a sub Seat cannot perform owner operations"),
        "{errors}"
    );
    assert!(!errors.contains("Type "), "{errors}");
    assert!(result.stdout.is_empty());
}
