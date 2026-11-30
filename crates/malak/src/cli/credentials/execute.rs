use super::{
    Mode,
    plan::{Board, Credential, Plan, Progress},
    processes, tokens,
};
use crate::cli::{
    board, board_group, board_id, caller_policy,
    config::{self, Config},
    managed_seats, output, owner_commands, owner_for_board_quiet,
};
use malak::{Error, ParticipantId};
use malak_core::{HandoverFile, HandoverTarget, HandoverWrite};
use malak_fs::{Directory, trusted_parent};
use nix::{fcntl::OFlag, unistd::geteuid};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

pub(super) fn run(plan: &Plan, caller: &Value) -> Result<(), Error> {
    let mut failures = Vec::new();
    let mut stops = Vec::new();
    let mut grace = 0;
    for board in &plan.boards {
        if let Some(reason) = &board.unknown {
            failures.push(format!("{} skipped: {reason}", board.name));
            continue;
        }
        if board.credentials.is_empty() && board.permits.is_empty() {
            continue;
        }
        let settings = Config::read(Some(board.config.clone()))?.board;
        if board_id::from_board(&settings).ok().as_ref() != board.board_id.as_ref() {
            failures.push(format!(
                "{} board identity changed; no credential change attempted",
                board.name
            ));
            break;
        }
        let result = (|| {
            if board_group::is_running(&settings)? != board.running {
                return Err(Error::refused("board running state changed after the plan"));
            }
            if !board.running && !caller["participant"].is_null() {
                return Err(Error::refused(
                    "stopped-board credential changes require an unseated owner",
                ));
            }
            caller_policy::account::record(
                &board.config,
                plan.operation.name(),
                "credential plan",
                caller,
                Ok(()),
            )?;
            let mut change = |client: &mut owner_commands::Client| {
                apply_board(plan.operation, board, client, &mut stops)
            };
            if board.running {
                change(&mut owner_for_board_quiet(&settings)?.0)
            } else {
                board::administer(&settings, change)
            }
        })();
        let audit = caller_policy::account::record(
            &board.config,
            plan.operation.name(),
            "credential result",
            caller,
            result.as_ref().map(|_| ()),
        );
        grace = grace.max(board.grace_ms);
        match result.and(audit) {
            Ok(()) => output::result(&format!("{}: credential steps completed.", board.name))?,
            Err(error) => {
                failures.push(format!(
                    "{} stopped: {error}; later boards were not attempted",
                    board.name
                ));
                break;
            }
        }
    }
    if plan.operation == Mode::Revoke {
        let mut seen = BTreeSet::new();
        stops.retain(|process| seen.insert((process.pid, process.start_time)));
        for outcome in processes::terminate(&stops, Duration::from_millis(grace))? {
            output::result(&outcome)?;
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::unavailable(failures.join("\n")))
    }
}

