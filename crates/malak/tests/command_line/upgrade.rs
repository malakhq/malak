use super::*;
use malak_core::{HandoverFile, LocalClient};
use malak_transport_unix::UnixTransport;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::Arc;

#[path = "../fixtures/codex_notice.rs"]
mod codex_notice;

#[path = "upgrade_guests.rs"]
mod guest_removal;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../../lead-changes.md");
const HOOK_REVIEW: &str = "For chats opened before this upgrade";
const INSTALL: &str = r#"
/bin/cp "$MALAK_TEST_REPLACEMENT" "$CARGO_INSTALL_ROOT/bin/malak.new"
/bin/mv "$CARGO_INSTALL_ROOT/bin/malak.new" "$CARGO_INSTALL_ROOT/bin/malak"
"#;

fn checkout(home: &Home, version: &str) -> PathBuf {
    let checkout = home.path().join("source");
    let package = checkout.join("crates/malak");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        checkout.join("Cargo.toml"),
        format!("[workspace.package]\nversion = {version:?}\n"),
    )
    .unwrap();
    fs::write(
        package.join("Cargo.toml"),
        "[package]\nname = \"malak\"\nversion.workspace = true\n",
    )
    .unwrap();
    checkout
}

fn executable(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}")).unwrap();
    fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
}

fn upgrade_fixture() -> CargoInstall {
    let fixture = CargoInstall::new();
    executable(&fixture.tools.join("codex"), "exit 1");
    fixture
}

fn cargo(fixture: &CargoInstall, body: &str) {
    executable(
        &fixture.tools.join("cargo"),
        &format!("printf '%s\\n' \"$@\" > \"$HOME/called\"\n{body}"),
    );
}

fn command(fixture: &CargoInstall, args: &[&str]) -> Command {
    installed_command(fixture, &fixture.exe, args)
}

fn installed_command(fixture: &CargoInstall, exe: &Path, args: &[&str]) -> Command {
    let command = installed_raw_command(fixture, exe, args);
    if matches!(args.first(), Some(&"upgrade" | &"__upgrade-finish")) {
        owner_actor::command(command, Some("upgrade"))
    } else {
        command
    }
}

fn installed_raw_command(fixture: &CargoInstall, exe: &Path, args: &[&str]) -> Command {
    let mut command = fixture.command(exe, args);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::iter::once(fixture.tools.clone()).chain(std::env::split_paths(&path));
    command
        .env("PATH", std::env::join_paths(folders).unwrap())
        .env("TMPDIR", fixture.home.path())
        .env("CODEX_HOME", fixture.home.path().join(".codex"))
        .env("CLAUDE_CONFIG_DIR", fixture.home.path().join(".claude"))
        .env("MALAK_TEST_REPLACEMENT", MALAK);
    command
}

fn change_build(fixture: &CargoInstall) {
    // Mach-O and ELF both permit bytes beyond the loadable executable.
    fs::OpenOptions::new()
        .append(true)
        .open(&fixture.exe)
        .unwrap()
        .write_all(b"old test build")
        .unwrap();
}

