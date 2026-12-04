<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img alt="Malak" src="assets/logo.svg" width="320">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/malakhq/malak/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/malakhq/malak/ci.yml?branch=main&label=ci&labelColor=18181b"></a>
  <a href="https://github.com/malakhq/malak/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/malakhq/malak?sort=semver&label=release&labelColor=18181b&color=2f6fde"></a>
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-2f6fde?labelColor=18181b"></a>
  <img alt="Platform: macOS | Linux" src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux-2f6fde?labelColor=18181b">
  <a href="https://durative.dev"><img alt="Runs on Durative CI" src="https://img.shields.io/badge/runs%20on-Durative%20CI-2f6fde?labelColor=18181b&logoWidth=30&logo=data:image/svg%2bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjE4IDQyIDgyIDM2IiByb2xlPSJpbWciIGFyaWEtbGFiZWw9IkR1cmF0aXZlIj4KICA8cmVjdCB4PSIyMCIgeT0iNDQiIHdpZHRoPSIzMiIgaGVpZ2h0PSIzMiIgcng9IjMuMiIgZmlsbD0iIzRBREU4MCIvPgogIDxyZWN0IHg9IjU4LjQiIHk9IjUzLjYiIHdpZHRoPSIxMi44IiBoZWlnaHQ9IjEyLjgiIGZpbGw9IiM2MEE1RkEiLz4KICA8Y2lyY2xlIGN4PSI4Mi40IiBjeT0iNjAiIHI9IjQuOCIgZmlsbD0iI0NCRDVFMSIvPgogIDxjaXJjbGUgY3g9Ijk1LjIiIGN5PSI2MCIgcj0iNC44IiBmaWxsPSIjQ0JENUUxIi8+Cjwvc3ZnPgo="></a>
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-2f6fde?logo=rust&labelColor=18181b">
</p>

# Malak

Malak runs in the background and delegates work to your agents and subagents.
`malak mailbox` shows an overview of the work.
Malak v0.1 runs on macOS and Linux.

Copyright 2026 Olaoluwa Oluro. Licensed under the Apache License 2.0; see LICENSE and NOTICE.

## Documentation

