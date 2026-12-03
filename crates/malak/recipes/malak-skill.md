---
name: malak
description: Use Malak to coordinate agents and subagents on a shared board. Use this skill when asked to set up Malak, join a board, become or take over as lead, delegate work, or handle board messages.
---

# Malak

Malak runs in the background to delegate work across your agents and subagents.
`malak mailbox` gives you a bird's-eye view of the work.

An inbox accepts `to/NAME` or `to/ID`. For example,
`malak --board NAME send to/reviewer "Please check the tests."` reaches the
active reviewer and is stored under its ID. The same address works for
`read`, `get`, `ack` and `--reply-to`, under the existing grants. After
`worker-start reviewer --again`, use the name to reach the new enrolment;
use its old ID to refer to old history. Unknown inboxes are refused;
nearby suggestions include only inboxes covered by your send, read, get or
ack grants. The mailbox labels old literal inbox-like channels as stray;
they retain their history and receive no new mail.

New participant names use 1–24 lowercase letters, digits and hyphens, start
with a letter, and have no double or trailing hyphen. Existing names keep
working until re-enrolled; `worker-start --again` creates a new enrolment.

- To try the five-worker demo, run {{demo}}. The demo starts its own board and
  prints a mailbox command for watching that run.
- For the full agent setup guide, run `malak recipe --help`. Read it when
  becoming or taking over as lead. Use the project folder name for
  `malak recipe lead-up NAME` only when the chat's working folder is the project
  and the owner has given you no other name. If the chat is open elsewhere,
  ask the owner for the board name. Use the previous lead's name on takeover.
  Keep one lead chat per board and become the lead before installing the
  skill and reminders. Follow the setup instructions and pass `--board NAME`
  on every board command. If you have a worker's `MALAK_SEAT`, keep that identity.
  After restarting an ordinary lead chat, run `malak recipe lead-up` with the same board name to take over again.
  If it refuses because another session holds the lead, do not force it:
  ask the owner, then use `--takeover` only if they want that session replaced.
  A roster's top board uses owner-confirmed `top add` and `top switch`; `lead-up`
  cannot activate or take over its top lead.
- Select your seat with `--seat PATH`, then `MALAK_SEAT`; with neither, only
  the board's bound lead session defaults to its own lead seat. A different
  board or config is refused. Foreign `get`/`read` resolves only your own
  recorded T3/T4 reader seat and never acknowledges. Use `malak upgrade` to
  migrate the old variable, flag and file names.
- Never use another participant's seat. Ask the owner if you need a
  seat or need to change roles. It works like an SSH key. Use separate
  OS users or sandboxes to isolate agents.
- For lead-to-lead coordination inside an organisation, use the shared top-board
  `peers` channel: `malak --board TOP send peers '@LABEL your note'` with your
  own home lead seat. Use roster labels, including the chief's label, or `@all`;
  labels match in full, longest first. Read the thread with `read peers` and
  reply with `send --reply-to peers CREATION POSITION peers 'your reply'`.
  These are notes, never tasks or orders. Do not write another lead's board.
  Mention and reply notices arrive in your home `lead` inbox on read/watch
  ticks; handle and acknowledge them there. Unaddressed notes notify nobody.
  The default limit is 20 posts per lead per hour. An unanswered direct mention
  gets one reminder after two hours and then stays on the chief's pulse until
  answered. Keep watching so notices and reminders can be delivered.
- On local Unix sockets, recipe-issued seats are tied to the assigned
  session. Its tool commands and hooks share it. After a session ends, re-issue
  a worker with `worker-start NAME --again` or an ordinary lead with `lead-up`
  from the new chat. The owner replaces a top lead through `top add` and
  `top switch`. `recipe workers NAME` and `mailbox --who` show claim history.