fn build(path: &Path) -> String {
    Sha256::digest(fs::read(path).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn old_board(fixture: &CargoInstall) -> Fixture {
    Fixture::start(|path| spawn_board(command(fixture, &[]), path))
}

struct ReleaseWorker(PathBuf);

impl Drop for ReleaseWorker {
    fn drop(&mut self) {
        let _ = fs::write(&self.0, "");
    }
}

#[test]
fn upgrade_stops_early_when_the_latest_release_is_installed() {
    let fixture = upgrade_fixture();
    executable(
        &fixture.tools.join("git"),
        &format!("printf 'ref\\trefs/tags/v{VERSION}\\nref\\trefs/tags/v99.0.0-rc.1\\n'\n"),
    );

    let output = run(&mut command(&fixture, &["upgrade"]));

    assert!(output.contains("already up to date"), "{output}");
    assert!(!fixture.called.exists());
}

#[test]
fn upgrade_selects_the_highest_numeric_release() {
    let fixture = upgrade_fixture();
    executable(
        &fixture.tools.join("git"),
        "printf 'ref\\trefs/tags/v1.9.0\\nref\\trefs/tags/v1.10.0\\n'",
    );

    let output = run(&mut command(&fixture, &["upgrade", "--dry-run"]));

    assert!(output.contains("tag v1.10.0"), "{output}");
    assert!(!fixture.called.exists());
}

#[test]
fn upgrade_preview_lists_connected_workers() {
    let fixture = upgrade_fixture();
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);
    let (_, seat) = board.enrol("connected-worker");
    let _connected = LocalClient::participant(
        Arc::new(UnixTransport::default()),
        HandoverFile::read(seat).unwrap(),
        Some(Arc::new(malak_mechanism_key::Key)),
    )
    .unwrap();
    let before = board.status()["run"].clone();
    let plan = run(command(&fixture, &["upgrade", "--dry-run", "--path"]).arg(source));

    assert!(
        plan.lines().any(|line| {
            line.split_whitespace()
                .eq(["Connected", "workers", "connected-worker"])
        }),
        "{plan}"
    );
    assert!(!fixture.called.exists());
    assert_eq!(board.status()["run"], before);
}

#[test]
fn upgrade_restarts_with_an_active_detached_worker_after_owner_confirmation() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let mut board = old_board(&fixture);
    super::super::session_binding::bind_lead_to(&board, std::process::id());
    let gate = ReleaseWorker(fixture.home.path().join("release-worker"));
    run(command(&fixture, &["--config"])
        .arg(&board.config)
        .args([
            "recipe",
            "worker-start",
            "detached-worker",
            "--no-watcher",
            "--detach",
            "--",
            "sh",
            "-ec",
            r#"while [ ! -f "$TEST_RELEASE" ]; do
                sleep 0.1
            done
            echo finished"#,
        ])
        .env("TEST_RELEASE", &gate.0));
    let before = board.status();
    let worker = before["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["name"] == "detached-worker")
        .unwrap();
    assert_eq!(worker["connections"], 0);

    let output = run(command(&fixture, &["upgrade", "--path"]).arg(source));

    assert!(
        output.lines().any(|line| {
            line.split_whitespace()
                .eq(["Active", "worker", "launchers", "detached-worker"])
        }),
        "{output}"
    );
    assert!(
        !output.contains("may cost active workers their final report"),
        "{output}"
    );
    assert!(board.board.wait().unwrap().success());
    assert_ne!(board.status()["run"], before["run"]);
    fs::write(&gate.0, "").unwrap();
    let result = command(&fixture, &["--config"])
        .arg(&board.config)
        .args(["recipe", "await", "detached-worker", "--timeout", "120s"])
        .output()
        .unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("finished"),
        "waiting for the detached worker's final report after upgrade: {result:?}"
    );
}

#[test]
fn unattended_upgrade_without_boards_runs_without_yes() {
    let fixture = upgrade_fixture();
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);

    let result = installed_raw_command(&fixture, &fixture.exe, &["upgrade", "--path"])
        .arg(source)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");

    assert!(fixture.called.exists());
}

#[test]
fn an_upgrade_dry_run_never_invokes_cargo() {
    let fixture = upgrade_fixture();
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);
    let before = board.status()["run"].clone();

    let output = run(command(&fixture, &["upgrade", "--dry-run", "--path"]).arg(source));

    assert!(output.contains("Malak upgrade plan"));
    assert!(output.contains("Will restart"));
    assert!(output.contains("before the local build IDs can be compared"));
    assert!(!fixture.called.exists());
    assert_eq!(board.status()["run"], before);
}

#[test]
fn a_dry_run_previews_new_changelog_lines_and_leaves_the_lead_inbox_empty() {
    let fixture = upgrade_fixture();
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);
    let docs = source.join("docs");
    fs::create_dir(&docs).unwrap();
    fs::write(
        docs.join("LEAD-CHANGES.md"),
        format!("- 2026-11-25 New lead change.\n{}", CHANGELOG,),
    )
    .unwrap();

    let output = run(command(&fixture, &["upgrade", "--dry-run", "--path"]).arg(source));

    assert!(output.contains("Re-read the malak skill."), "{output}");
    assert!(
        output.contains("\n  - 2026-11-25 New lead change."),
        "{output}"
    );
    assert!(!output.contains("Mailbox previews recover"), "{output}");
    assert!(messages(&call(&board.lead(), &["read", "lead", "--json"])).is_empty());
}

