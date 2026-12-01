//! Owner-confirmed credential plans across the local board inventory.

use super::{
    board_names, caller_policy, config, managed_seats, org, output, owner, owner_commands,
};
use clap::Args;
use malak::{Error, ParticipantId};
use std::{path::PathBuf, process::ExitCode};

mod execute;
mod links;
mod plan;
mod processes;
mod sources;
pub(in crate::cli) use sources::json_files;
mod tokens;
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub(super) struct UpgradePlan(plan::Plan);

pub(in crate::cli) fn managed_workers(
    settings: &config::Board,
    pin: &str,
) -> Result<std::collections::BTreeSet<String>, Error> {
    let mut sources = sources::Sources::default();
    sources.workers(settings, pin)?;
    sources.agents(&crate::cli::board_list::directory()?)?;
    // A roster reader is never a worker, even if its old target alias cannot
    // be resolved. Worker migration does not need a full credential inventory.
    let roster = managed_seats::read::<serde_json::Value>(&settings.state.join("org/roster.json"))?
        .unwrap_or_default();
    let readers: std::collections::BTreeSet<_> = roster["seats"]
        .as_object()
        .into_iter()
        .flat_map(|roles| roles.values())
        .flat_map(|seats| seats.as_array().into_iter().flatten())
        .filter_map(|seat| seat["id"].as_str())
        .chain(roster["owner"]["id"].as_str())
        .collect();
    Ok(sources
        .people
        .into_iter()
        .filter(|((board, id), evidence)| {
            board == pin
                && id != "lead"
                && !readers.contains(id.as_str())
                && matches!(evidence.role, Some("worker" | "demo agent"))
        })
        .map(|((_, id), _)| id)
        .collect())
}
impl UpgradePlan {
    pub fn show(&self, json: bool) -> Result<(), Error> {
        self.0.show(json)
    }
}

