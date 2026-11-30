use super::{board_list, board_names, config, output, owner_commands, owner_for_board};
use malak::{CreationId, Error, Outcome};
use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) struct Entry {
    pub path: PathBuf,
    pub board: Result<config::Board, Error>,
}

impl Entry {
    pub(super) fn read(path: PathBuf) -> Self {
        Self {
            board: config::Config::read(Some(path.clone())).map(|config| config.board),
            path,
        }
    }
}

pub(super) fn stop_all(explicit: Option<PathBuf>) -> Result<(), Error> {
    let root = board_list::directory()?;
    let boards = board_names::discover(&root, explicit);
    stop(&boards, false, |board, title, detail| {
        let config = board.primary().path.to_string_lossy();
        let mut fields = vec![("Config", config.as_ref())];
        fields.extend(detail);
        output::details(title, &fields)
    })
}

pub(super) fn stop_selected(path: Option<PathBuf>, run: Option<CreationId>) -> Result<(), Error> {
    super::caller_policy::command(
        path.clone(),
        super::caller_policy::Operation::BoardStop,
        "board",
        super::caller_policy::Scope::OwnerOnly,
    )?;
    let settings = config::Config::read(path)?.board;
    let (mut client, _) = owner_for_board(&settings)?;
    let run = match run {
        Some(run) => run.to_string(),
        None => owner_commands::current_run(&mut client)?,
    };
    stop_board(&settings, client, &run)?;
    output::details("Board stopped.", &[("Run", &run)])
}

pub(super) fn stop_board(
    settings: &config::Board,
    mut client: owner_commands::Client,
    run: &str,
) -> Result<(), Error> {
    let socket =
        config::open_owned_directory(&settings.socket_folder, false).map_err(config::io_error)?;
    owner_commands::stop_run(&mut client, run)?;
    drop(client);
    if let Some(socket) = socket {
        await_release(socket.file()).map_err(config::io_error)?;
    }
    Ok(())
}