#[test]
fn local_upgrade_restarts_the_listed_running_board_once_on_the_installed_build() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let mut serving = old_board(&fixture);
    let mut stopped = old_board(&fixture);
    fixture.home.default_alias(&serving);
    let before = serving.status();
    call(&serving.lead(), &["send", "lead", "keep this message"]);
    run(&mut stopped.without_seat(&["board", "stop"]));
    assert!(stopped.board.wait().unwrap().success());
    let listed: Vec<Value> =
        serde_json::from_str(&run(&mut command(&fixture, &["board", "list", "--json"]))).unwrap();
    let statuses: std::collections::BTreeSet<_> = listed
        .iter()
        .map(|board| board["status"].as_str().unwrap())
        .collect();
    assert_eq!(listed.len(), 2);
    assert_eq!(statuses, ["running", "stopped"].into_iter().collect());

    let output = run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(&source));

    assert!(serving.board.wait().unwrap().success());
    let after = serving.status();
    assert_ne!(after["run"], before["run"]);
    assert_ne!(after["board_build"], before["board_build"]);
    assert_eq!(after["board_build"], build(&fixture.exe));
    assert_eq!(output.matches("Restarted ").count(), 1, "{output}");
    assert!(
        output.contains("Restart each lead chat's watcher"),
        "{output}"
    );
    let found = call(&serving.lead(), &["get", "lead", "1"]);
    assert!(found.contains("keep this message"), "{found}");
    let notice = call(&serving.lead(), &["get", "lead", "2"]);
    assert!(notice.contains("Note from owner in lead #2"), "{notice}");
    assert_eq!(
        stopped
            .without_seat(&["board", "status"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(3),
    );
    let cargo_args = fs::read_to_string(&fixture.called).unwrap();
    assert!(cargo_args.contains("install\n--locked\n--force\n--bin\nmalak\n--path\n"));
    assert!(cargo_args.ends_with(&format!("{}\n", source.join("crates/malak").display())));
}

#[test]
fn upgrade_posts_one_owner_note_with_new_changes_to_each_running_board() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    let previous = build(&fixture.exe);
    let mut first = old_board(&fixture);
    let mut second = old_board(&fixture);
    fixture.home.default_alias(&first);
    let mut stopped = old_board(&fixture);
    run(&mut stopped.without_seat(&["board", "stop"]));
    assert!(stopped.board.wait().unwrap().success());
    replace_with_current_build(&fixture);
    let installed = build(&fixture.exe);
    let lines: Vec<_> = CHANGELOG
        .lines()
        .filter(|line| line.starts_with("- "))
        .collect();
    let snapshot = serde_json::json!({"build": previous, "entry": lines[2]});
    let mut finish = command(
        &fixture,
        &["__upgrade-finish", "skip", &installed, "--previous"],
    );
    finish.arg(snapshot.to_string());
    for board in [&first, &second] {
        let plan = serde_json::json!({
            "config": board.config, "name": "board", "run": board.status()["run"], "workers": []
        });
        finish.arg(plan.to_string());
    }

    let result = finish.output().unwrap();
    assert!(result.status.success(), "{result:?}");

    let expected = format!(
        "Malak upgraded (build {previous} -> {installed}). Re-read the malak skill.\n{}\n{}",
        lines[0], lines[1],
    );
    for board in [&mut first, &mut second] {
        assert!(board.board.wait().unwrap().success());
        let notices = messages(&call(&board.lead(), &["read", "lead", "--json"]));
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0]["sender"], "malakowner");
        assert_eq!(notices[0]["sender_name"], "owner");
        assert_eq!(notices[0]["kind"], "note");
        assert!(notices[0]["sender_trace"].is_object(), "{notices:?}");
        assert_eq!(notices[0]["body"], serde_json::json!(expected.as_bytes()));
    }
    assert_eq!(
        stopped
            .without_seat(&["board", "status"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(3)
    );
}

#[test]
fn a_stored_upgrade_notice_survives_another_board_restart() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let mut board = old_board(&fixture);
    run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(source));
    assert!(board.board.wait().unwrap().success());
    run(&mut board.without_seat(&["board", "stop"]));

    board.board = spawn_board(command(&fixture, &[]), &board.config);
    board.wait_until_ready();

    assert!(call(&board.lead(), &["get", "lead", "1"]).contains("Note from owner in lead #1"));
}

#[test]
fn the_older_upgrade_handoff_uses_the_previous_served_build_for_the_notice() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    let before = build(&fixture.exe);
    let mut board = old_board(&fixture);
    replace_with_current_build(&fixture);
    let installed = build(&fixture.exe);
    let plan = serde_json::json!({
        "config": board.config, "name": "board", "run": board.status()["run"], "workers": []
    });

    run(command(&fixture, &["__upgrade-finish", "skip", &installed]).arg(plan.to_string()));

    assert!(board.board.wait().unwrap().success());
    let notices = messages(&call(&board.lead(), &["read", "lead", "--json"]));
    assert_eq!(notices.len(), 1, "{notices:?}");
    let expected =
        format!("Malak upgraded (build {before} -> {installed}). Re-read the malak skill.");
    let body = notices[0]["text"].as_str().unwrap();
    assert!(body.starts_with(&expected), "{body}");
    assert_eq!(body.lines().count(), 6, "{body}");
}

#[test]
fn an_identical_local_build_does_not_restart_the_board() {
    let fixture = upgrade_fixture();
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);
    let before = board.status();

    let output = run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(source));

    assert!(fixture.called.exists());
    assert!(output.contains("already up to date"));
    assert_eq!(board.status()["run"], before["run"]);
}

#[test]
fn an_identical_local_build_leaves_the_lead_inbox_empty() {
    let fixture = upgrade_fixture();
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);

    run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(source));

    assert!(messages(&call(&board.lead(), &["read", "lead", "--json"])).is_empty());
}

fn replace_with_current_build(fixture: &CargoInstall) {
    let next = fixture.exe.with_extension("next");
    fs::copy(MALAK, &next).unwrap();
    fs::rename(next, &fixture.exe).unwrap();
}