fn apply_board(
    mode: Mode,
    board: &Board,
    client: &mut owner_commands::Client,
    stops: &mut Vec<processes::Process>,
) -> Result<(), Error> {
    // Revocation must not wait behind another CLI's key publication/index lock.
    let registry = if mode == Mode::Rekey {
        Some(managed_seats::Registry::open(Some(board.config.clone()))?)
    } else {
        None
    };
    // Validate every selected fingerprint and destination before the first save.
    let current = owner_commands::status(client, &[])?;
    if board.complete_inventory {
        let actual: BTreeSet<_> = current["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|person| person["id"].as_str())
            .collect();
        let expected: BTreeSet<_> = board
            .credentials
            .iter()
            .map(|person| person.id.as_str())
            .collect();
        if actual != expected {
            return Err(Error::refused(
                "participant inventory changed after the plan",
            ));
        }
    }
    for credential in &board.credentials {
        verify(credential, &current)?;
        if mode == Mode::Rekey && !credential.revoked {
            for path in &credential.managed_files {
                file_policy(path)?;
            }
        }
    }
    for credential in &board.credentials {
        let result = if credential.revoked {
            Ok(())
        } else if mode == Mode::Revoke || credential.managed_files.is_empty() {
            end_access(board, credential, client)
        } else {
            rotate(
                board,
                credential,
                client,
                registry
                    .as_ref()
                    .ok_or_else(|| Error::refused("rekey registry unavailable"))?,
            )
        };
        if result.is_ok() && mode == Mode::Revoke {
            stops.extend(credential.processes.iter().cloned());
        }
        if let Err(error) = result {
            // A saved key can precede a failed publication. Keep its public
            // progress record; a fresh plan exposes any fingerprint mismatch.
            let _ = owner_commands::credential_notice(
                client,
                mode.name(),
                &credential.id,
                &credential.name,
                "failed",
            );
            return Err(error);
        }
        if !credential.revoked || mode == Mode::Revoke {
            owner_commands::credential_notice(
                client,
                mode.name(),
                &credential.id,
                &credential.name,
                "done",
            )?;
        }
        clear_progress(&board.state, &credential.id)?;
        output::result(&format!(
            "{} / {}: {}",
            board.name, credential.name, credential.action
        ))?;
    }
    if mode == Mode::Revoke {
        tokens::remove(&board.permits)?;
    }
    Ok(())
}

fn verify(credential: &Credential, status: &Value) -> Result<(), Error> {
    let current = status["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|person| person["id"] == credential.id)
        .ok_or_else(|| {
            Error::refused(format!(
                "participant {} disappeared after the plan",
                credential.id
            ))
        })?;
    if current["name"] != credential.name
        || current["revoked"].as_bool() != Some(credential.revoked)
        || current["fingerprint"].as_str() != credential.fingerprint.as_deref()
        || !same_claim(&current["claim"], &credential.claim)
    {
        return Err(Error::refused(format!(
            "{} fingerprint/state changed after the plan (expected {}, current {}); pending paths: {}",
            credential.id,
            credential.fingerprint.as_deref().unwrap_or("none"),
            current["fingerprint"].as_str().unwrap_or("none"),
            credential
                .managed_files
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(())
}

fn same_claim(current: &Value, planned: &Value) -> bool {
    current["state"] == planned["state"]
        && ["pid", "start_time", "program", "folder"]
            .into_iter()
            .all(|field| current["session"][field] == planned["session"][field])
}

fn rotate(
    board: &Board,
    credential: &Credential,
    client: &mut owner_commands::Client,
    registry: &managed_seats::Registry,
) -> Result<(), Error> {
    verify(credential, &owner_commands::status(client, &[])?)?;
    let id: ParticipantId = credential.id.parse()?;
    let expected = credential
        .fingerprint
        .as_deref()
        .ok_or_else(|| Error::refused("participant has no current key"))?;
    let progress_path = board.state.join("rekey-progress.json");
    if let Some(progress) = managed_seats::read::<Progress>(&progress_path)?
        && progress.participant_id != credential.id
    {
        return Err(Error::refused(format!(
            "finish pending publication for {} before rotating {}",
            progress.participant_id, credential.id
        )));
    }
    let mut progress = Progress {
        board_id: board
            .board_id
            .clone()
            .ok_or_else(|| Error::refused("board identity unavailable"))?,
        participant_id: credential.id.clone(),
        expected_fingerprint: expected.into(),
        managed_paths: credential.managed_files.clone(),
    };
    managed_seats::write(&progress_path, &progress)?;
    let primary = credential
        .managed_files
        .first()
        .ok_or_else(|| Error::refused("no managed destination"))?;
    if let Some(session) = &credential.restore_session {
        let actual = processes::restoration(session.pid)?;
        if actual.start_time != session.start_time || actual.program != session.program {
            return Err(Error::refused("restoration session changed after the plan"));
        }
    }
    client.rekey_session(
        &id,
        expected,
        primary
            .to_str()
            .ok_or_else(|| Error::refused("seat path must be UTF-8"))?,
        credential
            .restore_session
            .as_ref()
            .map(|session| session.pid),
    )?;
    output::result(&format!(
        "{} / {}: key replaced and {} rewritten",
        board.name,
        credential.name,
        primary.display()
    ))?;
    let current = owner_commands::status(client, &[("id", &credential.id)])?;
    let fingerprint = current["participants"][0]["fingerprint"]
        .as_str()
        .ok_or_else(|| {
            Error::unavailable("new key saved but its public fingerprint is unavailable")
        })?;
    let replacement = HandoverFile::read(primary)?;
    let produced = crate::cli::participant::seat_fingerprint(&replacement)?;
    if fingerprint != produced {
        return Err(Error::refused(format!(
            "{} changed key during publication; resume requires a fresh confirmed plan",
            credential.id
        )));
    }
    progress.expected_fingerprint = produced;
    managed_seats::write(&progress_path, &progress)?;
    let file = malak_fs::open_credential(primary, geteuid().as_raw()).map_err(config::io_error)?;
    let primary_reader = malak_fs::credential_reader(&file).map_err(config::io_error)?;
    drop(file);
    if credential.managed_files.len() > 1 {
        for path in credential.managed_files.iter().skip(1) {
            let reader = file_policy(path)?
                .and_then(|policy| policy.reader)
                .unwrap_or(primary_reader);
            HandoverTarget::prepare(path, reader, HandoverWrite::Replace)?.write(&replacement)?;
            output::result(&format!(
                "{} / {}: {} rewritten",
                board.name,
                credential.name,
                path.display()
            ))?;
        }
    }
    for path in &credential.managed_files {
        registry.record_fingerprint(&credential.id, path, fingerprint)?;
    }
    Ok(())
}

fn end_access(
    board: &Board,
    credential: &Credential,
    client: &mut owner_commands::Client,
) -> Result<(), Error> {
    verify(credential, &owner_commands::status(client, &[])?)?;
    let id: ParticipantId = credential.id.parse()?;
    if id.is_lead() {
        let disposable = Disposable::new(&board.state)?;
        client.rekey(
            &id,
            credential
                .fingerprint
                .as_deref()
                .ok_or_else(|| Error::refused("lead key unavailable"))?,
            disposable
                .path
                .to_str()
                .ok_or_else(|| Error::refused("invalid discard path"))?,
        )?;
        disposable.destroy()?;
        output::result(&format!(
            "{}: previous lead credentials refused; disposable replacement removed",
            board.name
        ))?;
    }
    let current = owner_commands::status(client, &[("id", &credential.id)])?;
    if current["participants"][0]["claim"]["state"] == "bound" {
        owner_commands::release_quiet(client, &credential.id)?;
        output::result(&format!(
            "{} / {}: session claim ended",
            board.name, credential.name
        ))?;
    }
    if !id.is_lead() {
        owner_commands::revoke_quiet(client, &id)?;
        output::result(&format!(
            "{} / {}: access revoked",
            board.name, credential.name
        ))?;
    }
    Ok(())
}

pub(super) struct FilePolicy {
    pub reader: Option<u32>,
    pub unsafe_access: bool,
}

pub(super) fn file_policy(path: &Path) -> Result<Option<FilePolicy>, Error> {
    let (parent, name) = trusted_parent(path, geteuid().as_raw()).map_err(config::io_error)?;
    let file = match parent.open_file(
        name.to_str()
            .ok_or_else(|| Error::refused("invalid seat filename"))?,
        OFlag::O_RDONLY | OFlag::O_NONBLOCK,
    ) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(config::io_error(error)),
    };
    let reader = malak_fs::credential_reader(&file).ok();
    malak_fs::replacement_permissions(
        &file,
        geteuid().as_raw(),
        reader.unwrap_or(geteuid().as_raw()),
    )
    .map_err(config::io_error)?;
    Ok(Some(FilePolicy {
        reader,
        unsafe_access: reader.is_none(),
    }))
}

fn clear_progress(state: &Path, id: &str) -> Result<(), Error> {
    let path = state.join("rekey-progress.json");
    if managed_seats::read::<Progress>(&path)?.is_some_and(|progress| progress.participant_id == id)
    {
        let directory = Directory::open(state).map_err(config::io_error)?;
        directory
            .remove("rekey-progress.json")
            .map_err(config::io_error)?;
        directory.sync().map_err(config::io_error)?;
    }
    Ok(())
}

struct Disposable {
    path: PathBuf,
    cleanup: Child,
}

impl Disposable {
    fn new(state: &Path) -> Result<Self, Error> {
        let name = format!(".rekey-discard-{}", crate::cli::participant::random_id()?);
        let root = Directory::open(state).map_err(config::io_error)?;
        let (_, created) = root
            .child_or_create(name.as_ref())
            .map_err(config::io_error)?;
        if !created {
            return Err(Error::refused("discard directory already exists"));
        }
        let folder = state.join(name);
        use std::os::unix::process::CommandExt;
        let cleanup = Command::new("/bin/sh")
            .args([
                "-c",
                "IFS= read -r unused; /bin/rm -rf -- \"$1\"",
                "malak-rekey-cleanup",
            ])
            .arg(&folder)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|error| {
                let _ = std::fs::remove_dir(&folder);
                config::io_error(error)
            })?;
        Ok(Self {
            path: folder.join("seat"),
            cleanup,
        })
    }

    fn destroy(mut self) -> Result<(), Error> {
        self.cleanup.stdin.take();
        let status = self.cleanup.wait().map_err(config::io_error)?;
        let folder = self.path.parent().unwrap();
        if !status.success() || folder.try_exists().map_err(config::io_error)? {
            return Err(Error::unavailable(format!(
                "could not remove disposable credential directory {}",
                folder.display()
            )));
        }
        Directory::open(folder.parent().unwrap())
            .and_then(|directory| directory.sync())
            .map_err(config::io_error)
    }
}

impl Drop for Disposable {
    fn drop(&mut self) {
        self.cleanup.stdin.take();
        let _ = self.cleanup.wait();
    }
}