pub(super) fn stop(
    boards: &[board_names::LocalBoard],
    dry_run: bool,
    report: impl Fn(&board_names::LocalBoard, &str, Option<(&str, &str)>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut refused = None;
    for board in boards {
        if let Err(error) = super::caller_policy::command(
            Some(board.primary().path.clone()),
            super::caller_policy::Operation::BoardStop,
            "board",
            super::caller_policy::Scope::OwnerOnly,
        ) {
            refused = Some(error);
        }
    }
    if let Some(error) = refused {
        return Err(error);
    }
    stop_with(boards, dry_run, None, None, report)
}

/// The exact runs shown before an account-wide owner confirmation.
pub(super) struct StopPlan(BTreeMap<PathBuf, Result<Option<String>, StopError>>);

impl StopPlan {
    pub fn prepare(boards: &[board_names::LocalBoard]) -> Self {
        Self(
            boards
                .iter()
                .map(|board| {
                    let entry = board.primary();
                    let result = entry
                        .board
                        .as_ref()
                        .map_err(|error| StopError::Unknown(error.clone()))
                        .and_then(|settings| stop_one(settings, true, None));
                    (entry.path.clone(), result)
                })
                .collect(),
        )
    }

    pub fn show(&self) -> Result<(), Error> {
        for (config, result) in &self.0 {
            let detail = match result {
                Ok(Some(run)) => ("Run", run.clone()),
                Ok(None) => ("State", "already stopped".into()),
                Err(StopError::Unknown(error) | StopError::Running(error)) => {
                    ("Reason", error.to_string())
                }
            };
            output::details(
                "Stop board",
                &[("Config", &config.to_string_lossy()), (detail.0, &detail.1)],
            )?;
        }
        Ok(())
    }
}

pub(super) fn stop_confirmed(
    boards: &[board_names::LocalBoard],
    dry_run: bool,
    caller: &serde_json::Value,
    plan: &StopPlan,
    report: impl Fn(&board_names::LocalBoard, &str, Option<(&str, &str)>) -> Result<(), Error>,
) -> Result<(), Error> {
    stop_with(boards, dry_run, Some(caller), Some(plan), report)
}

fn stop_with(
    boards: &[board_names::LocalBoard],
    dry_run: bool,
    caller: Option<&serde_json::Value>,
    plan: Option<&StopPlan>,
    report: impl Fn(&board_names::LocalBoard, &str, Option<(&str, &str)>) -> Result<(), Error>,
) -> Result<(), Error> {
    if boards.is_empty() {
        return output::result("No board configurations found.");
    }
    let mut failed = false;
    for board in boards {
        let result = match &board.primary().board {
            Ok(settings) => match plan.and_then(|plan| plan.0.get(&board.primary().path)) {
                Some(Err(error)) => Err(error.clone()),
                expected => stop_one(
                    settings,
                    dry_run,
                    expected.and_then(|result| result.as_ref().ok()),
                ),
            },
            Err(error) => Err(StopError::Unknown(error.clone())),
        };
        let (title, detail) = match result {
            Ok(Some(run)) => (
                if dry_run {
                    "Would stop board."
                } else {
                    "Board stopped."
                },
                Some(("Run", run)),
            ),
            Ok(None) => ("Board already stopped.", None),
            Err(StopError::Unknown(error)) => (
                "Could not inspect board.",
                Some(("Reason", error.to_string())),
            ),
            Err(StopError::Running(error)) => {
                failed = true;
                (
                    "Could not stop running board.",
                    Some(("Reason", error.to_string())),
                )
            }
        };
        if let Some(caller) = caller {
            let result = if matches!(
                title,
                "Could not stop running board." | "Could not inspect board."
            ) {
                Err(Error::unavailable(detail.as_ref().map_or_else(
                    || "board unavailable".to_owned(),
                    |(_, reason)| reason.clone(),
                )))
            } else {
                Ok(())
            };
            super::caller_policy::account::record(
                &board.primary().path,
                "board stop",
                "board",
                caller,
                result.as_ref().map(|_| ()),
            )?;
        }
        report(
            board,
            title,
            detail
                .as_ref()
                .map(|(label, value)| (*label, value.as_str())),
        )?;
    }
    if failed {
        return Err(Error::unavailable(
            "one or more running boards could not be stopped",
        ));
    }
    Ok(())
}

#[derive(Clone)]
enum StopError {
    Unknown(Error),
    Running(Error),
}

fn stop_one(
    board: &config::Board,
    dry_run: bool,
    expected: Option<&Option<String>>,
) -> Result<Option<String>, StopError> {
    let inspect = |error| StopError::Unknown(config::io_error(error));
    let Some(directory) =
        config::open_owned_directory(&board.socket_folder, false).map_err(inspect)?
    else {
        return Ok(None);
    };
    let folder = directory.file();
    if try_lock(folder).map_err(inspect)? {
        return Ok(None);
    }
    match request(board, dry_run, expected) {
        Ok(run) => {
            if !dry_run {
                await_release(folder)
                    .map_err(|error| StopError::Running(config::io_error(error)))?;
            }
            Ok(Some(run))
        }
        // Another command may have stopped the run after we checked the
        // lock. Its owner door can already be closing as we connect.
        Err(ref error)
            if error.outcome() == Outcome::Unavailable && await_release(folder).is_ok() =>
        {
            Ok(None)
        }
        Err(_) if try_lock(folder).unwrap_or(false) => Ok(None),
        Err(error) => Err(StopError::Running(error)),
    }
}

fn request(
    board: &config::Board,
    dry_run: bool,
    expected: Option<&Option<String>>,
) -> Result<String, Error> {
    let (mut client, _) = owner_for_board(board)?;
    let run = owner_commands::current_run(&mut client)?;
    if expected.is_some_and(|expected| expected.as_ref() != Some(&run)) {
        return Err(Error::refused(
            "the board run changed after the uninstall plan",
        ));
    }
    if !dry_run {
        owner_commands::stop_run(&mut client, &run)?;
    }
    Ok(run)
}

pub(super) fn try_lock(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub(super) fn is_running(settings: &config::Board) -> Result<bool, Error> {
    let Some(directory) =
        config::open_owned_directory(&settings.socket_folder, false).map_err(config::io_error)?
    else {
        return Ok(false);
    };
    try_lock(directory.file())
        .map(|unlocked| !unlocked)
        .map_err(config::io_error)
}

fn await_release(file: &File) -> io::Result<()> {
    // The socket lock stays held after the STOP receipt until the doors
    // close and the store is released.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if try_lock(file)? {
            return Ok(());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the board still holds its socket folder",
            ));
        }
        std::thread::sleep(left.min(Duration::from_millis(25)));
    }
}
