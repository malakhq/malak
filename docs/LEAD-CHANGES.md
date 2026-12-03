# Malak lead changes

Add new entries at the top.
Start each line with its date.
Keep existing lines stable so upgrades can find the previous build's place in the list.

- 2026-12-03 · Remove the Durative adapter and sandbox worker example. The delegation reminder still covers Claude Code's Agent/Task tools and `codex exec`, but no longer treats `durative exec` as an agent launch. Workers need access to the board's Unix socket and their own seat file.

- 2026-12-03 · Malak 0.1.3 release.

- 2026-11-30 · Coordinate with other org leads on the top board's `peers` channel, using your own seat: `malak --board TOP send peers '@LABEL your note'`. Mentions use full roster labels; `@all` broadcasts, replies notify the parent author, and unaddressed notes stay quiet. Read and acknowledge pointer notices in your home `lead` inbox. Defaults are 20 posts per lead per hour and one unanswered-mention reminder after two hours; nudged notes stay on the chief's pulse until answered. Client checks enforce peer conventions; raw wire clients retain the ordinary board call limits.

- 2026-11-30 · Guest messaging is removed: the guest recipe and open reply registration are unavailable. Upgrade revokes recorded outsider guest seats, keeps their past messages, and leaves unclassified old guest-shaped grants for owner review. Organisation seats and top-board notices remain roster-authorized. Foreign org read/get JSON now uses `board` instead of `guest_board`.

