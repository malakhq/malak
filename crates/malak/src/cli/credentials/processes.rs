//! Plan and signal only the exact local process identities shown to the owner.

use super::sources::Evidence;
use malak::{Error, ProcessIdentity};
use nix::{
    sys::signal::{Signal, kill},
    unistd::{Pid, geteuid},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
    time::{Duration, Instant},
};

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Process {
    pub pid: u32,
    pub start_time: Option<u64>,
    pub program: String,
    pub managed: bool,
    pub action: String,
    pub reason: Option<String>,
}

struct Observation {
    identity: ProcessIdentity,
    uid: u32,
    parent: u32,
    program: String,
}

fn observe(pid: u32) -> Option<Observation> {
    let identity = malak_transport_unix::process_identity(pid)?;
    let output = Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "uid=,ppid=,stat=,comm="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    let mut fields = text.split_whitespace();
    let uid = fields.next()?.parse().ok()?;
    let parent = fields.next()?.parse().ok()?;
    if fields.next()?.starts_with('Z') {
        return None;
    }
    let program = fields.collect::<Vec<_>>().join(" ");
    (malak_transport_unix::process_identity(pid) == Some(identity)).then_some(Observation {
        identity,
        uid,
        parent,
        program,
    })
}

pub(super) fn restoration(pid: u32) -> Result<Process, Error> {
    let actual = observe(pid)
        .filter(|actual| actual.uid == geteuid().as_raw())
        .ok_or_else(|| {
            Error::refused("restoration session must be a live process owned by this user")
        })?;
    let native = malak_transport_unix::starting_session_at(pid)
        .filter(|session| session.process.identity == actual.identity)
        .ok_or_else(|| Error::refused("restoration session identity is unavailable"))?;
    Ok(Process {
        pid,
        start_time: Some(actual.identity.start_time),
        program: native.process.program.into(),
        managed: false,
        action: "restore lead claim".into(),
        reason: None,
    })
}

fn ancestors(mut pid: u32) -> Option<BTreeSet<u32>> {
    let mut result = BTreeSet::new();
    while result.insert(pid) {
        if pid <= 1 {
            return Some(result);
        }
        pid = observe(pid)?.parent;
    }
    None
}

fn launch_descendants(root: ProcessIdentity) -> Vec<Observation> {
    let Ok(output) = Command::new("/bin/ps")
        .args(["-ax", "-o", "pid=,ppid="])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let mut children = BTreeMap::<u32, Vec<u32>>::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_whitespace();
        if let (Some(pid), Some(parent)) = (
            fields.next().and_then(|word| word.parse().ok()),
            fields.next().and_then(|word| word.parse().ok()),
        ) {
            children.entry(parent).or_default().push(pid);
        }
    }
    let mut pending = vec![root];
    let mut seen = BTreeSet::from([root.pid]);
    let mut result = Vec::new();
    while let Some(parent) = pending.pop() {
        if observe(parent.pid)
            .is_none_or(|actual| actual.identity != parent || actual.uid != geteuid().as_raw())
        {
            continue;
        }
        for pid in children.get(&parent.pid).into_iter().flatten() {
            if !seen.insert(*pid) {
                continue;
            }
            if let Some(child) = observe(*pid)
                && child.parent == parent.pid
                && child.uid == geteuid().as_raw()
                && child.identity.start_time >= parent.start_time
                && malak_transport_unix::process_identity(parent.pid) == Some(parent)
            {
                pending.push(child.identity);
                result.push(child);
            }
        }
    }
    result
}