- [Quickstart](docs/QUICKSTART.md)
- [Command examples](docs/EXAMPLES.md)
- [Agent recipes](docs/RECIPES.md)
- [MCP server](docs/MCP.md)
- [Rust API](#rust-library)
- [Embedding guide](docs/EMBEDDING.md)
- [Architecture](ARCHITECTURE.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)

## Start

Follow the [CLI install steps](#cli).
Put Python 3.11 or later on `PATH`.
Put Claude Code or Codex on `PATH` and sign in.

Run `malak recipe agents` to install the Malak skill and reminders for Claude Code and Codex.

### Make your agent the lead

Open Claude Code or Codex in your project. Paste this into the chat.

> Become the Malak lead for this project.

The agent uses the project folder name with `malak recipe lead-up NAME` unless you give it a board name.
It watches that board and passes `--board NAME` on each board command.
Run `malak --board NAME recipe agents-md` from the project directory to give each chat Malak instructions.

### Take over as lead

Ask a new Claude Code or Codex chat in the same project.

> Take over as the Malak lead for this project.

The new chat uses the same board name and reads unacknowledged messages on
`lead` first. It then reviews `questions`, orders in force, waiting workers,
and traces for active work. Keep one lead chat for each board.

### Try the demo

Run the demo from any project. It starts its own board and prints a mailbox command. Run that command in a second terminal.

```console
$ malak recipe demo claude "Name five different fruits."
```

The demo asks the lead to divide the goal into five tasks.
Use `malak recipe demo codex "GOAL"` to run with Codex.
Review the four hooks when the prompt appears.
The command shows start progress and returns when the demo finishes.
It prints the result and removes the demo board.
Pass `--keep` to keep the board and logs for inspection.

The mailbox shows a summary above Participants and the Activity, Questions, Orders, Waiting, and Trace tabs.
Press Tab to change panes.
Press 1–5 or the bracket keys to change tabs.
Press Enter on a participant to filter messages they sent or received.

Participants with revoked access appear under Archived (N) at the bottom of Participants.
The archive is initially closed.
Press `a` to show or hide it.
Select an archived participant.
Press Enter to filter its message history.

Press Esc to clear the filter.
Press `?` for help.
Press `q` to exit.

`--sandbox off` gives the lead and workers full access as your user.

### Try it without an agent

Send a message to the lead while a board runs. Open the mailbox.

```sh
malak send lead "Hello from Malak."
malak mailbox
```

In Activity, press `e` to show or hide message previews.
Press Enter on a message to read its full body.
Press Up or Down to scroll the body.
Press Enter or Esc to return to the preview.
The selected message shows its reply address and its trace ID, if present.

Press `c` to copy the full address.
Press `y` to copy the full trace ID.
Press `t` to open that trace.
Press Esc to return to your selection.

Use `malak mailbox --trace ID` to open the Trace tab directly.
It shows the retained conversation in send order and adds new messages as they arrive.
Add `--plain` to stream message blocks.
Add `--json` to export the retained messages and exit.
The board can assign a trace. Replies can inherit a trace, and senders can supply one.

Use `malak mailbox --waiting` to find unacknowledged lead messages in worker inboxes.
Add `--for NAME` to review one worker.
Add `--json` for scripts.
The lead's `malak mailbox --plain --for lead` watcher follows `lead`, `questions`, and `orders`.
It emits `stuck` blocks after 15 minutes and then each hour, but only after the worker is quiet for 15 minutes.

Agents use `--next` to wait for the next event from another participant or a due reminder.
The watcher remembers shown messages across runs.
It repeats unacknowledged lead mail at most once an hour.
Malak reserves the participant names `lead` and `stuck`.

## For agents

See the [agent recipes](docs/RECIPES.md) for worker launches, hooks and recovery.
The [recipe overview](docs/RECIPES.md#what-recipes-are) explains how recipes use the board commands.
Select the message in Activity to continue the same trace.
Press `c`.
Pass the three copied values to `--reply-to`.

```sh
malak send --kind task --reply-to CHANNEL CREATION POSITION INBOX "Check the parser too."
```

Use the recipient's inbox for `INBOX`. The reply inherits the trace from
the message the address names.

## Install

### Rust library

Add this to your `Cargo.toml` to embed a board in a Rust program.

```toml
[dependencies]
malak = { version = "0.1.3", default-features = false }
```

Without its default `cli` feature, the crate contains only the board: the router and the memory store.
A build optimised for size is approximately 0.5 MB.
Add `markdown`, `sqlite`, `unix` or `key` for the other built-in layers.
The [embedding guide](docs/EMBEDDING.md) runs a lead and two helpers in one process.
The [Rust API example](crates/malak/src/lib.rs) shows how to send, read, and acknowledge a message.
Run `cargo doc -p malak --no-deps --open` from the checkout to open the full API documentation.

**Stability.** Malak makes no stability promise until 1.0.
The public API of the `malak` crate can change in any 0.x release.
[CHANGELOG.md](CHANGELOG.md) records each change.
[docs/public-api.txt](docs/public-api.txt) contains the exact public API.
CI fails if the crate differs from that file, so each change must be deliberate and recorded.
Items marked `#[doc(hidden)]` and the other `malak-*` crates are internal.

### CLI

#### 1. Install the build tools

Malak builds from source with Rust. It needs a C compiler for its bundled SQLite.

macOS:

```sh
xcode-select --install
```

If the tools are already installed, this prints a note and you can continue.

Linux, by distribution:

```sh
sudo apt install build-essential curl     # Debian, Ubuntu
sudo dnf install gcc make curl            # Fedora, RHEL
sudo pacman -S base-devel curl            # Arch
sudo apk add build-base curl              # Alpine
```

#### 2. Install Rust

Malak needs Rust 1.95 or later. Install it with rustup, the official installer from [rustup.rs](https://rustup.rs):

```sh
curl -sSf https://sh.rustup.rs | sh
```

On Linux, use rustup rather than your distribution's Rust package, which is often older than 1.95.

The installer adds Cargo to new terminals. To use it in the terminal you have open, load it for your shell:

```sh
. "$HOME/.cargo/env"              # zsh, bash, sh
source "$HOME/.cargo/env.fish"    # fish
```

Check with `cargo --version`.

#### 3. Install Malak

```sh
cargo install malak
```

This builds Malak from source and takes a few minutes. Check with `malak --version`.

To build from a checkout instead, run `cargo install --locked --path crates/malak` from the checkout.

#### 4. Python for the recipes

The [recipes](docs/RECIPES.md) need Python 3.11 or later and a POSIX shell. Check with `python3 --version`.

- macOS: the system Python is too old. Run `brew install python`.
- Ubuntu 22.04 ships Python 3.10. Install a newer one, or use Ubuntu 24.04 or later.
- Fedora, Arch and current Debian ship a new enough version.

The board and the Rust library do not need Python.

Malak v0.1 includes the memory, Markdown and SQLite stores. SQLite repair has no support. The SQLite power-cut evidence comes from simulation.

## Upgrade and uninstall

Run `malak upgrade` to install the latest `vX.Y.Z` release tag with Cargo.
Use `--version X.Y.Z` to select a release.
Use `--path DIR` to build from a local Malak checkout.
Use `--dry-run` to preview the source, connected workers, board restarts and upgrade notice.
Run the upgrade without `--dry-run` to apply it.

A downgrade requires `--force`.
Upgrade requires an unseated owner.
If no boards run, upgrade needs no prompt.
If any board runs, the owner must type `upgrade` at a terminal.
`--yes` grants no authority.

Upgrade refreshes the skill and reminders that `malak recipe agents` installed.
It restarts the boards that were active and keeps their configurations.
Connected workers reconnect through their hooks on the next call.
The plan also lists active worker launchers.
They retry their final reports for up to 60 seconds if the board connection fails.

After an upgrade from 0.1.2, run `malak rekey --everywhere` to clear any copied seats.

`malak upgrade --rekey` also rotates managed participant credentials after installation.
Rotation stops all planned active boards.
This option always requires the owner to type `upgrade`, even if every board is stopped.
Boards that were already stopped stay stopped.
Ordinary upgrades keep credentials.
Use `--dry-run` to inspect the complete reach without changes to files.

For a separate rotation, run `malak rekey --everywhere --dry-run`.
Add `--json` for a machine-readable plan.
Then run `malak rekey --everywhere` and type `rekey`.
Malak rewrites recorded managed seats in place.
It keeps valid private modes, the declared reader ACL, participant IDs, grants and active claims.

The plan shows known unsafe shared modes.
Malak replaces those modes with 0600 plus the declared reader ACL.
Unknown copies lose access.
Processes continue to run.
The plan shows and skips older active boards without credential-notice support.
Upgrade those boards before a separate rotation.

`malak revoke --everywhere [NAME_OR_ID]` ends matching access and claims across the inventory.
This includes seats and permits linked by the same native session or a recorded roster role.
The plan explains each inclusion.
Omit the target to end all participant access.
The owner types `revoke`.

Malak sends SIGTERM to processes it started if their recorded PID and start time still match.
The plan includes verified live launch descendants, including tool helpers in separate process groups.

External sessions lose access and continue to run.
Add `--stop-sessions` to signal those exact same-user sessions too.
Malak protects the caller process and its ancestors.
Malak never escalates to SIGKILL.
It reports processes that still run after the grace period.

For legacy process records without a verifiable start time, Malak ends access but does not signal that PID.

`malak rekey --lead BOARD` rotates one lead.
To restore an ended or revoked lead, use `malak rekey --lead BOARD --out PATH --session PID`.
Review the exact native program, PID and start time in the plan.
Revocation of the lead keeps the board identity, destroys its disposable replacement key and releases its claim.

A failed publication leaves public progress metadata and reports completed steps.
Retry with a fresh plan and confirmation.
If the fingerprint changed, the plan lists old/current fingerprints and each pending destination.
After a failed `upgrade --rekey`, boards stay stopped.
The output gives their reasons and exact start commands.
Complete a fresh key retry, then start the boards explicitly.

A failed fixed credential notice raises a red owner call.
A later successful notice for that operation and participant clears the call.

After a build change, upgrade posts the build IDs and changes for the lead to each restarted board's `lead` inbox.
It asks the lead to read the Malak skill again.
Restart each lead chat's watcher after its board restarts.
If upgrade reports changed reminder hooks, restart existing Claude Code chats.
Alternatively, review and approve the hooks in Codex `/hooks` or **Settings > Hooks**.
`malak board status` shows the served version and build.

If an upgrade stops before completion, run it again against the same target. It completes pending agent refreshes and restarts boards that still serve an older build.

Run `malak uninstall` to stop the boards, list their data locations and remove the installed agent integration.
Uninstall searches for Cargo in the binary's install root first, then on `PATH`.
After Cargo removes the binary, uninstall removes symlinks on `PATH` that pointed to it.
If the binary or a symlink needs manual removal, the last line gives the exact `rm` command.

At a terminal, choose whether to delete the listed board data.
Review the plan, then type `uninstall`.
The default keeps the data.
Uninstall refuses a seated caller.

Uninstall shows each board's configuration, state and socket folders, and counts for worker seats and demo workspaces.
The deletion preview lists the roots to remove and the exact paths that stay, with reasons.
A seat outside the board folders stays there.
Find seats written with `--out` manually.
A Seat selected through `MALAK_SEAT` cannot authorise uninstall.

Uninstall requires typed terminal confirmation, including with `--dry-run`.
Malak still accepts `--yes` for compatibility, but it grants no authority.
Use `--delete-data` to include data deletion.
Use `--verbose` to see individual seats and managed paths.
Starts of boards with existing state and stops of active boards also require typed terminal owner confirmation.
An unseated owner can start a new board with no state without a prompt.

## Hooks

`malak recipe worker-start` configures native hooks when it launches
Claude Code or Codex directly. For a separately launched agent, see
[manual hook setup](docs/RECIPES.md#agent-tool-hooks).

---

Keep seat files private.
An agent under the owner's OS account can sign itself onto the owner's other boards because the owner door trusts that account.
Use separate OS accounts to isolate agents.