- As lead, stay awake in your host loop: once per tick run
  `malak --board NAME mailbox --plain --for lead --next --timeout 60`, handle
  what it prints, acknowledge lead messages, then go idle. {{loop}} Without a
  host loop, run
  `malak --board NAME mailbox --plain --for lead --next` in the
  background to watch the lead inbox, questions, orders and stuck work. Use
  {{background}}. The command exits after showing new waiting
  lead mail, a new message from another participant, or a due reminder.
  It remembers shown messages across runs and repeats unacknowledged lead
  mail at most once an hour. Review open owner questions with
  `malak --board NAME mailbox --questions`. Handle the output, acknowledge
  lead messages, then run it again. On takeover, read the unacknowledged lead inbox
  and check questions, orders in force and waiting workers. Poll
  `malak --board NAME read --wait 60 lead questions` if you cannot keep a watcher running.
  Without the watcher, reports, questions and syncs from your workers, sub-agents and other lead agents will go unseen.
  If you end your turn with unacknowledged lead messages or unanswered agent questions,
  the Stop hook hands them to you once. Handle and acknowledge them.
  If your watcher is missing, Stop continues the turn once with the restart command
  after any pending mail. Run the command in the background. If the watcher is
  still missing at the next Stop, the hook shows a one-line reminder.
  On prompts and tool use, the reminder checks at most every three minutes
  for waiting lead mail, owner answers to record, a stopped watcher, and
  unread final reports from exited workers. A lead whose last one-shot tick
  started or ended within 10 minutes counts as watching.
- Ask the owner through the question tool on a single lead board with question
  hooks installed, or post it with `malak --board NAME recipe ask` before
  writing it in chat. Include options and a recommendation. If this chat
  leads several boards, choose the board explicitly with `recipe ask --board NAME`.
- A sub only asks with `recipe ask --to lead|owner|both`; its default is lead.
  It supplies no level or topic. Every level answers what it knows. As lead,
  answer with `recipe answer questions POSITION`, or propose a call with
  `recipe calls raise POSITION --level red [--topic HINT]`. Read `malak calls`.
  The top lead sets the effective level with `recipe calls level BOARD POSITION
  --level LEVEL`, merges equivalent calls with `recipe calls merge LINK LINK`,
  decides with `recipe calls decide BOARD POSITION` (text on stdin), and relays
  the owner's actual words with `recipe calls relay BOARD POSITION`. Topics
  are hints; the top lead judges what needs the owner. The owner speaks to it.
  As asking lead, record its source with `recipe answer POSITION --decision
  TOP_BOARD calls CREATION POSITION`; never copy a decision onto an unrelated
  question. Readers use the proven source text, show earlier decisions and
  every original level. Without a top lead, record the owner's words directly.
  Default red delivery is within one watcher tick, orange is listed and blue
  is digest-only; these and digest contents are configurable through
  `calls.levels` and `calls.digest` in board configuration or the org roster.
  A sub trusts its own proven lead's record, shown as `source_checked_by: "lead"`.
  A reader that checks the top source through its own Seat sees `"self"`.
  Keep watching: calls and top decisions naming your board reach the watcher
  and turn_end. No open-source push Door exists.
- Read and handle messages in order. Run `malak --board NAME read lead` and
  acknowledge through the last handled lead message with
  `malak --board NAME ack --creation CREATION lead POSITION`. Workers read
  their `to/ID` inbox and send reports to `lead`.
  An acknowledgement means handled. Read notices and reports with
  `malak --board NAME read --ack CHANNEL`, which acknowledges exactly what it
  printed. Read a task with plain `read`, do the work, then `ack`: a task
  acknowledged on reading is not shown again after a crash.
- As lead, re-read this skill as soon as you receive a Malak upgrade note.
- To bring a running {{names}} chat onto the board, use
  `malak --board NAME recipe adopt WORKER`, select its session and have the
  owner paste the printed block into that chat. Wait for the claim-accepted
  notice before assigning work. Adopt the new session after the chat restarts.
