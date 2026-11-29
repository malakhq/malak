//! A separate native owner, with genuine PTY input.
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
};

fn helper() -> &'static PathBuf {
    static HELPER: OnceLock<PathBuf> = OnceLock::new();
    HELPER.get_or_init(|| {
        let test = std::env::current_exe().unwrap();
        let binary = test.parent().unwrap().join(format!(
            "malak-test-owner-{}-{}",
            test.file_name().unwrap().to_string_lossy(),
            std::process::id()
        ));
        let mut compile = Command::new("cc");
        compile
            .args(["-x", "c", "-"])
            .arg("-o")
            .arg(&binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "linux")]
        compile.arg("-lutil");
        let mut process = compile.spawn().unwrap();
        process
            .stdin
            .take()
            .unwrap()
            .write_all(include_bytes!("owner_actor.c"))
            .unwrap();
        let result = process.wait_with_output().unwrap();
        assert!(result.status.success(), "{result:?}");
        binary
    })
}

pub(super) fn command(original: Command, confirmation: Option<&str>) -> Command {
    let mut command = Command::new(helper());
    if let Some(text) = confirmation {
        command.args(["--confirm", text]);
    }
    command
        .arg(original.get_program())
        .args(original.get_args());
    if let Some(cwd) = original.get_current_dir() {
        command.current_dir(cwd);
    }
    for (key, value) in original.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
    command
        .env_remove("MALAK_HANDOVER")
        .env_remove("MALAK_CALLER_ACTION")
        .env_remove("MALAK_CALLER_PERMIT")
        .env_remove("MALAK_CALLER_PERMITS")
        .env_remove("MALAK_CALLER_RUN")
        .env_remove("MALAK_OWNER_LAUNCH_TOKEN")
        .env_remove("MALAK_RECIPE_CALLER");
    command
}

#[allow(dead_code)] // Only inventory fixtures need several board confirmations.
pub(super) fn board_plan(original: Command) -> Command {
    let command = command(original, None);
    let arguments = command
        .get_args()
        .map(|word| word.to_owned())
        .collect::<Vec<_>>();
    let program = command.get_program().to_owned();
    let mut planned = Command::new(program);
    planned.arg("--confirm-board-plan").args(arguments);
    if let Some(cwd) = command.get_current_dir() {
        planned.current_dir(cwd);
    }
    for (key, value) in command.get_envs() {
        if let Some(value) = value {
            planned.env(key, value);
        } else {
            planned.env_remove(key);
        }
    }
    planned
}

#[cfg(test)]
mod tests {
    use super::*;
    use nix::{
        sys::signal::{Signal, kill},
        unistd::Pid,
    };
    use std::io::{BufRead, BufReader};
    fn forwarded(signal: Signal, name: &str) {
        let mut script = Command::new("sh");
        script.args([
            "-c",
            &format!("trap 'exit 42' {name}; echo ready; while :; do sleep 1; done"),
        ]);
        let mut child = command(script, None)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready, "ready\n");
        kill(Pid::from_raw(child.id().try_into().unwrap()), signal).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(42));
    }
    #[test]
    fn owner_parent_forwards_sigint_and_returns_the_child_status() {
        forwarded(Signal::SIGINT, "INT");
    }
    #[test]
    fn owner_parent_forwards_sigterm_and_returns_the_child_status() {
        forwarded(Signal::SIGTERM, "TERM");
    }
}
