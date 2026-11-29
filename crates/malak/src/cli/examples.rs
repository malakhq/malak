// Cargo packages examples.md as a regular file containing the linked guide.
const GUIDE: &str = include_str!("../../examples.md");

pub(crate) fn snippets() -> impl Iterator<Item = (&'static str, &'static str)> {
    GUIDE.split("\n## `malak ").skip(1).map(|section| {
        let (command, section) = section.split_once("`\n").expect("example command");
        let (_, code) = section.split_once("\n```sh\n").expect("example code block");
        let (snippet, _) = code.split_once("\n```").expect("end of example");
        (command, snippet)
    })
}

pub(crate) fn snippet(command: &str) -> &'static str {
    snippets()
        .find_map(|(name, code)| (name == command).then_some(code))
        .unwrap_or_else(|| panic!("missing example for malak {command}"))
}

pub(super) fn help(commands: &[&str]) -> String {
    let policy = if commands.iter().any(|command| {
        matches!(
            *command,
            "board list"
                | "board start"
                | "board status"
                | "board stop"
                | "board stop --all"
                | "enrol"
                | "grant"
                | "rekey"
                | "reissue"
                | "release"
                | "revoke"
                | "channel create"
                | "channel remove"
                | "trim"
                | "tail"
                | "recover"
                | "upgrade"
                | "uninstall"
        )
    }) {
        "A bound lead may act only on its own board and subs. A sub has no owner authority. Board start/stop, upgrade and uninstall require an unseated owner; --yes grants no authority. A new board with no state, or upgrade with no running boards, needs no prompt. Other owner actions require typed terminal confirmation. Attempts record their caller. This is CLI policy: isolating the owner door from agents requires separate users or sandboxes.\n\n"
    } else {
        ""
    };
    let snippets = commands
        .iter()
        .map(|command| snippet(command))
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("{policy}Example:\n{snippets}")
}