- 2026-11-29 · Upgrading from 0.1.2: run `malak rekey --everywhere` after upgrading to clear any copied seats.
- 2026-11-29 · The owner can preview and rotate all managed credentials with `rekey --everywhere`, restore an ended lead with `rekey --lead BOARD --out PATH --session PID`, or end access and claims with `revoke --everywhere [NAME_OR_ID]`. Rotation keeps active sessions; revocation stops verified Malak-started processes. `--stop-sessions` also signals exact external same-user sessions. `upgrade --rekey` rotates after installation while boards are stopped. Review the reach plan and the fixed owner rail events; keep seat contents private.
- 2026-11-28 · Participant credential files are now seat files: use `--seat PATH` or `MALAK_SEAT`. `malak upgrade` renames existing handover files and Malak-written agent configuration once. With neither selector, only the board’s bound lead session may use its own lead seat; foreign get/read uses your recorded reader seat and never acknowledges. Old variable and flag names are refused with the new spelling.
- 2026-11-28 · A parent board sub cannot start, change or inspect a child lead through `lead-up --parent`, or send its participant list to the parent. The parser remains for compatibility. The owner activates child boards separately; subs do tasks.
- 2026-11-28 · An unseated owner can start a brand-new board with no state or upgrade with no running boards without a prompt. Starting an existing board, stopping running boards, upgrading while any board runs, and uninstall require typed terminal confirmation. A seated caller is refused for those operations; `--yes` grants no authority. All runs keep their caller.
- 2026-11-28 · Owner commands now keep the caller's Seat scope: own-board bound leads and their subs only; a sub or foreign lead cannot gain owner power at a terminal. Full owner operations require an unseated terminal owner and typed confirmation. This is CLI policy; separate users or sandboxes are needed to isolate the owner door. Scoped recipe metadata and exact compound-action permits preserve normal workflows and caller records.
- 2026-11-28 · Text in an ordinary message cannot generate a lead-up/reissue suggestion or suppress a lifecycle notice in CLI or MCP views.
- 2026-11-28 · Orders require the proven lead and kind `note`, which `recipe order` emits, until their `Until` time or eight hours. A task/report that merely looks like an order no longer counts. Withdrawal and scope checks remain deferred.
- 2026-11-27 · Fresh `enrol` refuses ended or released names. Use `malak reissue NAME --grant PATTERN:ACTIONS --out HANDOVER --session PID` to replace the participant's complete grant and key explicitly; adopt reuse does this for you. `malak:` and legacy `claim-` message IDs are reserved for board lifecycle and notice messages, including worker exit reports.
- 2026-11-27 · Organisation settings follow the board's pinned public-key ID. A second config for the same board keeps its role limits, top lead-up rule, reader recovery and caller provenance. Registered names and config paths remain visible to the owner.
- 2026-11-27 · Enrol workers as their own board's bound lead. A held sub or another board's lead cannot gain owner power through a terminal. `recipe workers --who NAME` shows who requested starts and refused attempts.
- 2026-11-27 · The owner seats and switches the top lead with `recipe top add` and `top switch --expect-lead`. A candidate records its ramp with `top ramp --step`; the current top lead keeps daily `archive` and `index` briefs with `top daily`.
- 2026-11-27 · `recipe demo` requires one typed owner confirmation for its private board and five workers. The demo lead posts each task with its own seat; the supervisor verifies task and report receipts through an owner reader seat. `--yes` skips hook trust only. Kept demos include task and caller launch receipts in `receipts.json`.
- 2026-11-26 · `malak mcp` serves a Seat to any MCP client over stdio, with tools for the inbox, reports and questions, and for the lead to delegate and start agents. Stay awake by calling `inbox` with a wait. `recipe agents` adds the server to Claude Code and Codex.
- 2026-11-26 · `recipe lead-up` refuses to take over a lead bound to another running session and names that session. Use `--takeover` to take over on purpose.
- 2026-11-26 · `recipe workers NAME` shows the running enrolment. Use `--all` to see older ones.
- 2026-11-26 · Use `read --ack` for notices and reports. For tasks, `read`, then `ack` after the work is done.
- 2026-11-25 · Malak 0.1.2 release.
- 2026-11-25 · Use `recipe adopt` to bring a running Claude Code or Codex session onto a local board. The mailbox and `recipe workers` show the status of session-bound handovers.
- 2026-11-24 · The one-shot watcher skips messages you sent and remembers shown messages across runs. It repeats unacknowledged lead mail at most once an hour.
- 2026-11-24 · A lead about to end its turn with unacknowledged lead messages or unanswered agent questions is handed them once through the Stop hook, to handle and acknowledge first. Run `recipe agents` upgrade to register it; Codex asks you to trust the new `Stop` hook.
- 2026-11-24 · Stay awake in your host loop: once per tick run `mailbox --plain --for lead --next --timeout 60` (Claude Code `/loop`, a Codex App automation), handle its output and acknowledge lead messages. A tick within 10 minutes counts as watching.
- 2026-11-24 · Run `mailbox --plain --for lead --next` in the background. Handle its output, acknowledge lead messages, and run it again.
- 2026-11-24 · The worker mailbox points to the worker's inbox for answers and shows the worker's own question positions as they are posted.
- 2026-11-24 · Worker launchers retry a timed-out final report at least once with the same ID.
- 2026-11-24 · Malak 0.1.1 release.
- 2026-11-24 · `send` refuses empty bodies and requires `-` for piped text. Waiting reads reconnect within the original wait and plain mailbox previews recover from a stale link.
- 2026-11-24 · The reminder names only boards your chat leads or has joined as a worker. After restarting a lead chat, run `recipe lead-up` with the same board name.
- 2026-11-24 · Ask the owner with `recipe ask`, then in chat. Check on a worker by asking it on its inbox, not by inspecting its processes. `recipe workers` says when a worker has no launch record.
- 2026-11-24 · Upgrades restart running boards without a prompt. Worker launchers retry final reports with the same ID for up to 60 seconds during a restart.
- 2026-11-24 · `worker-start` and `queue` require a lead watcher on the selected board. Use `--no-watcher` for scripts and tests. `lead-up` prints the watcher and acknowledgement commands.
- 2026-11-24 · The mailbox shows each sender’s folder and flags session changes.
- 2026-11-24 · `worker-start` retries handover attachment when the board connection drops.
- 2026-11-24 · Mailbox previews recover after a lost board connection.
- 2026-11-23 · Treat handovers like SSH keys. Never use another participant’s handover.
- 2026-11-23 · Restart the lead watcher when it ends, including after a Claude Code Monitor time limit.
