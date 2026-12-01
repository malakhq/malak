use malak_layers::{ClaimedSession, ProcessIdentity, SenderPeer, SessionProcess};

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;
#[cfg(target_os = "macos")]
use macos as os;

const MAX_ANCESTORS: usize = 64;

struct Process {
    identity: ProcessIdentity,
    parent: u32,
    program: Option<Box<str>>,
}

impl Process {
    fn is_wrapper(&self, runs_interpreter: impl FnOnce(u32) -> bool) -> bool {
        self.program.as_deref().is_some_and(|name| {
            // Homebrew coreutils installs these as g-prefixed files behind plain symlinks,
            // and the process is named for the file.
            matches!(
                name,
                "env" | "timeout" | "nohup" | "gtimeout" | "genv" | "gnohup" | "malak"
            ) || interpreter_name(name)
                || runs_interpreter(self.identity.pid)
        })
    }

    fn session(self) -> Option<SessionProcess> {
        Some(SessionProcess {
            identity: self.identity,
            program: self.program?,
        })
    }
}

pub(super) fn resolve(pid: Option<u32>) -> SenderPeer {
    let mut peer = SenderPeer::transport("unix");
    peer.trace.pid = pid.filter(|&pid| pid > 0);
    if let Some(pid) = peer.trace.pid {
        peer.trace.program = os::program(pid);
        peer.trace.cwd = os::cwd(pid).filter(|cwd| cwd.len() <= 4096);
        walk(&mut peer, pid, os::process, os::runs_interpreter);
    }
    peer
}

pub(super) fn local_session_process() -> Option<SessionProcess> {
    let mut peer = SenderPeer::transport("unix");
    walk(
        &mut peer,
        std::process::id(),
        os::process,
        os::runs_interpreter,
    );
    peer.trace.session
}

pub(super) fn process_identity(pid: u32) -> Option<ProcessIdentity> {
    os::process(pid).map(|process| process.identity)
}

pub(super) fn session_at(pid: u32, exact: bool) -> Option<ClaimedSession> {
    let process = os::process(pid)?;
    let identity = process.identity;
    let session = if !exact && process.parent != 1 && process.is_wrapper(os::runs_interpreter) {
        let mut peer = SenderPeer::transport("unix");
        walk(&mut peer, pid, os::process, os::runs_interpreter);
        peer.trace.session?
    } else {
        process.session()?
    };
    let folder = os::cwd(session.identity.pid).filter(|cwd| cwd.len() <= 4096);
    (os::process(pid)?.identity == identity
        && os::process(session.identity.pid)?.identity == session.identity)
        .then_some(ClaimedSession {
            process: session,
            folder,
        })
}

fn walk(
    peer: &mut SenderPeer,
    pid: u32,
    read: impl Fn(u32) -> Option<Process>,
    runs_interpreter: impl Fn(u32) -> bool,
) {
    let Some(mut process) = read(pid) else { return };
    for _ in 0..MAX_ANCESTORS {
        peer.ancestry.push(process.identity);
        if process.parent == 1 {
            if peer.trace.session.is_none() {
                peer.trace.session = process.session();
            }
            return;
        }
        let Some(parent) = read(process.parent) else {
            return;
        };
        if parent.identity.start_time > process.identity.start_time
            || peer.ancestry.contains(&parent.identity)
            || read(process.identity.pid).is_none_or(|current| {
                current.identity != process.identity || current.parent != process.parent
            })
        {
            return;
        }
        if peer.trace.session.is_none() {
            match parent.program.as_deref() {
                Some(_) if parent.is_wrapper(&runs_interpreter) => (),
                Some(program) => {
                    peer.trace.session = Some(SessionProcess {
                        identity: parent.identity,
                        program: program.into(),
                    });
                }
                None => return,
            }
        }
        // A native client may itself be a child of the process worker-start
        // bound before exec (for example npm's Node launcher). Keep that
        // launch ancestry without changing the displayed/caller session.
        process = parent;
    }
}

