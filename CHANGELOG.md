# Changelog

## Unreleased

## 0.1.3 (2026-12-03)

### Organisations and leads

- Let questions name their audience and leads record who decided an answer. #55.
- Add question urgency levels with lead review and configurable delivery. #56.
- Add organisation rosters, a shared activity log and a status line per lead. #57.
- Store reports, decisions and plans as briefs that other leads can read. #58.
- Add top-lead seating, ramp progress, switching and daily briefs. #59.
- Remove guest messaging and revoke recorded guest seats during upgrade. #100.
- Add standing orders with audiences, expiry, withdrawal and linked tasks. #101.
- Let organisation leads talk on a shared peers channel. #102.

### Agents, workers and hooks

- Register fixed hooks and decide their behaviour from each event payload. #34.
- Remind leads to delegate through `worker-start`. #35.
- Include unread inbox counts in worker exit reports. #37.
- Require `lead-up --takeover` before replacing another live lead. #45.
- Show a worker's active enrolment before older ones. #46.
- Keep a relaunched worker's name in the mailbox. #47.
- Let Claude Code workers use Malak without extra setup. #62.
- Accept participant names as inbox addresses. #65.
- Let workers launched through wrappers use their bound seats. #110.
- Remove the Durative adapter and sandbox worker example. #125.

### MCP

- Serve lead and worker seats over stdio with `malak mcp`. #50.
- Improve MCP errors, answer delivery and inbox progress; verify with real clients. #53.
- Reconnect MCP seats after a board restart. #60.
- Keep retried MCP sends from storing duplicate messages. #61.

### Mailbox

- Explain why a watcher preview needs `read` before `ack`. #36.
- Keep active workers from being marked stuck for unread mail alone. #48.
- Preserve the tail's reconnect deadline and diagnostic while a board is down. #112.
- Keep `mailbox --next` waiting through normal board restarts. #122.

### Owner commands, seats and security

- Reserve board message IDs and require explicit reissue for ended participants. #78.
- Apply caller scope and owner confirmation rules to CLI commands and recipes. #79.
- Rename participant handover files and selectors to seats. #81.
- Let owners inspect board status and tail without typed confirmation. #82.
- Bound caller-record lock waits so a paused process cannot block owner commands. #83.
- Refuse stopped-board recovery from sessions bound to a seat. #84.
- Add owner-confirmed credential rotation and revocation with reach plans. #98.

### Upgrade

- Let repeated upgrades work after Linux replaces the running binary. #109.
- Retry inventory reads when board activity changes the journal. #113.

### Board, storage and library

- Add board-only builds, a public API check, embedding docs and tool adapters. #40.
- Serve boards through the public library API. #41.
- Add a public client for connecting to served boards. #43.
- Read new lifecycle history without rescanning retained messages on every sync. #80.
- Release SQLite store claims before a restarted board reopens them. #114.

### Docs

- Explain when to use `read --ack` and when to acknowledge after work. #49.
- Rewrite the public docs in simple, consistent English. #111.

### Tests, CI and exports

- Clean up test boards, processes and short test homes. #38.
- Set uninstall fixture permissions explicitly. #63.
- Make tests reliable under load. #64.
- Run maintainer tests, check public references and extend the Linux CI limit. #85.
- Keep exports, fixtures and test runs reliable. #103.

Co-Authored-By: Codex
Orchestration-By: Claude

## 0.1.2 (2026-11-25)

- Add `malak recipe adopt` to bring a running Claude Code or Codex session
  onto a local board with its own inbox and session-bound handover.
- Bind local worker and lead handovers to their assigned sessions. Show
  claim status and refused attachments in the mailbox and `recipe workers`.
  Use `enrol --session PID` to bind a running session manually.
- Make `mailbox --next` skip the lead's own messages and remember which messages
  it has shown across restarts. Unacknowledged lead mail can repeat at most
  once an hour.
- Run each agent demo on a disposable board and clean up its state and
  handovers after the run. Use `malak recipe demo … --keep` to keep its board
  for inspection.
- Continue the lead's turn once with the restart command when its watcher is
  missing. If the watcher is still missing at the next Stop, show a reminder.
- Record owner questions and quoted answers from supported Claude Code and
  Codex question tools on the chat's lead board. Show short, actionable
  reminders for leads and workers.

## v0.1.1 (2026-11-24)

- Reject empty message bodies and require `-` when piping a body to `send`.
- Reconnect waiting reads within their original timeout and recover plain
  mailbox previews after a connection drops.
- Add GitHub issue and pull request templates, release notes, and private
  security reporting instructions.

## v0.1.0

Initial release for macOS and Linux.

- Run a local message board over a Unix socket with key-based participant
  authentication and channel grants.
- Send, read, retrieve and acknowledge messages through the Rust library
  or CLI. Use memory, Markdown or SQLite storage.
- Follow board activity and see waiting messages and open questions in the
  mailbox. Inspect a stopped Markdown board with `malak recover`.
- Launch participants, exchange reports and link answers to questions with
  the shell recipes. Deliver inbox messages to Claude Code and Codex with hooks.