#[test]
fn an_installed_release_finishes_pending_restarts_without_cargo() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    let mut older = old_board(&fixture);
    let before = older.status();
    replace_with_current_build(&fixture);
    let current = old_board(&fixture);
    let already_current = current.status()["run"].clone();

    let output = run(&mut command(
        &fixture,
        &["upgrade", "--version", VERSION, "--yes"],
    ));

    assert!(!fixture.called.exists());
    assert!(output.contains("Finishing pending work"), "{output}");
    assert_eq!(output.matches("Restarted ").count(), 1, "{output}");
    assert!(older.board.wait().unwrap().success());
    let after = older.status();
    assert_ne!(after["run"], before["run"]);
    assert_eq!(after["board_build"], build(&fixture.exe));
    assert_eq!(current.status()["run"], already_current);
}

#[test]
fn an_identical_local_install_finishes_pending_restarts() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    let mut older = old_board(&fixture);
    replace_with_current_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);

    let output = run(command(&fixture, &["upgrade", "--path"])
        .arg(source)
        .arg("--yes"));

    assert!(fixture.called.exists());
    assert!(output.contains("Finishing pending work"), "{output}");
    assert!(older.board.wait().unwrap().success());
    assert_eq!(older.status()["board_build"], build(&fixture.exe));
}

fn install_that_replaces_the_board_run(fixture: &CargoInstall) {
    let owner = owner_actor::board_plan(Command::new(MALAK))
        .get_program()
        .to_string_lossy()
        .into_owned();
    let owner = format!("'{}'", owner.replace('\'', "'\\''"));
    cargo(
        fixture,
        &format!(
            r#"
old="$CARGO_INSTALL_ROOT/bin/malak"
{owner} --confirm-board-plan "$old" --config "$MALAK_TEST_BOARD" board stop
{owner} --confirm-board-plan "$old" --config "$MALAK_TEST_BOARD" board start --detach
{INSTALL}
"#,
        ),
    );
}

#[test]
fn upgrade_leaves_a_replacement_run_started_during_installation_alone() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);
    let before = board.status();
    install_that_replaces_the_board_run(&fixture);

    let result = command(&fixture, &["upgrade", "--yes", "--path"])
        .arg(source)
        .env("MALAK_TEST_BOARD", &board.config)
        .output()
        .unwrap();

    let output = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(3), "{result:?}");
    assert!(
        output.contains("the board run changed after the plan"),
        "{output}"
    );
    let replacement = board.status();
    assert_ne!(replacement["run"], before["run"]);
    assert_eq!(replacement["board_build"], before["board_build"]);
}

#[test]
fn a_forced_older_target_uses_the_fallback_and_checks_the_served_build() {
    let fixture = upgrade_fixture();
    cargo(&fixture, INSTALL);
    let older = fixture.tools.join("older");
    executable(
        &older,
        r#"
if [ "$1" = "__upgrade-finish" ]; then exit 2; fi
exec "$MALAK_TEST_BOARD_EXE" "$@"
"#,
    );
    let board = old_board(&fixture);
    let before = board.status();

    let result = command(
        &fixture,
        &["upgrade", "--version", "0.0.0", "--force", "--yes"],
    )
    .env("MALAK_TEST_REPLACEMENT", older)
    .env("MALAK_TEST_BOARD_EXE", MALAK)
    .output()
    .unwrap();

    let output = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(3), "{result:?}");
    assert!(output.contains("previous process to finish"), "{output}");
    assert!(
        output.contains("the board did not report a new run on the installed build"),
        "{output}"
    );
    assert_ne!(board.status()["run"], before["run"]);
    let cargo_args = fs::read_to_string(&fixture.called).unwrap();
    assert!(
        cargo_args.ends_with("--tag\nv0.0.0\nmalak\n"),
        "{cargo_args}"
    );
}

#[test]
fn cargo_failure_leaves_the_integration_and_board_run_untouched() {
    let fixture = upgrade_fixture();
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);
    fs::create_dir(fixture.home.path().join(".codex")).unwrap();
    run(&mut command(&fixture, &["recipe", "agents", "--yes"]));
    let manifest = fixture.home.path().join(".malak/agents.json");
    let before = fs::read(&manifest).unwrap();
    let previous_run = board.status()["run"].clone();
    let previous_build = build(&fixture.exe);
    cargo(&fixture, "echo 'stub cargo build error' >&2\nexit 17");

    let result = command(&fixture, &["upgrade", "--yes", "--path"])
        .arg(source)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(3));
    assert!(stderr.contains("stub cargo build error"), "{stderr}");
    assert!(
        stderr.contains("cargo install failed (exit status: 17)"),
        "{stderr}"
    );
    assert_eq!(build(&fixture.exe), previous_build);
    assert_eq!(fs::read(manifest).unwrap(), before);
    assert_eq!(board.status()["run"], previous_run);
}