fn interpreter_name(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "fish")
        // The macOS framework build, which Homebrew and Xcode ship, is named "Python".
        || name
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("python"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_the_current_process() {
        let pid = std::process::id();
        let peer = resolve(Some(pid));

        assert_eq!(peer.trace.pid, Some(pid));
        assert!(peer.trace.program.is_some());
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(
            std::path::Path::new(peer.trace.cwd.as_deref().unwrap())
                .canonicalize()
                .unwrap(),
            cwd
        );
        assert_eq!(peer.ancestry[0].pid, pid);
        assert!(peer.ancestry[0].start_time > 0);
    }

    #[test]
    fn chooses_the_first_non_wrapper_ancestor() {
        let mut peer = SenderPeer::transport("unix");

        walk(
            &mut peer,
            4,
            |pid| match pid {
                4 => Some(process(pid, 3, "malak")),
                3 => Some(process(pid, 2, "zsh")),
                2 => Some(process(pid, 1, "claude")),
                _ => None,
            },
            |_| false,
        );

        assert_eq!(peer.trace.session.unwrap().identity.pid, 2);
    }

    #[test]
    fn collects_the_launch_ancestors_above_the_native_client() {
        let mut peer = SenderPeer::transport("unix");

        walk(
            &mut peer,
            5,
            |pid| match pid {
                5 => Some(process(pid, 4, "malak")),
                4 => Some(process(pid, 3, "sh")),
                3 => Some(process(pid, 2, "codex")),
                2 => Some(process(pid, 1, "node")),
                _ => None,
            },
            |_| false,
        );

        assert_eq!(peer.trace.session.unwrap().identity.pid, 3);
        assert_eq!(
            peer.ancestry.iter().map(|p| p.pid).collect::<Vec<_>>(),
            [5, 4, 3, 2]
        );
    }

    #[test]
    fn an_unavailable_launch_ancestor_keeps_the_native_trace_session() {
        let mut peer = SenderPeer::transport("unix");
        walk(
            &mut peer,
            5,
            |pid| match pid {
                5 => Some(process(pid, 4, "malak")),
                4 => Some(process(pid, 3, "codex")),
                _ => None,
            },
            |_| false,
        );

        assert_eq!(peer.trace.session.unwrap().identity.pid, 4);
        assert_eq!(
            peer.ancestry.iter().map(|p| p.pid).collect::<Vec<_>>(),
            [5, 4]
        );
    }

    #[test]
    fn a_parent_newer_than_its_child_is_excluded_from_the_chain() {
        let mut peer = SenderPeer::transport("unix");
        walk(
            &mut peer,
            4,
            |pid| match pid {
                4 => Some(process(pid, 3, "malak")),
                3 => Some(process(pid, 5, "codex")),
                5 => Some(process(pid, 1, "node")),
                _ => None,
            },
            |_| false,
        );

        assert_eq!(peer.trace.session.unwrap().identity.pid, 3);
        assert_eq!(
            peer.ancestry.iter().map(|p| p.pid).collect::<Vec<_>>(),
            [4, 3]
        );
    }

    #[test]
    fn passes_over_the_homebrew_named_timeout_wrapper() {
        let mut peer = SenderPeer::transport("unix");

        walk(
            &mut peer,
            4,
            |pid| match pid {
                4 => Some(process(pid, 3, "malak")),
                3 => Some(process(pid, 2, "gtimeout")),
                2 => Some(process(pid, 1, "claude")),
                _ => None,
            },
            |_| false,
        );

        assert_eq!(peer.trace.session.unwrap().identity.pid, 2);
    }

    #[test]
    fn passes_over_every_python_interpreter_name() {
        for name in ["Python", "python3", "python3.12", "Python3", "pythonw"] {
            let mut peer = SenderPeer::transport("unix");

            walk(
                &mut peer,
                4,
                |pid| match pid {
                    4 => Some(process(pid, 3, "malak")),
                    3 => Some(process(pid, 2, name)),
                    2 => Some(process(pid, 1, "claude")),
                    _ => None,
                },
                |_| false,
            );

            assert_eq!(peer.trace.session.unwrap().identity.pid, 2, "{name}");
        }
    }

    #[test]
    fn keeps_the_detached_worker_as_the_session() {
        let mut peer = SenderPeer::transport("unix");

        walk(
            &mut peer,
            4,
            |pid| match pid {
                4 => Some(process(pid, 3, "malak")),
                3 => Some(process(pid, 1, "python3")),
                _ => None,
            },
            |_| false,
        );

        assert_eq!(peer.trace.session.unwrap().identity.pid, 3);
    }

    fn process(pid: u32, parent: u32, name: &str) -> Process {
        Process {
            identity: ProcessIdentity {
                pid,
                start_time: u64::from(pid),
            },
            parent,
            program: Some(name.into()),
        }
    }
}