impl UpgradePlan {
    pub fn failure_report(&self, error: &Error) -> Result<(), Error> {
        for board in &self.0.boards {
            let settings = config::Config::read(Some(board.config.clone()));
            let running = settings
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|settings| crate::cli::board_group::is_running(&settings.board));
            if running.as_ref() == Ok(&false) {
                output::details(
                    &format!("{} left stopped.", board.name),
                    &[
                        (
                            "Reason",
                            &format!(
                                "{error}; {}",
                                if board.running {
                                    "stopped for this upgrade"
                                } else {
                                    "already stopped before this upgrade"
                                }
                            ),
                        ),
                        (
                            "Start",
                            &format!(
                                "malak --config {} board start",
                                output::shell_word(&board.config)
                            ),
                        ),
                    ],
                )?;
            } else if let Err(reason) = &running {
                output::details(
                    &format!("{} running state unknown.", board.name),
                    &[
                        ("Reason", &reason.to_string()),
                        (
                            "After repair",
                            &format!(
                                "malak --config {} board start",
                                output::shell_word(&board.config)
                            ),
                        ),
                    ],
                )?;
            }
            let notice = (|| {
                let settings = settings?.board;
                if crate::cli::board_id::from_board(&settings).ok().as_ref()
                    != board.board_id.as_ref()
                {
                    return Err(Error::refused(
                        "board identity changed; no failure notice posted",
                    ));
                }
                let post = |client: &mut owner_commands::Client| {
                    let current = owner_commands::status(client, &[("id", "lead")])?;
                    let name = current["participants"][0]["name"].as_str().ok_or_else(|| {
                        Error::unavailable("lead identity unavailable for failure notice")
                    })?;
                    owner_commands::credential_notice(client, "rekey", "lead", name, "failed")
                };
                if running? {
                    post(&mut crate::cli::owner_for_board_quiet(&settings)?.0)
                } else {
                    crate::cli::board::administer(&settings, post)
                }
            })();
            if notice.is_ok() {
                output::result(&format!(
                    "{}: failed credential notice recorded as a red owner call.",
                    board.name
                ))?;
            }
            if let Err(reason) = notice {
                output::details(
                    &format!("Could not persist the failure notice on {}.", board.name),
                    &[("Reason", &reason.to_string())],
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Rekey,
    Revoke,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Rekey => caller_policy::Operation::Rekey,
            Self::Revoke => caller_policy::Operation::Revoke,
        }
        .policy()
        .0
    }
}

#[derive(Args)]
pub(super) struct RekeyOptions {
    /// Existing participant ID, or use --everywhere or --lead BOARD.
    #[arg(required_unless_present_any = ["everywhere", "lead"], conflicts_with_all = ["everywhere", "lead"])]
    id: Option<ParticipantId>,
    #[arg(long, requires = "id")]
    fingerprint: Option<String>,
    #[arg(long, requires = "out", conflicts_with = "everywhere")]
    session: Option<u32>,
    /// Destination for an individual replacement or a restored lead seat.
    #[arg(long, required_unless_present_any = ["everywhere", "lead"], conflicts_with = "everywhere")]
    out: Option<PathBuf>,
    /// Rotate every issued seat across the owner's board inventory.
    #[arg(long, conflicts_with = "lead")]
    everywhere: bool,
    /// Rotate or restore one named board's lead without retaining old copies.
    #[arg(long, value_name = "BOARD")]
    lead: Option<String>,
    /// Show the complete reach without changing files or credentials.
    #[arg(long)]
    dry_run: bool,
    /// Render the reach plan as JSON.
    #[arg(long)]
    json: bool,
}

impl RekeyOptions {
    pub fn description(&self) -> String {
        self.id.as_ref().map_or_else(
            || "replace credentials in the owner plan".into(),
            |id| format!("replace the credential for {id}"),
        )
    }
}

#[derive(Args)]
pub(super) struct RevokeOptions {
    /// Participant name or ID; omit with --everywhere to end all access.
    #[arg(value_name = "NAME_OR_ID", required_unless_present = "everywhere")]
    target: Option<String>,
    /// End matching access on every board, or all access without a target.
    #[arg(long)]
    everywhere: bool,
    /// Also send SIGTERM to exact linked sessions Malak did not start.
    #[arg(long)]
    stop_sessions: bool,
    /// Show the complete reach without changing files, access or processes.
    #[arg(long)]
    dry_run: bool,
    /// Render the reach plan as JSON.
    #[arg(long)]
    json: bool,
}

impl RevokeOptions {
    pub fn description(&self) -> String {
        self.target.as_ref().map_or_else(
            || "end access across the board inventory".into(),
            |target| format!("revoke access for {target}"),
        )
    }
}

struct Selection {
    config: Option<PathBuf>,
    everywhere: bool,
    target: Option<String>,
    lead_only: bool,
    out: Option<PathBuf>,
    session: Option<u32>,
    fingerprint: Option<String>,
}

pub(super) fn prepare_upgrade(config: Option<PathBuf>) -> Result<UpgradePlan, Error> {
    plan::Plan::collect_for_upgrade(&Selection {
        config,
        everywhere: true,
        target: None,
        lead_only: false,
        out: None,
        session: None,
        fingerprint: None,
    })
    .map(UpgradePlan)
}

pub(super) fn execute_upgrade(plan: &UpgradePlan, caller: &serde_json::Value) -> Result<(), Error> {
    let mut plan = plan.0.clone();
    if plan.operation != Mode::Rekey || plan.stop_sessions {
        return Err(Error::refused("invalid upgrade credential plan"));
    }
    for board in &mut plan.boards {
        let settings = config::Config::read(Some(board.config.clone()))?.board;
        board.state = settings.state;
        board.grace_ms = settings.caller_policy.stop_sessions_grace_ms;
        board.complete_inventory = true;
        board.running = false;
    }
    execute::run(&plan, caller)
}

pub(super) fn rekey(config: Option<PathBuf>, options: RekeyOptions) -> Result<ExitCode, Error> {
    if let Some(id) = options
        .id
        .as_ref()
        .filter(|_| !options.dry_run && !options.json)
    {
        let out = options
            .out
            .as_ref()
            .ok_or_else(|| Error::refused("supply --out for an individual rekey"))?;
        caller_policy::command_with(
            config.clone(),
            caller_policy::Operation::Rekey,
            id.as_str(),
            if id.is_lead() {
                caller_policy::Scope::OwnerOnly
            } else {
                caller_policy::Scope::OwnBoardAndSubs
            },
            serde_json::json!({"fingerprint":options.fingerprint,"out":std::path::absolute(out).map_err(config::io_error)?,"session":options.session}),
        )?;
        let mut activation = org::activation::Guard::begin(config.clone(), Some(id), false)?;
        if let Some(activation) = activation.as_mut() {
            activation.record(id, true)?;
        }
        let registry = managed_seats::Registry::open(config.clone())?;
        let mut client = owner(config)?;
        owner_commands::rekey(&mut client, id, options.fingerprint, out, options.session)?;
        registry.record(id, out)?;
        return Ok(ExitCode::SUCCESS);
    }
    let (config, target, lead_only) = if let Some(board) = options.lead {
        (
            Some(board_names::resolve(&board).map_err(Error::from)?),
            Some("lead".into()),
            true,
        )
    } else {
        (config, options.id.map(|id| id.to_string()), false)
    };
    run(
        Mode::Rekey,
        Selection {
            config,
            everywhere: options.everywhere,
            target,
            lead_only,
            out: options.out,
            session: options.session,
            fingerprint: options.fingerprint,
        },
        options.dry_run,
        options.json,
        false,
    )
}

pub(super) fn revoke(config: Option<PathBuf>, options: RevokeOptions) -> Result<ExitCode, Error> {
    run(
        Mode::Revoke,
        Selection {
            config,
            everywhere: options.everywhere,
            target: options.target,
            lead_only: false,
            out: None,
            session: None,
            fingerprint: None,
        },
        options.dry_run,
        options.json,
        options.stop_sessions,
    )
}

fn run(
    mode: Mode,
    selection: Selection,
    dry_run: bool,
    json: bool,
    stop_sessions: bool,
) -> Result<ExitCode, Error> {
    let local = !selection.everywhere && !selection.lead_only && !stop_sessions;
    // Ordinary single-board mutations retain their existing caller check and
    // prompt, including refusal of a copied owner credential before output.
    let local_proof = if local && !dry_run {
        Some(caller_policy::command(
            selection.config.clone(),
            match mode {
                Mode::Rekey => caller_policy::Operation::Rekey,
                Mode::Revoke => caller_policy::Operation::Revoke,
            },
            selection.target.as_deref().unwrap_or("lead"),
            if selection.target.as_deref() == Some("lead") {
                caller_policy::Scope::OwnerOnly
            } else {
                caller_policy::Scope::OwnBoardAndSubs
            },
        )?)
    } else {
        None
    };
    let authority = if local_proof.is_some() {
        None
    } else if local {
        Some(caller_policy::account::Account::inspect_local(
            selection.config.clone(),
            mode.name(),
            selection.target.as_deref().unwrap_or("lead"),
            false,
        )?)
    } else {
        Some(caller_policy::account::Account::inspect(
            selection.config.clone(),
            mode.name(),
        )?)
    };
    let plan = plan::Plan::collect(mode, &selection, stop_sessions)?;
    plan.show(json)?;
    if dry_run {
        return Ok(ExitCode::SUCCESS);
    }
    if !plan.has_changes() {
        let reasons = plan
            .boards
            .iter()
            .filter_map(|board| {
                board
                    .unknown
                    .as_ref()
                    .map(|reason| format!("{}: {reason}", board.name))
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(Error::unavailable(format!(
            "no known credential changes can be applied; {}",
            if reasons.is_empty() {
                "resolve the inventory or restoration issue shown in the plan"
            } else {
                &reasons
            }
        )));
    }
    let proof = match local_proof {
        Some(proof) => proof,
        None => authority.expect("inspection authority").confirm()?,
    };
    execute::run(&plan, &proof.caller)?;
    output::result("Credential plan completed.")?;
    Ok(ExitCode::SUCCESS)
}