#[test]
fn upgrade_refuses_a_downgrade_before_cargo_runs() {
    let fixture = upgrade_fixture();
    let result = command(&fixture, &["upgrade", "--version", "0.0.0", "--yes"])
        .output()
        .unwrap();

    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("refusing to downgrade"));
    assert!(!fixture.called.exists());
}

#[test]
fn an_upgrade_does_not_create_an_agents_manifest() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    fs::create_dir(fixture.home.path().join(".codex")).unwrap();

    let output = run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(source));

    assert!(output.contains("No installed skill and reminders to refresh."));
    assert!(!fixture.home.path().join(".malak/agents.json").exists());
    assert!(!fixture.home.path().join(".codex/hooks.json").exists());
    assert!(!output.contains("Codex /hooks"));
}

#[test]
fn an_upgrade_keeps_matching_hooks_and_skips_the_codex_trust_prompt() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let root = fixture.home.path();
    fs::create_dir(root.join(".codex")).unwrap();
    run(&mut command(&fixture, &["recipe", "agents", "--yes"]));
    let manifest = root.join(".malak/agents.json");
    let before = fs::read(&manifest).unwrap();

    let output = run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(source));

    assert!(output.contains("No installed skill or reminders changed."));
    assert!(!output.contains(HOOK_REVIEW), "{output}");
    assert_eq!(fs::read(manifest).unwrap(), before);
}