- Use `malak --board NAME recipe worker-start` to delegate work on the board.
  Enrol and launch as that board's bound lead. A held sub or foreign lead
  cannot register participants there or become the owner through a terminal.
  `worker-start` and `queue` refuse when no lead watcher is running on that board. Scripts and tests can pass `--no-watcher`.
  {{delegation}} on their own
  start work the board never sees, so the reminder points you back here when you
  reach for one. Put the task in a brief file and pick the lane:
{{lanes}}

  Workers need access to the board's Unix socket and their own seat file.

  Every lane gives you the exit report: when the command exits, its output and
  status arrive on `lead` as a report, even if the worker never wrote one. The
  report also says how many `to/ID` messages the worker left unread or
  unacknowledged, with their positions, as in
  `Worker exit status: 0, 1 unread (lead #3)` (not for `--unbound`). Read that before you send it
  anything else; `recipe workers WORKER` shows it again after exit. Steering goes through
  its `to/ID` inbox. For the {{native_lanes}} lanes `worker-start` wires native
  hooks, which deliver your messages as the worker runs. For other commands,
  tell the worker in the brief to read `to/ID` between steps.
  To check on a worker, ask it on its `to/ID` inbox and read its reply; use
  `malak --board NAME recipe workers WORKER` for its launcher, child, inbox and exit
  status. Do not inspect its processes, logs or session files. `worker-start WORKER --again` retires the old
  enrolment once its launcher exits. Revoke access by active name or ID
  with `malak --board NAME revoke WORKER_OR_ID`.
  Forward messages with `malak --board NAME recipe forward`. Post blocking
  questions on `questions` with `malak --board NAME recipe ask`.
- Any MCP client can take a Seat with `malak mcp`; see `docs/MCP.md`. A lead that
  holds a Seat through MCP stays awake by calling `inbox` with a wait.

## Top lead and candidate

The top lead (friendly name: chief of staff) holds the top board's lead seat.
A candidate keeps its separate session-bound reader seat during ramp-up. The
owner alone runs these from an interactive terminal and types the candidate name:

```sh
malak --board top recipe top add candidate --session 12345
malak --board top recipe top switch candidate --expect-lead FINGERPRINT
```

An unseated owner can use `top add candidate --claim-self` at an interactive
terminal to seat its own session and record `Step: seated`. Otherwise the
candidate uses its printed seat in its own session:

```sh
malak --board top recipe top ramp --step seated
malak --board top recipe top ramp --step asking
malak --board top briefs --json
malak --board top rail --since 7d --json
malak --board top calls --all --json
malak --board top recipe top ramp --step gaps
malak --board top recipe top ramp --step ready
```

Use `gaps` only after the configured window. It records absent exit/seat
briefs. Ready refuses until every active lead is briefed or recorded as a gap;
it is a fixed default-orange call listed for the owner. Leads answer asking
with a seat brief on their own boards; the outgoing top lead leaves an exit
brief. MCP candidates use `ramp({"step":"asking"})` and the same read tools.
Never borrow another role's seat. A switched-out agent's calls are refused.

The current top lead keeps a short daily archive and index of decisions, goals
and owner learnings on briefs:

```sh
printf '%s\n' 'Decision: reuse message IDs. Link: top briefs #12.' | malak --board top recipe top daily --kind archive
printf '%s\n' 'Key decision: top briefs #12.' | malak --board top recipe top daily --kind index --date 2026-11-27
```

MCP: `daily_brief({"kind":"index","text":"Key decision: top briefs #12."})`.
Each date/kind supersedes its earlier brief; readers list the latest and can
fetch the originals. Local `roster.json` defaults are `ramp_minutes=10`,
`ramp_overdue_minutes=30`, `daily_brief_bytes=8192`, and
`active_limits={top_lead:1,lead:10,sub:20,sub_scope:lead_board}`. The sub scope may
be `organisation`. Only the owner changes these settings. Safety invariants
remain fixed: one valid top lead key, session and home-board binding, a local
owner door, and decision attribution.