pub(super) fn plan(
    claim: &Value,
    evidence: Option<&Evidence>,
    revoke: bool,
    stop_sessions: bool,
) -> Vec<Process> {
    let mut hints = BTreeMap::<u32, (Option<u64>, String, bool)>::new();
    let session = &claim["session"];
    let bound = claim["state"] == "bound";
    let claim_pid = session["pid"].as_u64().and_then(|pid| pid.try_into().ok());
    if let Some(pid) = claim_pid {
        hints.insert(
            pid,
            (
                session["start_time"].as_u64(),
                session["program"].as_str().unwrap_or("unknown").into(),
                evidence.is_some_and(|evidence| {
                    evidence.demo_started
                        || evidence
                            .launch
                            .as_ref()
                            .is_some_and(|record| record["phase"] != "adopted")
                }),
            ),
        );
    }
    if let Some(record) = evidence.and_then(|evidence| evidence.owner_reader.as_ref())
        && let Some(pid) = record["pid"].as_u64().and_then(|pid| pid.try_into().ok())
    {
        hints.insert(
            pid,
            (record["start_time"].as_u64(), "malak mailbox".into(), true),
        );
    }
    if let Some(record) = evidence.and_then(|evidence| evidence.launch.as_ref())
        && record["phase"] != "adopted"
    {
        let child = record["agent_pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok());
        let anchor = child
            .filter(|pid| bound && Some(*pid) == claim_pid)
            .filter(|pid| {
                malak_transport_unix::process_identity(*pid).is_some_and(|identity| {
                    Some(identity.start_time) == session["start_time"].as_u64()
                })
            });
        for (field, start_field) in [
            ("agent_pid", "agent_start_time"),
            ("launcher_pid", "launcher_start_time"),
        ] {
            let Some(pid) = record[field]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
            else {
                continue;
            };
            let recorded = record[start_field].as_u64().or_else(|| {
                anchor
                    .filter(|child| {
                        *child == pid
                            || ancestors(*child).is_some_and(|parents| parents.contains(&pid))
                    })
                    .and_then(|_| {
                        malak_transport_unix::process_identity(pid)
                            .map(|identity| identity.start_time)
                    })
            });
            let program = observe(pid).map_or_else(|| field.into(), |process| process.program);
            hints.insert(pid, (recorded, program, true));
        }
        if let Some((pid, start_time)) = anchor.zip(session["start_time"].as_u64()) {
            let root = ProcessIdentity { pid, start_time };
            for process in launch_descendants(root) {
                hints.insert(
                    process.identity.pid,
                    (Some(process.identity.start_time), process.program, true),
                );
            }
        }
    }
    if hints.is_empty() {
        return Vec::new();
    }
    let protected = if revoke {
        ancestors(std::process::id())
    } else {
        None
    };
    hints
        .into_iter()
        .map(|(pid, (start_time, program, managed))| {
            let mut item = Process {
                pid,
                start_time,
                program,
                managed,
                action: "loses access, not stopped".into(),
                reason: None,
            };
            if observe(pid).is_none()
                || start_time.is_some_and(|expected| {
                    malak_transport_unix::process_identity(pid)
                        .is_none_or(|actual| actual.start_time != expected)
                })
            {
                item.action = "already exited or replaced".into();
            } else if !revoke {
                item.action = "keeps running".into();
            } else if !managed && !stop_sessions {
                item.reason = Some("no verified Malak launch record".into());
            } else if protected
                .as_ref()
                .is_none_or(|parents| parents.contains(&pid))
            {
                item.reason = Some("calling process or ancestor is protected".into());
            } else if start_time.is_none() {
                item.reason = Some("legacy process has no verifiable recorded start time".into());
            } else if let Some(actual) = observe(pid) {
                if actual.uid != geteuid().as_raw() {
                    item.reason = Some("process belongs to another user".into());
                } else if Some(actual.identity.start_time) != start_time {
                    item.reason = Some("PID no longer names the recorded process".into());
                } else {
                    item.action = "will be stopped".into();
                }
            } else {
                item.action = "already exited".into();
            }
            item
        })
        .collect()
}

pub(super) fn terminate(processes: &[Process], grace: Duration) -> Result<Vec<String>, Error> {
    let protected = ancestors(std::process::id())
        .ok_or_else(|| Error::refused("cannot establish the caller's protected ancestors"))?;
    let mut outcomes = Vec::new();
    let mut waiting = Vec::new();
    for process in processes
        .iter()
        .filter(|process| process.action == "will be stopped")
    {
        let expected = process.start_time.map(|start_time| ProcessIdentity {
            pid: process.pid,
            start_time,
        });
        let actual = observe(process.pid);
        if protected.contains(&process.pid)
            || actual
                .as_ref()
                .is_some_and(|actual| actual.uid != geteuid().as_raw())
        {
            outcomes.push(format!("PID {} protected; not signalled", process.pid));
            continue;
        }
        if actual.as_ref().map(|actual| actual.identity) != expected {
            outcomes.push(format!(
                "PID {} exited or changed identity; not signalled",
                process.pid
            ));
            continue;
        }
        // Recheck the exact recorded lifetime immediately before signalling.
        if malak_transport_unix::process_identity(process.pid) != expected {
            continue;
        }
        match kill(
            Pid::from_raw(
                process
                    .pid
                    .try_into()
                    .map_err(|_| Error::refused("invalid process PID"))?,
            ),
            Signal::SIGTERM,
        ) {
            Ok(()) => {
                outcomes.push(format!(
                    "PID {} ({}) received SIGTERM",
                    process.pid, process.program
                ));
                waiting.push(process);
            }
            Err(nix::errno::Errno::ESRCH) => (),
            Err(error) => outcomes.push(format!(
                "PID {} could not receive SIGTERM: {error}",
                process.pid
            )),
        }
    }
    let deadline = Instant::now() + grace;
    loop {
        waiting.retain(|process| {
            let alive = observe(process.pid)
                .is_some_and(|actual| Some(actual.identity.start_time) == process.start_time);
            if !alive {
                outcomes.push(format!("PID {} ({}) exited", process.pid, process.program));
            }
            alive
        });
        if waiting.is_empty() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(
            Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    outcomes.extend(waiting.into_iter().map(|process| {
        format!(
            "PID {} ({}) still running after grace period; no further signal sent",
            process.pid, process.program
        )
    }));
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Stdio};
    struct Owned(Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn sleeper(ignore: bool) -> Owned {
        let body = if ignore {
            "trap '' TERM; echo ready; exec sleep 30"
        } else {
            "echo ready; exec sleep 30"
        };
        let mut child = Command::new("/bin/sh")
            .args(["-c", body])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::{BufRead, BufReader};
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        Owned(child)
    }
    fn stop(pid: u32) -> Process {
        let mut item = restoration(pid).unwrap();
        item.action = "will be stopped".into();
        item
    }
    #[test]
    fn a_workers_bound_native_session_is_managed_even_when_its_wrapper_has_exited() {
        let child = sleeper(false);
        let identity = malak_transport_unix::process_identity(child.0.id()).unwrap();
        let evidence = Evidence {
            launch: Some(serde_json::json!({"phase":"launched"})),
            ..Evidence::default()
        };
        let claim = serde_json::json!({"state":"bound","session":{"pid":identity.pid,"start_time":identity.start_time,"program":"sleep"}});
        let processes = plan(&claim, Some(&evidence), true, false);
        assert_eq!(processes.len(), 1);
        assert!(processes[0].managed);
        assert_eq!(processes[0].action, "will be stopped");
    }
    #[test]
    fn signalling_rechecks_pid_lifetime_and_protects_the_caller() {
        let child = sleeper(false);
        let mut stale = stop(child.0.id());
        stale.start_time = stale.start_time.map(|time| time + 1);
        let outcomes =
            terminate(&[stale, stop(std::process::id())], Duration::from_millis(1)).unwrap();
        assert!(
            outcomes
                .iter()
                .any(|line| line.contains("changed identity"))
        );
        assert!(outcomes.iter().any(|line| line.contains("protected")));
        assert!(observe(child.0.id()).is_some());
    }
    #[test]
    fn sigterm_stops_a_linked_process_and_reports_a_survivor_without_escalating() {
        let mut child = sleeper(false);
        let survivor = sleeper(true);
        let outcomes = terminate(
            &[stop(child.0.id()), stop(survivor.0.id())],
            Duration::from_millis(50),
        )
        .unwrap();
        assert!(!child.0.wait().unwrap().success());
        assert!(
            outcomes
                .iter()
                .any(|line| line.contains(&format!("PID {}", survivor.0.id()))
                    && line.contains("no further signal"))
        );
        assert!(observe(survivor.0.id()).is_some());
    }
}