#[test]
fn an_identical_local_install_keeps_matching_agent_integration() {
    let fixture = upgrade_fixture();
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let home = fixture.home.path();
    fs::create_dir(home.join(".codex")).unwrap();
    run(&mut command(&fixture, &["recipe", "agents", "--yes"]));
    let paths = [
        home.join(".malak/agents.json"),
        home.join(".codex/hooks.json"),
        home.join(".codex/skills/malak/SKILL.md"),
    ];
    let snapshot = || {
        paths
            .iter()
            .map(|path| {
                (
                    fs::read(path).unwrap(),
                    fs::metadata(path).unwrap().modified().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = snapshot();

    let output = run(command(&fixture, &["upgrade", "--path"]).arg(source));

    assert!(output.contains("already up to date"), "{output}");
    assert_eq!(snapshot(), before);
}

#[test]
fn an_identical_local_install_finishes_pending_agent_setup() {
    let fixture = upgrade_fixture();
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let home = fixture.home.path();
    fs::create_dir(home.join(".codex")).unwrap();
    run(&mut command(&fixture, &["recipe", "agents", "--yes"]));
    let manifest = home.join(".malak/agents.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    state["complete"] = Value::from(false);
    fs::write(&manifest, state.to_string()).unwrap();
    let hooks = home.join(".codex/hooks.json");
    fs::remove_file(&hooks).unwrap();

    let output = run(command(&fixture, &["upgrade", "--path"]).arg(source));

    assert!(output.contains("Finishing pending work"), "{output}");
    assert!(output.contains(HOOK_REVIEW), "{output}");
    assert!(
        !output.contains("Could not ask open Codex threads to reload their hooks.\n"),
        "{output}"
    );
    assert!(hooks.is_file());
    let state: Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
    assert_eq!(state["complete"], true);
}

#[test]
fn an_installed_release_finishes_pending_agent_setup_without_cargo() {
    let fixture = upgrade_fixture();
    let home = fixture.home.path();
    fs::create_dir(home.join(".codex")).unwrap();
    run(&mut command(&fixture, &["recipe", "agents", "--yes"]));
    let manifest = home.join(".malak/agents.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    state["complete"] = Value::from(false);
    let before = serde_json::to_vec(&state).unwrap();
    fs::write(&manifest, &before).unwrap();
    let hooks = home.join(".codex/hooks.json");
    fs::remove_file(&hooks).unwrap();

    let preview = run(&mut command(
        &fixture,
        &["upgrade", "--version", VERSION, "--dry-run"],
    ));
    assert!(
        preview.contains("Refresh the installed skill and reminders"),
        "{preview}"
    );
    assert_eq!(fs::read(&manifest).unwrap(), before);
    assert!(!hooks.exists());

    let output = run(&mut command(
        &fixture,
        &["upgrade", "--version", VERSION, "--yes"],
    ));

    assert!(!fixture.called.exists());
    assert!(output.contains("Finishing pending work"), "{output}");
    assert!(output.contains("Codex /hooks"), "{output}");
    assert!(hooks.is_file());
    let state: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(state["complete"], true);
}

#[test]
fn an_installed_release_finishes_a_pending_managed_skill_refresh() {
    let fixture = upgrade_fixture();
    let home = fixture.home.path();
    fs::create_dir(home.join(".codex")).unwrap();
    run(&mut command(&fixture, &["recipe", "agents", "--yes"]));
    let manifest = home.join(".malak/agents.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    state["skills"][0]["data"] = Value::from("b2xk");
    fs::write(&manifest, serde_json::to_vec(&state).unwrap()).unwrap();
    let skill = home.join(".codex/skills/malak/SKILL.md");
    let expected = fs::read(&skill).unwrap();
    fs::write(&skill, b"old").unwrap();

    let output = run(&mut command(
        &fixture,
        &["upgrade", "--version", VERSION, "--yes"],
    ));

    assert!(!fixture.called.exists());
    assert!(output.contains("Refreshed skill"), "{output}");
    assert!(!output.contains(HOOK_REVIEW), "{output}");
    assert!(!output.contains("reload their hooks"), "{output}");
    assert_eq!(fs::read(skill).unwrap(), expected);
}

#[test]
fn upgrade_refreshes_tracked_skills_and_hooks_and_preserves_notification_history() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let root = fixture.home.path();
    let previous = fixture.tools.join("malak-before-upgrade");
    fs::copy(&fixture.exe, &previous).unwrap();
    fs::create_dir(root.join(".codex")).unwrap();
    fs::create_dir(root.join(".claude")).unwrap();
    run(&mut installed_command(
        &fixture,
        &previous,
        &["recipe", "agents", "--yes"],
    ));
    let skill = root.join(".codex/skills/malak/SKILL.md");
    let claude_skill = root.join(".claude/skills/malak/SKILL.md");
    let fresh_skill = fs::read(&skill).unwrap();
    let manifest = root.join(".malak/agents.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    fs::write(&skill, b"old").unwrap();
    fs::write(&claude_skill, b"edited").unwrap();
    for tracked in state["skills"].as_array_mut().unwrap() {
        tracked["data"] = Value::from("b2xk"); // base64 for the previous skill.
    }
    state["notified"] = serde_json::json!(["thread-kept"]);
    fs::write(&manifest, state.to_string()).unwrap();
    let hooks = root.join(".codex/hooks.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&hooks).unwrap()).unwrap();
    settings["user_setting"] = Value::from(true);
    fs::write(&hooks, settings.to_string()).unwrap();

    let output = run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(source));

    assert!(output.contains("Refreshed skill"), "{output}");
    assert!(output.contains("Keeping edited skill"), "{output}");
    assert_eq!(output.matches(HOOK_REVIEW).count(), 1, "{output}");
    assert_eq!(fs::read(&skill).unwrap(), fresh_skill);
    assert_eq!(fs::read(&claude_skill).unwrap(), b"edited");
    let settings: Value = serde_json::from_slice(&fs::read(&hooks).unwrap()).unwrap();
    assert_eq!(settings["user_setting"], true);
    let groups = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    let updated = groups[0]["hooks"][0]["command"].as_str().unwrap();
    assert!(updated.contains(fixture.exe.to_str().unwrap()), "{updated}");
    let state: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(state["notified"], serde_json::json!(["thread-kept"]));
    run(&mut command(
        &fixture,
        &["recipe", "agents", "--remove", "--yes"],
    ));
    let remaining: Value = serde_json::from_slice(&fs::read(hooks).unwrap()).unwrap();
    assert_eq!(remaining, serde_json::json!({"user_setting": true}));
}

#[test]
fn upgrade_asks_open_codex_threads_to_reload_changed_hooks() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let root = fixture.home.path();
    let previous = fixture.tools.join("malak-before-upgrade");
    fs::copy(&fixture.exe, &previous).unwrap();
    fs::create_dir(root.join(".codex")).unwrap();
    run(&mut installed_command(
        &fixture,
        &previous,
        &["recipe", "agents", "--yes"],
    ));
    codex_notice::install(root, &fixture.tools);
    let mut upgrade = command(&fixture, &["upgrade", "--yes", "--path"]);
    upgrade.arg(source);

    let output = run(codex_notice::wait_for_proxy(&mut upgrade, root));

    assert!(
        output.contains("Asked open Codex threads to reload their hooks."),
        "{output}"
    );
    assert_eq!(output.matches(HOOK_REVIEW).count(), 1, "{output}");
    let log = fs::read_to_string(root.join("reloaded.jsonl")).unwrap();
    assert_eq!(
        log.lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>(),
        [serde_json::json!({"edits": [], "reloadUserConfig": true})]
    );
}

#[test]
fn upgrade_reports_changed_hooks_in_a_claude_only_installation() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let previous = fixture.tools.join("malak-before-upgrade");
    fs::copy(&fixture.exe, &previous).unwrap();
    fs::create_dir(fixture.home.path().join(".claude")).unwrap();
    run(&mut installed_command(
        &fixture,
        &previous,
        &["recipe", "agents", "--yes"],
    ));

    let output = run(command(&fixture, &["upgrade", "--yes", "--path"]).arg(source));

    assert_eq!(output.matches(HOOK_REVIEW).count(), 1, "{output}");
    assert!(output.contains("restart Claude Code"), "{output}");
    assert!(output.contains("Codex /hooks"), "{output}");
}

#[test]
fn upgrade_notifies_a_codex_thread_that_already_received_the_installation_notice() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let home = fixture.home.path();
    fs::create_dir(home.join(".codex")).unwrap();
    codex_notice::install(home, &fixture.tools);
    let mut install_notice = command(&fixture, &["recipe", "agents", "--yes", "--notify-open"]);
    let installation = run(codex_notice::wait_for_proxy(&mut install_notice, home));
    assert!(
        installation.contains("Notified 1 open Codex thread(s)."),
        "{installation}"
    );
    let previous = build(&fixture.exe);

    let mut upgrade = command(&fixture, &["upgrade", "--yes", "--path"]);
    let output = run(codex_notice::wait_for_proxy(&mut upgrade, home).arg(source));

    assert!(
        output.contains("Notified 1 open Codex thread(s)."),
        "{output}"
    );
    let notices: Vec<_> = fs::read_to_string(home.join("injected.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect();
    assert_eq!(notices.len(), 2);
    assert_eq!(notices[1]["threadId"], "opened-thread");
    let installed = build(&fixture.exe);
    assert_eq!(
        notices[1]["items"][0]["content"][0]["text"],
        format!("Malak upgraded (build {previous} -> {installed}). Re-read the malak skill.")
    );
}

#[test]
fn upgrade_renames_old_seat_files_and_managed_agent_config_once() {
    use std::os::unix::fs::MetadataExt;
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let mut board = old_board(&fixture);
    let old = board.lead().with_extension("handover");
    fs::rename(board.lead(), &old).unwrap();
    let inode = old.metadata().unwrap().ino();
    let home = fixture.home.path();
    let external = home.join("custom.handover");
    run(board
        .owner_command(&["enrol", "config-reader", "--grant", "lead:send", "--out"])
        .arg(&external));
    let external_inode = external.metadata().unwrap().ino();
    fs::create_dir(home.join(".claude")).unwrap();
    fs::create_dir(home.join(".codex")).unwrap();
    fs::write(home.join(".claude/.claude.json"), "{}").unwrap();
    fs::write(home.join(".codex/config.toml"), "model = 'kept'\n").unwrap();
    run(&mut command(&fixture, &["recipe", "agents", "--yes"]));
    let manifest = home.join(".malak/agents.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    for item in state["mcp"].as_array_mut().unwrap() {
        let path = PathBuf::from(item["path"].as_str().unwrap());
        if let Some(entry) = item.get_mut("entry") {
            entry["env"] = serde_json::json!({"MALAK_HANDOVER":external});
            let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            doc["mcpServers"]["malak"] = entry.clone();
            fs::write(path, doc.to_string()).unwrap();
        } else {
            let original = item["added"].as_str().unwrap();
            let added = original.replace(
                "args = [\"mcp\"]",
                &format!("args = [\"mcp\", \"--handover\", {:?}]", old),
            );
            let text = fs::read_to_string(&path).unwrap().replace(original, &added);
            fs::write(path, text).unwrap();
            item["added"] = Value::String(added);
        }
    }
    fs::write(&manifest, state.to_string()).unwrap();

    let output = run(command(&fixture, &["upgrade", "--path"]).arg(source));

    assert!(board.board.wait().unwrap().success());
    assert!(
        output.contains("Renamed participant handover files"),
        "{output}"
    );
    assert!(!old.exists());
    assert_eq!(board.lead().metadata().unwrap().ino(), inode);
    let claude = home.join(".claude/.claude.json");
    let codex = home.join(".codex/config.toml");
    let doc: Value = serde_json::from_slice(&fs::read(&claude).unwrap()).unwrap();
    assert_eq!(
        doc["mcpServers"]["malak"]["env"]["MALAK_SEAT"],
        external.with_extension("seat").to_str().unwrap()
    );
    assert!(!external.exists());
    assert_eq!(
        external.with_extension("seat").metadata().unwrap().ino(),
        external_inode
    );
    assert!(!fs::read_to_string(&codex).unwrap().contains("--handover"));
    let before = [
        fs::read(&claude).unwrap(),
        fs::read(&codex).unwrap(),
        fs::read(&manifest).unwrap(),
    ];
    let notices = messages(&call(&board.lead(), &["read", "lead", "--json"]));
    run(&mut command(&fixture, &["upgrade", "--version", VERSION]));
    assert_eq!(
        before,
        [
            fs::read(claude).unwrap(),
            fs::read(codex).unwrap(),
            fs::read(manifest).unwrap()
        ]
    );
    assert_eq!(
        messages(&call(&board.lead(), &["read", "lead", "--json"])),
        notices
    );
}

#[test]
fn upgrade_with_rekey_rotates_while_stopped_and_restarts_only_running_boards() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let mut board = old_board(&fixture);
    let mut stopped = old_board(&fixture);
    run(&mut stopped.without_seat(&["board", "stop"]));
    stopped.board.wait().unwrap();
    let stopped_before = malak_core::inspect_participants(stopped.socket.path().join("st"))
        .unwrap()
        .into_iter()
        .find(|person| person.id.is_lead())
        .unwrap()
        .fingerprint;
    let old_seat = board.lead();
    let copy = board.socket.path().join("copy.seat");
    fs::copy(&old_seat, &copy).unwrap();
    let before = board.status();
    let output = run(command(&fixture, &["upgrade", "--rekey", "--path"])
        .arg(source)
        .arg("--config")
        .arg(&board.config));
    assert!(output.contains("credential steps completed"), "{output}");
    let after = board.status();
    assert_ne!(before["run"], after["run"]);
    assert_ne!(
        before["participants"][0]["fingerprint"],
        after["participants"][0]["fingerprint"]
    );
    assert!(
        LocalClient::participant_with_wait(
            Arc::new(UnixTransport::default()),
            HandoverFile::read(copy).unwrap(),
            None,
            Duration::from_secs(1)
        )
        .is_err()
    );
    let stopped_after = malak_core::inspect_participants(stopped.socket.path().join("st"))
        .unwrap()
        .into_iter()
        .find(|person| person.id.is_lead())
        .unwrap()
        .fingerprint;
    assert_ne!(stopped_before, stopped_after);
    assert_eq!(
        stopped
            .without_seat(&["board", "status"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(3)
    );
    board.board.wait().unwrap();
    run(&mut board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_without_rekey_preserves_credentials() {
    let fixture = upgrade_fixture();
    change_build(&fixture);
    cargo(&fixture, INSTALL);
    let source = checkout(&fixture.home, VERSION);
    let mut board = old_board(&fixture);
    let before = fs::read(board.lead()).unwrap();
    run(command(&fixture, &["upgrade", "--path"])
        .arg(source)
        .arg("--config")
        .arg(&board.config));
    assert_eq!(fs::read(board.lead()).unwrap(), before);
    board.board.wait().unwrap();
    run(&mut board.owner_command(&["board", "stop"]));
}

#[test]
fn upgrade_rekey_json_preview_is_a_standalone_credential_plan_without_confirmation() {
    let fixture = upgrade_fixture();
    let source = checkout(&fixture.home, VERSION);
    let board = old_board(&fixture);
    let before = board.status()["run"].clone();
    let output = run(installed_raw_command(
        &fixture,
        &fixture.exe,
        &["upgrade", "--rekey", "--dry-run", "--json", "--path"],
    )
    .arg(source)
    .arg("--config")
    .arg(&board.config));
    let plan: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(plan["operation"], "rekey");
    assert_eq!(plan["boards"][0]["unknown"], Value::Null);
    assert_eq!(board.status()["run"], before);
    assert!(!fixture.called.exists());
}

#[test]
fn a_failed_rekey_upgrade_lists_stopped_boards_and_raises_a_call_until_success() {
    let fixture = upgrade_fixture();
    let source = checkout(&fixture.home, VERSION);
    let mut serving = old_board(&fixture);
    serving.bind_own_lead();
    let mut stopped = old_board(&fixture);
    run(&mut stopped.without_seat(&["board", "stop"]));
    stopped.board.wait().unwrap();
    cargo(&fixture, "exit 7");
    let result = command(&fixture, &["upgrade", "--rekey", "--path"])
        .arg(&source)
        .arg("--config")
        .arg(&serving.config)
        .output()
        .unwrap();
    assert!(!result.status.success());
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(text.contains("left stopped"), "{text}");
    assert!(
        text.contains("malak --config '") && text.contains(" board start"),
        "{text}"
    );
    let calls: Value = serde_json::from_str(&run(installed_raw_command(
        &fixture,
        &fixture.exe,
        &["--config"],
    )
    .arg(&serving.config)
    .args(["calls", "--json"])
    .env("MALAK_SEAT", serving.lead())))
    .unwrap();
    assert!(
        calls["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|call| call["level"] == "red"),
        "{calls}"
    );
    cargo(&fixture, INSTALL);
    run(command(&fixture, &["upgrade", "--rekey", "--path"])
        .arg(source)
        .arg("--config")
        .arg(&serving.config));
    let calls: Value = serde_json::from_str(&run(installed_raw_command(
        &fixture,
        &fixture.exe,
        &["--config"],
    )
    .arg(&serving.config)
    .args(["calls", "--json"])
    .env("MALAK_SEAT", serving.lead())))
    .unwrap();
    assert!(calls["items"].as_array().unwrap().is_empty(), "{calls}");
    assert_eq!(
        stopped
            .without_seat(&["board", "status"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(3)
    );
    serving.board.wait().unwrap();
    run(&mut serving.owner_command(&["board", "stop"]));
}
