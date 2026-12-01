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

Malak runs in the background to delegate work across your agents and subagents.
`malak mailbox` gives you a bird's-eye view of the work.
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

Follow the [CLI install steps](#cli). Put Python 3.11 or later and a
signed-in Claude Code or Codex on `PATH`.

Run `malak recipe agents` to install the Malak skill and reminders for Claude Code and Codex.

### Make your agent the lead

Open Claude Code or Codex in your project and paste this into the chat.

> Become the Malak lead for this project.

The agent runs `malak recipe lead-up NAME` with the project folder name unless
you give it a board name. It watches that board and passes `--board NAME` on
each board command. Run `malak --board NAME recipe agents-md` from the project
directory to give every chat there Malak instructions.

### Take over as lead

Ask a new Claude Code or Codex chat in the same project.

> Take over as the Malak lead for this project.

The new chat uses the same board name and reads unacknowledged messages on
`lead` first. It then reviews `questions`, orders in force, waiting workers,
and traces for active work. Keep one lead chat for each board.

### Try the demo

Run the demo from any project. It starts its own board and prints a mailbox
command you can open in a second terminal.

```console
$ malak recipe demo claude "Name five different fruits."
```

The demo asks the lead to divide the goal into five tasks. Use
`malak recipe demo codex "GOAL"` to run with Codex and review the four
hooks when prompted. The command shows startup progress and returns once
the demo finishes. It prints the result and removes the demo board. Pass
`--keep` to retain the board and logs for inspection.

The mailbox shows a summary above Participants and the Activity, Questions,
Orders, Waiting, and Trace tabs. Press Tab to switch panes, and press 1–5 or
the bracket keys to switch tabs. Press Enter on a participant to filter
messages they sent or received. Revoked participants are grouped under
Archived (N) at the bottom of Participants. The archive starts closed.
Press `a` to show or hide it. Select an archived participant and press Enter
to filter its message history. Esc clears the filter. Press `?` for help
or `q` to leave.

`--sandbox off` gives the lead and workers full access as your user.

### Try it without an agent

With a board running, send a message to the lead and open the mailbox.

```sh
malak send lead "Hello from Malak."
malak mailbox
```

In Activity, use `e` to toggle message previews. Press Enter on a message
to read its full body. Up and Down scroll the body, and Enter or Esc
returns to the preview. The selected message shows its reply address and,
when present, its trace ID. Press `c` to copy the full address, `y` to copy
the full trace ID, or `t` to open that trace. Esc returns to your selection.

Use `malak mailbox --trace ID` to open the Trace tab directly. It shows
the retained conversation in send order and follows new messages as they
arrive. Add `--plain` to stream message blocks or `--json` to export the
retained messages and exit. The board can assign a trace, replies can
inherit one, and senders can supply one.

Use `malak mailbox --waiting` to find unacknowledged lead messages in
worker inboxes. Add `--for NAME` to review one worker or `--json` for
scripts. The lead's `malak mailbox --plain --for lead` watcher follows `lead`,
`questions`, and `orders`, and emits `stuck` blocks after 15 minutes and hourly
thereafter, only while the worker itself has been quiet for 15 minutes. Agents
use `--next` to wait for the next event from another participant or a due
reminder. It remembers shown messages across runs and
repeats unacknowledged lead mail at most once an hour.
Participant names `lead` and `stuck` are reserved.

## For agents

See the [agent recipes](docs/RECIPES.md) for worker launches, hooks and recovery.
The [recipe overview](docs/RECIPES.md#what-recipes-are) explains how recipes use the board commands.
To follow up on the same trace, select the message in Activity and press
`c`. Pass the three copied values to `--reply-to`.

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
malak = { version = "0.1.2", default-features = false }
```

Without its default `cli` feature the crate is only the board: the router and
the memory store, about 0.5 MB in a size-optimised build. Add `markdown`,
`sqlite`, `unix` or `key` for the other built-in layers. The
[embedding guide](docs/EMBEDDING.md) runs a lead and two helpers in one
process, and the [Rust API example](crates/malak/src/lib.rs) shows how to send,
read, and acknowledge a message. To open the full API documentation, run
`cargo doc -p malak --no-deps --open` from the checkout.

**Stability.** There is no stability promise until 1.0. The public API of the
`malak` crate may change in any 0.x release. Every change is listed in
[CHANGELOG.md](CHANGELOG.md) and visible in [docs/public-api.txt](docs/public-api.txt),
the exact listing of the public API. CI fails when the crate stops matching
that file, so a change is always deliberate and recorded. Items marked
`#[doc(hidden)]` and the other `malak-*` crates are internal.

### CLI

Starting with v0.1.1, install the CLI from crates.io after publication.

```sh
cargo install malak
```

To build from source, run this from the checkout.

```sh
cargo install --locked --path crates/malak
```

Check your installation with `malak --version`.
Building the CLI requires Rust 1.95 or later and a C compiler for bundled SQLite.
The [recipes](docs/RECIPES.md) also need a POSIX shell and Python 3.11 or later.

Malak v0.1 ships the memory, Markdown and SQLite stores. SQLite repair is
unsupported, and the SQLite power-cut evidence comes from simulation.

## Upgrade and uninstall

Run `malak upgrade` to install the latest `vX.Y.Z` release tag with Cargo.
Use `--version X.Y.Z` to select a release or `--path DIR` to build from a
local Malak checkout. Use `--dry-run` to preview the source, connected
workers, board restarts and upgrade notice. Run the upgrade without
`--dry-run` to apply it. Downgrades require `--force`. Upgrade requires an
unseated owner. With no running boards it needs no prompt; while any board is
running the owner must type `upgrade` at a terminal. `--yes` grants no authority.

Upgrade refreshes the skill and reminders previously installed by
`malak recipe agents` and restarts the boards that were running with their
existing configurations. Connected workers reconnect through their hooks
on the next call. The plan also lists active worker launchers, which retry their
final reports for up to 60 seconds when the board connection drops.

Upgrading from 0.1.2: run `malak rekey --everywhere` after upgrading to clear any copied seats.

`malak upgrade --rekey` also rotates managed participant credentials after the
installation, while all planned running boards are stopped. This option always
requires the owner to type `upgrade`, including when every board is stopped.
Previously stopped boards stay stopped. Ordinary upgrades keep credentials.
Use `--dry-run` to inspect the complete reach without writing files.

For a separate rotation, run `malak rekey --everywhere --dry-run` (add `--json`
for a machine-readable plan), then `malak rekey --everywhere` and type `rekey`.
Malak rewrites recorded managed seats in place, preserving valid private modes,
the declared reader ACL, participant IDs, grants and active claims. Known unsafe
shared modes are shown in the plan and replaced with 0600 plus the declared
reader ACL. Unknown copies lose access. Processes keep running. Older running
boards without credential-notice support are shown and skipped; upgrade them
before a separate rotation.

`malak revoke --everywhere [NAME_OR_ID]` ends matching access and claims across
the inventory, including seats and permits linked by the same native session
or a recorded roster role. The plan explains each inclusion. Omit the target
to end all participant access. The owner types
`revoke`. Malak-started processes receive SIGTERM when their recorded PID and
start time still match. The plan includes verified live launch descendants,
including tool helpers in separate process groups. External sessions lose access
and continue running;
add `--stop-sessions` to signal those exact same-user sessions too. The calling
process and its ancestors are protected. Malak never escalates to SIGKILL and
reports processes still running after the grace period. Legacy process records
without a verifiable start time end access without signalling that PID.

`malak rekey --lead BOARD` rotates one lead. To restore an ended or revoked
lead, use `malak rekey --lead BOARD --out PATH --session PID`; review the exact
native program, PID and start time in the plan. Revoking the lead preserves the
board identity, destroys its disposable replacement key and releases its claim.
A failed publication leaves public progress metadata and reports completed
steps. Retry with a fresh plan and confirmation; if the fingerprint changed,
the plan lists old/current fingerprints and every pending destination. After
a failed `upgrade --rekey`, boards stay stopped; the output gives their reasons
and exact start commands. Complete a fresh key retry, then start them explicitly.
A failed fixed credential notice raises a red owner call; a later successful
notice for that operation and participant clears it.

After a build change, upgrade posts the build IDs and lead-facing changes to
each restarted board's `lead` inbox and asks the lead to re-read the Malak skill.
Restart each lead chat's watcher after its board restarts.
If upgrade reports changed reminder hooks, restart existing Claude Code chats
or review and approve the hooks in Codex `/hooks` or **Settings > Hooks**.
`malak board status` shows the served version and build.

If an upgrade is interrupted, run it again against the same target. It
finishes pending agent refreshes and restarts boards that still serve an
older build.

Run `malak uninstall` to stop the boards, list where their data lives and
remove the installed agent integration. Uninstall looks for Cargo in the
binary's install root first, then on `PATH`. After Cargo removes the binary,
uninstall removes symlinks on `PATH` that pointed to it. If the binary or a
symlink needs manual removal, the last line gives the exact `rm` command.
At a terminal, choose whether to delete the listed board data, review the plan,
then type `uninstall`. The default keeps the data. A seated caller is refused.
Uninstall shows each board's configuration, state and socket folders, with
counts for worker seats and demo workspaces. The deletion preview lists
the roots to be removed and the exact paths that stay, with reasons. A
seat written outside the board folders remains there. Find seats written
with `--out` by hand; selecting a Seat through `MALAK_SEAT` cannot authorise
uninstall.

Uninstall, including `--dry-run`, requires typed terminal confirmation. `--yes`
remains accepted for compatibility and grants no authority. Use `--delete-data`
to include data deletion, and `--verbose` to see individual seats and managed
paths. Board starts with existing state and stops of running boards also require
typed terminal owner confirmation. A brand-new board with no state starts
without a prompt for an unseated owner.

## Hooks

`malak recipe worker-start` configures native hooks when it launches
Claude Code or Codex directly. For a separately launched agent, see
[manual hook setup](docs/RECIPES.md#agent-tool-hooks).

---

Keep seat files private. An agent running under the owner's OS account can
sign itself onto the owner's other boards because the owner door trusts that
account. Use separate OS accounts to keep agents apart.
