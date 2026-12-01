# Agent recipes

## What recipes are

A recipe is a workflow built from Malak's own commands. Run one with
`malak recipe NAME` or list the built-in recipes with `malak recipe`.
Each step uses the board's existing operations and the caller's authority.
Core commands such as `send`, `read`, `get`, `ack` and the owner commands
perform one board operation each through the stable command-line interface.

See the [command examples](EXAMPLES.md) for a runnable snippet for each recipe.

Inbox addresses in recipes accept `to/NAME` and `to/ID`; the board resolves
the active enrolment and checks the existing ID grants. For example, after
starting `reviewer`, run `malak send to/reviewer "Please check the tests."`
or `malak recipe forward questions 1 to/reviewer`. After
`worker-start reviewer --again`, that name reaches the new worker. Unknown
inbox names are refused and never create channels. Nearby suggestions
include only inboxes covered by the caller's send, read, get or ack grants.

New participant names use 1–24 lowercase letters, digits and hyphens, start
with a letter, and have no double or trailing hyphen. Existing names keep
working until re-enrolled; `worker-start --again` creates a new enrolment.

- `agents` installs or removes the user-level Malak skill and reminders.
- `agents-md` adds the Malak block to a project's agent instruction files.
- `answer` replies to a question and can assign follow-up work.
- `ask` posts a question that needs a person, with options and a recommendation.
- `await` waits for a worker's verified final report.
- `calls` raises, levels, merges, decides and relays calls.
- `brief put` stores an immutable brief as the board's lead.
- `demo` starts a lead and five workers on a disposable board.
- `forward` passes an existing message through the lead, preserving its source and trace.
- `handoff` passes a task or part of it to another agent on the same trace.
- `lead-up` sets up an agent chat to become or take over as the lead.
- `observe` shows the Malak visibility nudge in an agent session.
- `org` maintains the local organisation roster and read seats.
- `rail` records a dependency or a seat.
- `order` gives or withdraws a standing direction; `task` creates linked work.
- `queue` briefs a worker and starts it after its predecessor's verified final report.
- `adopt` enrols a running Claude Code or Codex session as a worker.
- `worker-start` enrols and launches a worker with its inbox and native hooks.
- `workers` shows launched and adopted workers by name.
- `wrapper` runs a worker with no board tools and posts its final result.

## Store and read briefs

The lead stores brief text or an artifact reference on its board:

```sh
printf '%s\n' 'Retry with the same message ID.' | malak recipe brief put --title 'Retry contract' --kind learned
malak briefs --kind learned --json
malak brief get build 1
malak brief view --since 24h --json
```

Kinds are `report`, `decision`, `spec`, `plan`, `learned`, `seat`, `exit`
and `other`. Add `--replaces POSITION` to supersede an earlier proven brief
on this board. Use `--kind withdrawn --replaces POSITION` to withdraw it.
Listings hide superseded and withdrawn briefs. Getting an old position
returns its original text, status and replacement link. Briefs are never
trimmed; the client refuses `trim briefs`.

Leads and the chief of staff read briefs through their own seats, including
existing read-only seats on other boards. `malak briefs --board NAME`
selects one of those boards. Subs cannot read `briefs`: their lead puts
the text their task needs directly into the task. Do not give a sub an
artifact reference into a brief store it cannot access. Every bounded
result reports how many items did not fit and gives paging guidance.
The brief view covers a lead's own board, or every roster board for the
chief of staff. An unreadable board is shown explicitly. The first omitted
board is named when the size budget is reached; `brief get --offset BYTES`
pages the original body through the same reader seat.

## Run the five-worker demo

Run `malak recipe demo claude "GOAL"` or `malak recipe demo codex "GOAL"`.
Use an owner terminal without a held Malak seat. Before creating anything,
the demo lists its private board and five worker names and asks you to type
`start demo`. Non-interactive input, a declined confirmation, and callers
holding a lead or sub seat are refused. This one confirmation authorises five
single-use ordinary worker registration permits and an owner reader seat,
bound to this run and session. The reader has GET on linked raw messages and
READ on calls, questions, briefs and rail; it cannot send, acknowledge or create.

Each run starts a fresh board and prints a mailbox command for a second
terminal. The lead divides the goal into five short tasks. The host enrols and
starts separate workers without briefs, then gives their IDs to the lead.
The lead posts the tasks with its own seat, answers questions and collects
reports. The command shows startup progress, then prints the lead's
summary, the success and delivery counts, and the lead's and demo's exit
statuses. A worker counts as successful when its command succeeds and its
report is delivered. Before sending, the launcher records
the sender ID, message ID and exit status in a host-private directory.
The host uses its owner reader seat to verify each delivery by its exact receipt
on the board, including reports the lead has already acknowledged. If a report is
missing after the worker launchers finish, the host stops a lead that is
still waiting.
When the lead exits before the workers finish, the host gives launchers a
brief chance to finish reporting, then stops the remaining workers and
counts them as failed. The command returns a nonzero lead exit status, or
status 3 for a timed-out run or unsuccessful workers. Press Ctrl-C any time
to stop the run and exit 130. SIGTERM exits 143.

The lead and workers share a five-minute deadline. Pass `--timeout SECONDS`
after the goal to allow more time. The demo stops and removes its board,
state and seats when it finishes, fails, is interrupted or times out.
The next run removes stopped boards left behind by a crash if they carry
the demo marker. Board selectors `--board` and `--config` are refused.

Pass `--keep` to leave the board running and retain its logs and
`outcome.txt`. The demo prints their paths, the board stop command, and
`malak recipe demo --remove NAME` to remove the board after stopping it.
Kept boards are excluded from automatic crash cleanup. Press `q` to close a
terminal mailbox or Ctrl-C to stop a redirected feed.
Explicit removal names the board and folder and requires the owner to type
the board name at a terminal. A held lead or sub seat cannot remove it.

The recipe also accepts `--sandbox on|off` and `--yes` after the goal.
`--sandbox on` is the default and keeps each CLI’s own protections.
`--sandbox off` prints a warning and gives the lead and workers full
access as your user. Codex prints the four Malak hook commands and asks
once whether to trust them for the demo. Pass `--yes` to give that
approval without a prompt. It does not skip the owner confirmation.
Codex receives trust for the four exact hooks
in the worker invocations. The demo saves no trust decision.

The lead publishes the five briefs in a private demo workspace. The host
runs the five fixed `malak recipe worker-start` commands without `--brief`;
an owner-confirmed supervisor cannot post tasks using the lead's key.
The host publishes enrolled IDs in `workers.json`. The lead sends each task
and saves its JSON receipt in `task-N.receipt.json`. The host verifies those
exact proven lead tasks through its reader seat, and saves them with the
ordinary caller launch records in `receipts.json`. These receipts show who
posted each task and who started each worker. The reader is revoked at the
end of the run. `--keep` retains these files alongside `outcome.txt`.
The host normally uses the launcher's authenticated `report_receipt`. The
lead also keeps the report links it observes in `report-receipts.json`, covering
a launcher stopped after SEND but before it saved its receipt. Each saved link
must match a proven report from the expected worker and message ID; a failed
check is shown as unverified and does not count as delivered. The host never
scans the lead channel. Run permits close before any board files are removed.
The worker launchers extract their support files into a host-private
directory outside the agents' writable workspace. The tools use their
workspace scratch directory. In Codex, a lead shell command runs
inside its sandbox, where a second signed-in Codex process can be unable
to access its credential store or initialize its runtime. The host starts
the workers outside that inherited sandbox.
The Codex CLI still sandboxes the tools inside each worker session.
With `--sandbox on`, the demo grants tool commands access to the board’s
Unix sockets and keeps external network access restricted in the tool sandbox.

## How the recipe dispatcher runs

`malak recipe` lists the built-in recipes with a description on a terminal.
Redirected output contains one recipe name per line. Listing and starting a
recipe require no board. A recipe's board operations use the usual access
rules, and the recipe runs with the caller's authority. An unknown recipe name
returns 2 and lists the available names.

The binary includes the recipes and support files, including after
`cargo install`. For a launch, the dispatcher first tries the system
temporary directory, which uses `TMPDIR` when set. It then tries the caller's
home directory if needed. Each candidate must be writable, and every directory
from the root through the resolved candidate must belong to the caller or
root. The dispatcher checks mode bits and ACLs for rights that would let other
accounts change those directories, their permissions or their ownership.
This check rejects a shared mode-`1777` directory. If neither candidate
qualifies, the command reports that it could not find a trusted writable
temporary base. Set `TMPDIR` to a writable directory with trusted ancestry
to choose another base.

The dispatcher atomically creates a directory with an unpredictable name
and mode `0700`. Before extracting anything, it opens that directory and
verifies caller ownership, mode `0700` and an effective ACL that excludes
other accounts, including rules inherited at creation. It checks the
directory that holds the extracted files and opens the files relative to
that directory. The interpreter opens the script
through the verified extraction path. Recipes use their declared interpreter
(POSIX `sh` or Python 3) and resolve shipped helpers beside the script. Shipped
recipe code and injected worker hooks use the absolute Malak executable
path recorded at dispatch.

The recipe inherits the caller's working directory and standard streams.
Malak's CLI exit codes apply to failures before the script starts. After
it starts, the dispatcher returns the recipe's own status unchanged. If
the dispatcher survives to reap a script killed by signal N, it returns
128 plus N. The dispatcher removes the extraction directory on normal
return. Abrupt termination can leave it behind. The bundle holds shipped
files and working copies. Enrolment writes credentials separately.

## Add Malak to a project's agent instructions

```sh
malak recipe agents-md --board team --dir path/to/project
```

The recipe puts the managed Malak block at the top of `AGENTS.md` and
`CLAUDE.md`, creating either file when needed. The block names
`malak mailbox --plain --for lead --next` as the lead's background watcher.
The recipe updates an existing block in place between the `malak:begin` and
`malak:end` comments. Repeating the command with the same board and seat
leaves both files as they are.

Run `malak recipe agents-md --remove --dir path/to/project` to remove the
block and restore the original contents. If the recipe created an instruction
file and the block was its only content, removal deletes the file.

Use `--config PATH` to select a file directly. The block uses the board's
resolved name. With `MALAK_SEAT` alone, it uses the seat's local socket
directory for the label and writes the caller's inbox address. An explicit
board selection with `MALAK_SEAT` must point to the same socket directory.
With neither selector nor seat, the recipe uses Malak's default config
location. Omit `--dir` to write in the current directory.

## Start a board as the lead

Put `malak` and Python 3.11 or later on your PATH. `malak recipe lead-up team`
opens the named board. It creates `~/.malak/team/board.toml` for a new name.
Use the project folder name unless the owner gives you another name. Reuse it
on takeover. `malak recipe lead-up --config /path/to/board.toml` selects a file
directly. With no arguments, the recipe uses Malak's default config location.
Run `malak board start --detach` to create the default config if needed.
See how to ask your agent in the [quickstart](QUICKSTART.md).

For a roster's top board, the owner uses `top add` and `top switch` to seat or
replace its top lead. `lead-up` refuses activation and takeover there; an
already matching bound top-lead session may rerun it.

Run `malak recipe NAME help` or `malak recipe NAME --help` for a recipe's
arguments. Board-aware commands and recipes accept `--board NAME` or
`--config PATH`. Use one selector. The board name is `[board].name` when set,
otherwise the config folder name, with `default` for the default config. Malak
looks in the board list, under `~/.malak/*/board.toml`, and at the default
config. A board ID is its pinned handshake public key as 64 lowercase hex
digits. `--board` also accepts a full ID or a unique prefix of at least
eight digits. Unknown or ambiguous selectors are refused; ambiguity errors
include the matching IDs. Pass a question,
answer, or order body through standard input. Recipe usage errors return status 2.
`worker-start` and `wrapper` return the wrapped command's exit status after
a successful setup, and `demo` returns an early lead failure's status.

```sh
eval "$(malak recipe lead-up team)"
```

The recipe starts or reuses the board, sends a note as the lead on
`selftest/lead`, then reads and acknowledges the note there. It confirms the board is ready
and shows the lead's watcher on stderr after the round trip. It writes the shell export to
stdout. When checking the return status in a script, capture the export
first with `setup=$(malak recipe lead-up team) && eval "$setup"`. Unset any
inherited `MALAK_SEAT` before setting up as lead. If the agent gets a fresh
shell each time, set `MALAK_SEAT` to the printed path per command. With it
unset, `malak --board NAME` uses the lead seat when you own the board.
Pass `--board NAME` on every board command, including the lead watcher.
Without the watcher, reports, questions and syncs from your workers, sub-agents and other lead agents will go unseen.

`malak board list` shows every known local board with its status, active
participant count (including the lead), the lead's unacknowledged message
count, and any build mismatch. Add `--json` for an array of board records.
Counts are unavailable when the owner status cannot be read, including for
stopped boards. `malak recipe lead-up --list` still lists active participant
names alongside the status and lead waiting count.

An agent with a shell can wait in its own inbox with
`malak read --agent --wait 60 to/<id>`. An agent with hook support can
use the hooks below.

As the lead, run `malak --board NAME mailbox --plain --for lead --next` in
the background. It exits after showing new waiting lead mail, a new message
from another participant on `lead`, `questions`, or `orders`, or a due reminder.
It remembers shown messages across runs and repeats unacknowledged lead mail
at most once an hour. Handle what it prints, acknowledge lead messages, and run
it again. Review open owner questions with `malak --board NAME mailbox --questions`
and read orders in force with `malak --board NAME mailbox --orders`.
Add `--timeout SECONDS` to end a quiet wait with `No events.`
The watcher flags unacknowledged lead messages in worker inboxes after
15 minutes and every hour thereafter until the worker acknowledges them or
is revoked, but only while the worker has been quiet: any send, read or
acknowledgement by the worker on any channel within the last 15 minutes holds
the reminder back until the worker has been quiet for 15 minutes. The first
word after the timestamp is `stuck`. A watcher sees the worker's reads and
acknowledgements from the moment it starts, and its sends from the retained
messages.

To stay awake inside the host's own loop, run
`malak --board NAME mailbox --plain --for lead --next --timeout 60` once per
tick, handle what it prints, acknowledge lead messages and go idle. In Claude
Code use `/loop` (dynamic) with a tick of two to five minutes. In the Codex App
use an automation that runs the same command. The reminder counts a lead whose
last tick started or ended within ten minutes as watching.

For a continuous terminal stream, run
`malak --board NAME mailbox --plain --for lead`. That watcher prints
already-stuck blocks for active workers at startup and a final `revoked`
block for each stuck message when its worker is revoked.
Use `malak mailbox --waiting` to see which workers have unacknowledged messages
from the lead. Add `--json` for scripts or `--for NAME` for one worker.
Revoked inboxes drop out of this list and their messages stay in history.
Enrolment reserves `lead` and `stuck`. The command names `ack`, `board`,
`channel`, `enrol`, `get`, `grant`, `help`, `hook`, `mailbox`, `read`,
`recipe`, `recover`, `rekey`, `revoke`, `send`, `tail`, `trim`, and
`uninstall` are reserved. Malak refuses to enrol participants under these
names, create channels with these names, or send messages to them.
Existing channels with these names can still be read. To read a legacy
channel named `help`, use `malak read -- help`.

`lead-up` refuses while another session still holds the lead: the claim is bound
to a running session, or an unbound lead has an open connection. The refusal
names the holding session (pid, program, folder) and when it was claimed. Add
`--takeover` to take over on purpose; the claim history then shows a new
`issued` event for your session. A claim whose session has ended, or a re-run
from the holding session, goes ahead as before.

To take over, run the same setup, then run `malak read lead` to see unacknowledged
messages first. Review `questions`, orders in force, `malak mailbox --waiting`,
and active work with `malak mailbox --trace ID`. Acknowledge each lead message
after handling it. Keep one lead chat at a time.

An acknowledgement means handled. For notices and reports, which need no work,
`malak read --ack CHANNEL` reads and acknowledges exactly the messages it
printed in one command. For tasks, run plain `malak read CHANNEL`, do the work,
then acknowledge with `malak ack --creation CREATION CHANNEL POSITION`. A task
acknowledged on reading is not shown again if the agent crashes mid-work.

## Run boards in layers

The owner activates each child board separately and assigns its lead. A sub on
one board does tasks there; its parent seat does not authorise it to start,
take over or inspect a child lead.

The `lead-up NAME --parent PARENT` parser, including `--id` and `--seat`,
remains for compatibility. Calling it with a parent sub Seat refuses before
creating child state, changing a running child or sending its participant list
to the parent. It does not bootstrap another lead. Existing `[board] parent`
settings still describe the hierarchy for board-tree views; the owner sets that
relationship during separate board setup.

Run `malak recipe lead-up --tree` to see the board hierarchy under
`~/.malak/*/board.toml`. Each row shows the board's status, its active
participant count including the lead, and the messages waiting in
`lead`. Stopped boards show both counts as unavailable. A missing parent
puts the board at the top level with a warning. A cycle is marked and
each board in it appears once.

### The owner's mailbox

Run `env -u MALAK_SEAT malak mailbox` in a terminal to watch local boards
as their owner. The opening view shows Calls at their effective delivery:
red ticks and orange listed items. Press `d` for the blue digest, `2` for
Pulse, `3` for Briefs, `4` for Rail or `5` for Orders. Calls also keeps a Pulse summary in
view. Global call and pulse counts stay visible while you select a board,
read a linked message or open a trace. `NO_COLOR=1` keeps the text labels
without colour.

With two or more boards, **All boards** combines their details. Tab focuses
the board list; Enter or Right expands a board's participants and archive,
and Left closes it. Up and Down move the selection. Enter opens a card's
qualified message link; `o` accepts an exact JSON
`[board ID, channel, creation, position]` link. A unique board name is also
accepted. Esc returns, `?` shows help,
and `q` quits. Raw agent traffic appears only when you open a link. Trace
views list matching Calls, Questions, Briefs and Rail entries.

An explicit `--board` or `--config` selects one board and creates no owner
reader elsewhere. Its header warns that other boards' calls are not shown.
Boards with the same name both remain visible, with the first eight ID
digits beside each label. Calls, Pulse and facts use full IDs internally.
Existing stored links keep their bytes: unique names resolve to IDs for
projection, while ambiguous name-only links show the matching IDs and
contribute no guessed authority. Use the suffix to select a board:

```sh
printf 'Board ID suffix shown beside the name: '
IFS= read -r board_id
env -u MALAK_SEAT malak --board "$board_id" mailbox
```
Use `malak mailbox` without a selector for the combined view. For example:

```sh
env -u MALAK_SEAT malak --board review mailbox
env -u MALAK_SEAT malak mailbox
```

`--plain` streams Calls and Pulse for the selected/default board. Owner
`--questions` uses the same read-only reader. The Orders tab shows the owner's
directions and linked task counts. Open their qualified links for originals;
an agent with its own seat can still use `--orders`.
Watching boards in other zones requires the milestone 3 export.

Each owner viewer has its own per-board identity, bound to its exact PID
and process start time. It has GET on message links and READ only on
`calls`, `questions`, `briefs`, `rail` and `orders`; it cannot send, acknowledge or
create a channel. It never opens the lead's or another agent's seat.
An inherited `MALAK_SEAT` keeps the separate agent view and reads only
through that agent's own matching seat.

### Owner mailbox settings

These optional settings live in the selected board's config. Their defaults
allow four simultaneous owner viewers per board:

```toml
[board.mailbox]
reader_name_prefix = "owner-reader"
reader_slots = 4
```

Names are the prefix followed by `-1` through `-4`. The prefix and each full
name must be at most 24 lowercase ASCII letters, digits or hyphens, start
with a letter, and have neither double nor trailing hyphens. `reader_slots`
must be positive. For example, after stopping an example board, append both
settings and reopen it:

```sh
malak --board review board stop
cat >> "${MALAK_BOARD_HOME:-$HOME/.malak}/review/board.toml" <<'EOF'

[board.mailbox]
reader_name_prefix = "review-reader"
reader_slots = 2
EOF
malak --board review board start --detach
env -u MALAK_SEAT malak --board review mailbox
```

The board state stores private reader records and seats under
`mailbox/readers/`. Files are mode 0600 and directories mode 0700. Each slot
has an exclusive OS lock. A free recorded slot is rekeyed by its saved ID;
an occupied or unrecorded identity is never adopted. Closing a viewer
releases its own claim. A crash frees its lock so the next viewer can reuse
the same ID. Changing the prefix affects newly created slots; it does not
rename recorded ones. Do not delete live reader records.

When all slots are held, close another mailbox or increase `reader_slots`.
A refused reader claim stops retrying and gives one reason; reopen the
mailbox after correcting it. No claim-backoff settings are needed because
the owner mailbox never attempts another participant's claim.

### Private board inventories

`MALAK_BOARD_HOME` overrides the board inventory and discovery directory;
its default is `~/.malak`. The value must be an absolute path without `..`
components. Board starts write `boards.jsonl` there. The mailbox, board
list, name resolution, named-board creation, `board stop --all` and board
cleanup use the same directory. With an override, the ordinary default
config is included automatically only when it is inside that root.
Explicitly registered config paths may be outside it. Explicit `--config`
commands still select their given board.

Tests can keep their inventory separate while native agent clients retain
their normal `HOME` for sign-in. Pass the override to every subprocess,
including the agent and any commands it launches. The override does not
change `HOME`, `XDG_CONFIG_HOME`, or an explicitly selected config.

```sh
private=$(mktemp -d "$HOME/malak-private.XXXXXX")
export MALAK_BOARD_HOME="$private"
cat > "$private/board.toml" <<EOF
[board]
name = "claim-private"
state = "$private/state"
socket_folder = "$private/sockets"
EOF
malak --config "$private/board.toml" board start --detach
malak board list --json
malak --board claim-private board stop
```

Use a separate shell without this override to view the shared boards. The
private board never enters that shell's inventory. Rust fixtures can use
`malak_testkit::unix_socket::isolate_board_inventory` to set the override
from their private test home.

### The agent's mailbox

With the agent's own `MALAK_SEAT`, the full view opens with a boxed
board-wide summary and keeps keyboard
shortcuts in a footer below the double rule. The plain stream opens
with a text summary of the same channels.
Inbox counts follow each recipient's last acknowledgement. The summary skips
revoked recipients. In the live view, the inbox total counts the worker inbox
rows in **Waiting for acknowledgement**. The plain stream counts the messages
and shows the first few inboxes with messages waiting.

```text
lead 0 waiting
questions 2 open (1 for the owner)
orders 1 in force
inboxes 3 waiting (researcher, reviewer)
relay none
```

The single-board view pins open owner questions below the summary. The
Questions tab puts owner questions before agents' questions, as in
`malak mailbox --questions`. The mouse wheel moves the selection like the
arrow keys. Native text selection may require your terminal's mouse bypass
key. Press `c` to copy the selected reply address. The participant list puts the lead first, then
sorts participants by their most recent activity. Owner actions do not change
that order. Revoked participants stay visible without a waiting count. Participants with no recorded
activity stay visible at the end. A participant that was
given a task and has been silent for 10 minutes or more shows `quiet 25m`
in place of its connection state; an agent stuck in retries sends nothing,
so silence is the only sign.

Activity shows messages, refused and rate-limited calls, and owner actions.
The message header uses `@name` for participants. Each message starts as
`waiting` and updates in place when it is read or acknowledged. Waiting
and read statuses are yellow, acknowledged is green, and revoked is red.
Set `NO_COLOR` to display the status labels without colour. The status includes
an age when the mailbox saw the event live. Hook self-test messages stay out
of Activity.

Message previews open by default. Tab to Activity and press `e` to collapse
or reopen them. Press Enter to read the selected message's full body, use
Up and Down to scroll, then press Enter or Esc to return to the preview.
Press `t` on a message with a trace to open the conversation, `y` to copy
the full trace ID, or Esc to return from the trace to the selected message.
When the board stops, the header shows the stop time and the view stays open
until you quit.

The roster labels each participant's inbox by name. Use
`malak board status --json` for exact channel addresses and
`malak board status CHANNEL` for the details of one channel.

## Adopt a running agent

```sh
malak --board team recipe adopt researcher
malak --board team recipe adopt researcher --session "$agent_pid"
```

From the board owner's account, choose a running Claude Code or Codex session
by its PID, program, working folder and start time. Use `--session PID` if
you already have the PID or are running without a terminal. Each adopted
worker gets its own inbox and the usual worker grants. Repeat `--grant
PATTERN:ACTIONS` to add rules to those grants.

Paste the printed instructions into the chosen agent chat. They give the
seat path and commands to read and acknowledge the inbox, report to `lead`
and wait for new mail. `malak mailbox --for researcher --next` shows one
message in the adopted worker's own inbox. Acknowledge it after handling it.
The lead can send the first task once the board reports that the agent
attached. [Malak message hooks](#agent-tool-hooks) can deliver
inbox messages after restart when configured for the new session and its
re-issued seat.

After a restart, run `malak --board team recipe adopt researcher` again and
choose the new session once the previous claim is ended or released. Paste
the new instructions. The recipe uses explicit `REISSUE`: the worker keeps its
ID and inbox, and receives the usual worker grants plus only the `--grant`
rules in this request. Old extra rules are removed. Fresh `enrol` refuses an
ended or released name and names `malak reissue` as the explicit operation.
`malak recipe workers researcher` and the
mailbox label the worker `adopted (no launcher)` and show its claim history.
When a session has ended, `recipe workers` adds a `Re-issue` line with the
command for that worker (`recipe adopt NAME` for an adopted one,
`recipe worker-start NAME --again` for a launched one). The board's own notice
names no command, so the hook and `read --agent` views of that notice add a
`Re-issue` line with both forms, and `recipe lead-up` for the lead.

`recipe workers` shows each name's active enrolment: its newest one that is not
revoked. After a relaunch the older enrolments stay hidden unless you add
`--all`, which lists them after the active one. The JSON output lists every
enrolment, active first, and each record has an `active` flag.

## Enrol and launch a worker

Run enrolment recipes as that board's bound lead. An inherited Seat or a bound
participant session determines the caller: a lead may start its own subs, while
a sub or another board's lead is refused, including at a terminal. An unseated
owner may confirm by typing the board name at an interactive terminal. Piped
confirmation is refused. Owner starts with `--brief` are refused before enrolment;
the board's lead must post its task with its own Seat.

Each successful start and refusal records the native caller PID/start time,
participant/home board when held, working folder and command. Use
`malak recipe workers --who NAME --json` to inspect the caller and attempts.
The first accepted-claim notice and the lead's `started` rail event include the
caller from the owner-only local launch record. That provenance has the local
owner's trust; it does not change the message body or the board's wire authority.

`worker-start` and `queue` refuse when no lead watcher is running on that board. Scripts and tests can pass `--no-watcher`.

```sh
malak recipe worker-start researcher --board team --brief brief.md --detach \
  -- codex exec 'Use the assignment from Malak.'
```

Run `malak recipe worker-start` from the owner account with the board running. Omit
`--board` to use Malak's default config. The recipe prints the worker's
private seat path and canonical `to/<id>` inbox. It enrols the worker
through the owner door and writes the seat to a private worker directory
under the board's state directory, outside the extraction bundle. Enrolment
grants permission to report to `lead`. The recipe also grants permission to
send to `relay/*` and to read, get, and acknowledge messages in its own inbox.
It creates `relay/<name>` if the
channel does not already exist. `--brief FILE` posts a task to the worker's
inbox before launching the command. Claude Code and Codex hooks deliver it
at session start. The command's prompt need not repeat the brief. The task starts
with `Your inbox: to/<id>`, followed by the contents of the brief. The
recipe uses the default lead seat in the configured state directory.

The command and each resume run get the worker's `MALAK_SEAT`,
`MALAK_PARTICIPANT_ID`, `MALAK_HOOK_INBOX`, and `MALAK_HOOK_STATE`.
The dispatcher allocates a distinct, absolute hook-state path for each worker
invocation. It uses the same temporary base checks and atomic `0700`
creation as recipe extraction. Hook state is writable by the worker, sits
outside the extraction bundle and is removed separately on normal return.
A launcher that uses another OS account makes that path writable, exposes
only the intended worker's seat and makes the recorded Malak executable
available at its absolute path inside that account's execution environment.
The launcher arranges cleanup with authority to remove the worker's state.
When the executable is `claude` or `codex`, the recipe also passes the
four native handlers as launch arguments for that invocation. It sets
`MALAK_RECIPE_NATIVE_ONLY=1` in the worker environment and puts
`MALAK_RECIPE_NATIVE_HOOK=1` on each injected command. Unmarked handlers
that invoke the same Malak return before acknowledgement, delivery or any
hook-state change. Settings and approvals supplied by the recipe apply only to
that invocation. The tool applies its own trust policy.

The recipe runs `malak hook --check` with the worker's environment and the
selected tool's hook format before starting the tool. The probe checks
delivery where it runs. On failure the recipe leaves the tool unstarted,
returns 3 and prints the check failure on inherited stderr. It gives a worker
stderr path for that failure only if the file contains the check error.
Other commands receive the worker environment and a diagnostic about native
hooks.
With Codex, [review the four hooks](QUICKSTART.md#review-the-codex-hooks)
before the first standalone run. The demo handles its own permission prompt.
The recipe sends each run's final stdout to `lead` under the worker's identity
through [report.sh](../crates/malak/recipes/report.sh). With stdout, the body
starts with `Worker exit status: N` and a blank line, followed by the output.
If stdout is empty, the report gives the exit status. When a bound worker
leaves messages in its `to/ID` inbox unread or unacknowledged, the first line
also says how many, with their senders and positions, for example
`Worker exit status: 0, 1 unread (lead #3)`; `recipe workers NAME` shows the
same after exit. An `--unbound` worker's report is unchanged. The recipe keeps stderr in
the worker's private results directory under the board state folder and
prints its path if the command exits with an error. If the board connection
drops or the board is restarting, the launcher retries with backoff for up to
60 seconds using the same report ID and logs each retry. The board records the
report once. An explicit refusal or one confirmed by the owner ends reporting
immediately. Without `--resume`,
the recipe returns the command's exit status once the report is sent. A
command terminated by signal N returns 128+N when the launcher survives
to collect it. If reporting fails, the recipe returns the worker's
nonzero exit code or the reporting error's code when the worker succeeded.
When a command starts and exits, the owner retains its seat and can
retire it with `malak revoke NAME` or `malak revoke ID`.
If setup, the hook check or starting the command fails, the recipe first
attempts any failure report it can send. It then revokes the newly issued
enrolment through the owner door and removes the seat file. If it
cannot confirm revocation, it still attempts to remove the file. It
identifies the affected worker or seat in cleanup diagnostics. The
worker's private logs remain available.

Use `--again` to retire the previous enrolment and launch the same name with
a new ID, seat and inbox. The recipe refuses while a launcher for that
name is running, including with `--detach` or `--resume`, and prints the
recorded launcher PID. It reposts the retained brief to the new inbox.
Use `--brief FILE` to replace the brief or provide it if the old inbox was
trimmed. The name needs a prior enrolment.

Pass `--unbound` with `--resume` so later processes can use the same seat. Keep the launcher running. After the
command exits and reports, the recipe waits for a pending task from the
proven lead, then runs the supplied shell command with the same seat.
Each task position can trigger one resume during that invocation. The
initial brief goes to the initial run. The worker reads and acknowledges
its own tasks through Malak.

### Run a worker in the background

`--detach` returns when the command starts. The launcher keeps running in a
separate process group and posts the same final report to `lead`. The launch
output names the worker and inbox and prints commands to follow stdout and
stderr, wait for the report, revoke access with `malak revoke ID`, and send
`SIGTERM` to the process group. To stop and retire the worker, run both the
printed stop and revoke commands. A revoked worker loses permission to post
its report.

An unbound detached launcher saves its authenticated worker SEND receipt.
`await`, queue handoff and rail publication fetch and verify the original as
the actual bound lead. A board outage leaves receipt verification pending;
queue deadlines still use the original server timestamp. See the private
[launch completion fields](CALLER-POLICY.md#launch-completion-records).

### Check worker status

For a session-bound seat, `malak recipe workers NAME` shows the current
session, its state and the 64 newest claim events. A refusal records the time
and the process that presented the seat. A worker can receive commands
through its seat after the launcher binds its session. After the session
ends, `worker-start NAME --again` launches a fresh enrolment.


```sh
malak recipe workers researcher --board team
malak recipe workers --board team --json
```

The recipe uses the launcher's claim for `running` or `exited`. It shows the
launcher PID, agent child PID, start time, recorded exit code, inbox and
whether the enrolment is active or revoked. Leave out `NAME` to list all stock
worker enrolments on the board. A name can have several rows after a rerun.
The start time in JSON is in milliseconds since the Unix epoch. Older
records may lack PID and start-time data. If a launcher stopped before
recording the agent's exit, the exit code is unavailable. The mailbox shows
`running` or `exited` beside workers in its participant list.

Use `malak revoke NAME` when exactly one active participant has that name.
An exact ID is also accepted. If a name has several active matches, the
command prints their IDs so you can choose which access to revoke.

### Wait for the final report

```sh
malak recipe await researcher --board team --timeout 5m
```

Run from the board owner's account. The recipe binds the worker's active
enrolment and verifies the initial command's exact final report on `lead`.
It prints the report and returns the worker's exit status. If the launcher
never posts a verifiable report, the recipe exits nonzero. The default
timeout is 30 minutes. Pass positive whole seconds or an `s`, `m` or `h` suffix.
Waiting leaves the lead's acknowledgement position in place, and you can
retrieve a completed report for as long as the board retains it.

## Queue a worker behind a predecessor

Start the predecessor with `worker-start`, or queue it behind another lane.
Once its recipe announces readiness or waiting, give the next lane its brief.

```sh
malak recipe queue reviewer --after researcher --board team --brief review.md \
  --wait 900 -- some-agent 'Read your Malak inbox'
```

Run from the board owner account with the lead seat. The queue immediately
enrols `reviewer` and posts the brief. Keep the foreground command running.
It forwards the predecessor's verified successful final report through the
lead, then starts the queued command with its original inbox. The forwarded
note and original brief are both available to the worker. Progress reports
leave the queue waiting. A board restart can preserve a live queue if its
records survive. Two queues can name the same predecessor, and a waiting lane
can be the predecessor for the next lane in a chain.

The wait defaults to 30 minutes on the board clock. The stored report timestamp
controls the cutoff. The board assigns it when preparing the record, so a send
stamped on time may finish storing after the cutoff. Clock adjustments change
the effective wait by the same amount. Expiry posts a note on `lead` and
keeps the queued enrolment. The lead can check on the predecessor and decide
whether to forward that note with context, re-queue or start the prepared lane.

```sh
malak recipe queue reviewer --after researcher --board team --prepared \
  -- some-agent 'Read your Malak inbox'
malak recipe worker-start reviewer --board team --prepared \
  -- some-agent 'Read your Malak inbox'
```

Both prepared commands use the original brief and seat. Re-queue waits for
the same predecessor enrolment. Its verified final report remains usable after
the predecessor is revoked. Ctrl-C cancels before handoff. The owner can also
cancel by revoking the queued enrolment. A predecessor that stops without its
final report, fails or is revoked before reporting ends the wait with a report
on `lead`.

## Relay a message between workers

An agent can send any message for another agent through the lead.
Send it to `relay/<target name>`. The lead reads the relay channel and
forwards the message to the recipient's canonical inbox.

```sh
# Worker
malak send --kind note relay/researcher - < message.txt

# Lead, with the board's lead seat
malak read relay/researcher
malak recipe forward --board team relay/researcher 1
malak ack relay/researcher 1
```

`malak recipe forward CHANNEL POSITION [TARGET]` sends a note from the lead that names
the original sender and links to the original with
`--reply-to CHANNEL CREATION POSITION`. The
recipient must be enrolled. The default target comes from `relay/<name>`.
For other channels, supply the enrolled name, as in
`malak recipe forward lead 42 writer`. Use `malak recipe forward --board team ...` for a named board
or `malak recipe forward --config /path/to/board.toml ...` for another config.
The recipe checks a supplied seat against the selected board before
sending. If `MALAK_SEAT` is unset, it uses the board's default lead
seat. Acknowledge the original
once forwarding succeeds.

Relay traffic uses its own channels and leaves the number of messages
waiting in `lead` unchanged. To give each relay channel its own cap on
messages waiting for the lead, enable inbox limits and add a relay
override to the board config.

```toml
[board.inbox_limits]
enabled = true

[[board.inbox_limits.inbox]]
pattern = "relay/*"
max_messages = 20
```

## Answer a question

Use the question's position from `malak read` or the watcher.
With a position alone, `malak recipe answer` prefers an open question at that
position on `questions`, then looks on `lead`. The receipt names the channel
answered. Pass `CHANNEL POSITION` to choose the channel explicitly. The recipe
looks up the current creation and sends a linked note. Pass the reply body
from standard input. An empty reply is refused, including with `--under-order`.
For a direct `malak send`, pass the text as an argument or use `-` for standard input.
The full form lets you choose the destination and give
the source channel and creation.

```sh
malak recipe answer 42 < answer.txt
malak recipe answer lead 42 < answer.txt
malak recipe answer "to/${id}" lead "$creation" "$position" < answer.txt
```

An answer is a note by default. Use `--task` when the answer assigns work.
The answer keeps the same reply address and inherits the original message's trace.

```sh
malak recipe answer --task questions 3 < follow-up.txt
```

## Ask a question that needs a person

Every board has a `questions` channel. `malak recipe lead-up` creates it when it is
missing, and `malak recipe worker-start` grants each worker `questions:send`. A worker
posts a question with `malak recipe ask`. The question comes from standard input, and the
flags say what it blocks, the options and the recommendation. The command needs
`malak` and a POSIX shell. `malak recipe ask` refuses empty input or missing flags.
`--to lead|owner|both` says who the question is for. It defaults to `lead` for a
worker and `owner` for the lead. The question records it on a `For:` line, and
`malak mailbox --questions` lists questions for the owner or both under "For the
owner" and gives each question an `audience` in `--json`. A question with no
`For:` line is an older one, for the owner.
Send one question per message. If the
body has more than one line ending in `?`, send each question with its own
`malak recipe ask`.

```sh
# Worker, with its own seat
malak recipe ask --blocks "the migration" --option "run it now" --option "wait for review" \
    --recommend "wait for review" <<'EOF'
Should the migration run before the review is done?
EOF
```

`ask` prints the posted question's position. With the standard worker grant,
`malak mailbox` and `malak mailbox --plain` direct you to your own inbox for
answers. A question you post while the mailbox is open appears in Activity
with its position. Read the lead's reply with `malak read to/<your-id>`.

```sh
# Lead: list open questions, oldest first within each group
malak mailbox --questions
For the owner
  Position  Asked      From  Question
  #4        5 min ago  lead  May we publish the release after review?
Open questions
┌────────────────────────────────────────────────────────┐
│ #3 · alice · 42 min ago                                │
│ Should the migration run before the review is done?    │
└────────────────────────────────────────────────────────┘

# Answer position 3. The note goes to the asker's inbox and names the question.
malak recipe answer questions 3 < answer.txt
```

A message the lead posts to `questions` without a `reply_to` is a question
for the owner. When the owner answers in chat, the lead starts the reply with
`Owner, in chat at HH:MM: "…"`. The `malak recipe answer questions POSITION` recipe posts
the reply on `questions`. An owner question closes when a lead reply on that
channel names the earlier question.

`malak recipe answer questions POSITION` records who decided. An ordinary
answer inside an organisation says `Decided by: lead`; top and owner decisions
use the validated source link described under [Calls](#calls). Without a top
lead, the lead records the owner's words with
`Decided by: owner, recorded by lead, no top lead`. Answers to the lead and
answers under an order say `Decided by: lead`.

A question from an agent stays on the list until the lead sends a reply that
names it. Each reply answers one question. `malak mailbox --questions --json` returns
a JSON list with `kind` set to `owner` or `agent` for each question. The list
is worked out from the stored messages, so it survives a restart. A manager
can send a question on to its parent board instead of answering it:

```sh
# Manager: MALAK_SEAT is the manager's seat on the parent board
malak recipe forward --board review questions 3
```

`malak recipe forward questions POSITION` sends the question as the manager's own message
to the `questions` channel of the board named by `parent` in the config. The
original stays open on the manager's board until the manager answers it with
`malak recipe answer questions POSITION`.

## Give standing orders

An order is a note with an audience and an end. It never creates a task or
means work is done. The owner orders the chief of staff or leads; the chief
orders leads; a lead orders its own subs. Each reading client checks the
proven sender, board identity and audience before calling a note an order.

`recipe order --to AUDIENCE` accepts `below` (the default), `top-lead`, `leads`,
`leads:ID,ID`, `subs` or `subs:ID,ID`, as allowed by the sender's level. Named
leads use board IDs; named subs use participant IDs. The receipt says when an
order reaches nobody. An owner order uses the private owner participant on the
top board, after shared caller policy checks an interactive, unseated owner.
A seated caller cannot open that credential.

```sh
# A lead gives a direction to its subs; the body comes from standard input.
malak recipe order --to subs --for 12h < direction.txt
malak orders
malak orders --all
```

`--until` takes an RFC 3339 UTC time in the future. `--for` takes a positive
whole number and `m`, `h` or `d` (`30m`, `12h`, `2d`). Give one or the other.
The default comes from the board configuration:

```toml
[board.orders]
default_hours = 8
```

A new order carries `x-order-audience` and `x-order-until`. A restatement adds
`x-order-parent`. These client conventions leave core verbs and wire formats
unchanged. Existing proven local lead notes without these headers remain
legacy orders, with their original `Until:` line or default expiry.

Orders appear in the lead's watcher and MCP inbox, including a reminder of
orders in force at session start. Subs read their own lead's orders. The
owner's mailbox shows the orders the owner gave and their task counts.
`read --ack orders` means seen. A top-board reader never sends ACK: a lead's
seen state for top-board orders stays in its own watcher state.

An order reference is a local position on the selected board or
`BOARD:CREATION:POSITION`. Use the qualified form for an order on the top
board. A lead creates work or restates a direction with checked links:

```sh
malak recipe task --under-order "$ORDER" to/reviewer - < task.txt
malak recipe order --under "$ORDER" --to subs < restatement.txt
malak recipe answer --under-order "$ORDER" questions 3 < answer.txt
malak trace --order "$ORDER"
malak trace "$TRACE" --json
```

`recipe task` is for leads and the chief of staff. Subs apply orders to their
assigned work and ask their lead about new work. MCP `delegate` accepts the
same reference in its `order` field. The task retains its ordinary trace and
adds `x-order`; raw unverified headers do not establish authority. A lead may
also link a task under its own order when the recipient is in its audience.
A restatement's parent authority must check as well. A sub verifies its own
lead's local authority; a parent beyond its grant is named in trace as
`not visible from this seat`. The lead, chief and owner check the full chain
through their own readers.

Checked task recipes and MCP delegation with an order publish an address-only
rail note. The owner's row, orders list and trace follow these published links;
they never scan agent inboxes. Hand-created tasks without that publication are
not counted in the owner's row. Publication declares no work lifecycle event.
If publication fails after the task was stored, the error gives the stored
task's address. An exact-ID retry republishes the link without creating work
again.

Only the original sender can withdraw an order:

```sh
malak recipe order --withdraw "$ORDER"
```

Expiry or withdrawal refuses new task links. Existing tasks keep their links
and show when the direction ended. A restated order remains in force when its
parent ends; its sender's watcher reports that change so the sender can decide.
`trace --order` follows restatements and tasks through the caller's readable
boards. `trace TRACE` keeps the existing trace view and adds order ancestry.
It follows later messages unless `--json` selects a retained snapshot.
All these recipes accept `--board NAME` or `--config PATH`.

## Agent tool hooks

Set `MALAK_SEAT` to the agent's private participant file,
`MALAK_HOOK_INBOX` to its inbox channel and `MALAK_HOOK_STATE` to an
absolute private directory outside its workspace. Put `malak` on the
hook's PATH.

Run `malak hook --describe` for the generic contract and the command and
JSON examples for all five events. Add `--json` for machine-readable
output or `--tool claude` or `--tool codex` for the native formats.
The description gives tools `malak mailbox --plain --for lead --next` as the lead's
background watcher for messages on `lead`, `questions`, and `orders` and for stuck work.
Acknowledge each message after handling it.
Use `malak mailbox --questions` to see open questions.

For another tool, configure `malak hook --tool generic` for
`session_start`, `prompt`, `step` and `session_end`. A fifth event, `turn_end`,
is the lead's (below). Send one object on
standard input, such as `{"event":"step","session":"tool-session-id"}`.
Use the same session ID for every event in that session. The reply is
`{"context":"<text for the agent>"}`. Inject its context string into
the agent's conversation. An event with nothing to show returns an empty
string, and the context is bounded to 32 KiB of UTF-8.

Run `malak hook --check` with the same hook environment to send a probe
and verify that it appears in the hook output. Add `--tool claude` or
`--tool codex` to exercise that format. The check runs the delivery code
with a synthetic event. Use the agent tool itself to verify that it
calls Malak. The check uses a separate channel and leaves the configured
inbox and its pending receipt alone. Each probe acknowledgement has a
40-second board call budget.

`malak recipe worker-start` creates `selftest/<id>` and grants the worker
`send,read,ack` on that channel. For a manually enrolled worker, the
owner creates it with `malak channel create selftest/<id>` and adds
`selftest/<id>:send,read,ack` to the worker's full grant with
`malak grant`. For a lead seat, create `selftest/lead-hook` with
`malak channel create selftest/lead-hook`.

For Claude Code, merge these events into the agent's settings.

```json
{
  "hooks": {
    "SessionStart": [{"hooks": [{"type": "command", "command": "malak hook --tool claude"}]}],
    "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "malak hook --tool claude"}]}],
    "PostToolUse": [{"hooks": [{"type": "command", "command": "malak hook --tool claude"}]}],
    "SessionEnd": [{"hooks": [{"type": "command", "command": "malak hook --tool claude"}]}]
  }
}
```

For Codex, add these events to `hooks.json` and trust the local definition
in the agent's hook review. `additionalContextLimit: 0` passes through the
recipe's own 32 KiB bound. The three-second `SessionEnd` timeout gives
Malak time for its two-second `SessionEnd` acknowledgement budget.

```json
{
  "hooks": {
    "SessionStart": [{"hooks": [{"type": "command", "command": "malak hook --tool codex", "additionalContextLimit": 0}]}],
    "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "malak hook --tool codex", "additionalContextLimit": 0}]}],
    "PostToolUse": [{"hooks": [{"type": "command", "command": "malak hook --tool codex", "additionalContextLimit": 0}]}],
    "SessionEnd": [{"hooks": [{"type": "command", "command": "malak hook --tool codex", "timeout": 3}]}]
  }
}
```

`session_end` (`SessionEnd` in Claude Code and Codex) shows nothing. It
acknowledges the previous delivery only if a `prompt` or `step` event came
after it in the same session, which shows the agent ran; otherwise that
message stays due and is shown again in the next session. The other events
acknowledge the previous delivery and show one due message. Codex runs
`SessionEnd` for main threads only. A subagent's pending receipt is used on
the next supported event in that session, including when the session
resumes. A new session can see the message again. A hook killed before
recording what it displayed can display that message again. An agent host
may silently drop hook output. [Claude Code hooks](https://code.claude.com/docs/en/hooks) · [Codex hooks](https://learn.chatgpt.com/docs/hooks)

`turn_end` (`Stop` in Claude Code and Codex) is for leads. `malak hook` prints
nothing for it and leaves the pending delivery alone. The lead's reminder
command, `malak recipe observe --reminder`, answers it, and `malak recipe agents`
registers it for `Stop`. When the chat is the board's recorded lead and its
own board holds unacknowledged lead messages or unanswered agent questions,
the reminder continues the turn and hands those messages over (sender, kind,
position and body, within 32 KiB), asking the agent to handle and acknowledge
them before it stops. Claude Code and Codex get `{"decision":"block","reason":…}`;
`--tool generic` input `{"event":"turn_end","session":…}` gets
`{"decision":"continue","context":…}`. Open owner questions are only mentioned,
never a reason to continue. The same pending set is handed over once. If it is
still pending at the next `turn_end`, the turn ends with a one-line reminder.
Workers and chats that do not lead the board get no output.

The same hook checks whether the lead's watcher is running. A live watcher
or a `--next` tick within the last 10 minutes counts as watching. When the
watcher is missing, the hook continues the lead's turn once with the restart
command, after any pending mail in the same reply. If the watcher is still
missing at the next `turn_end`, the lead gets a one-line reminder. Seeing a running
watcher clears the restart limit for a later outage.

The installed command takes every `PreToolUse` and `PostToolUse` call, so it
answers in a few milliseconds when it has nothing to say: an event Malak does
not use, or a tool it does not watch, is answered by the `malak` binary before
any recipe starts. A failure of the board or the recipe never blocks a tool
call: both agent tools read exit code 2 as "block", so the command always
exits 0. Each tool's registered command names it with `--tool claude` or
`--tool codex`, which picks the reply format for the event.

Before a tool call that starts work outside the board, the lead's reminder adds
one line with the `worker-start` form: Claude Code's `Agent` or `Task` tool, or
a Bash command that runs `codex exec` or `durative exec`. Workers, subagents and
chats that do not lead the board see nothing.

The lead's reminder also handles question-tool calls. On Claude Code it uses
`AskUserQuestion`. On Codex 0.169 with native function hooks, it uses
Plan-mode `request_user_input` and `request_user_input_async` where available.
The installed `PreToolUse` hook posts each question with its options and any
marked recommendation. Replaying a call keeps its original question positions.
The matching `PostToolUse` quotes available answers as replies and closes
the questions they answer. Codex's async tool returns an acceptance receipt.
The question stays open until the lead records the owner's reply with
`recipe answer`. If Codex submits the reply with its question identity,
the reminder gives the command for that question. Desktop-specific input
boxes are outside this hook.

For a generic agent, send the following objects to
`malak recipe observe --reminder` at the start and completion of a question
tool call. Reuse the same session and tool call ID in both events.

```json
{"event":"question_start","session":"session-1","tool_use_id":"call-1","tool_input":{"questions":[{"id":"store","question":"Which store should we use?","options":[{"label":"SQLite"},{"label":"Memory"}],"recommendation":"SQLite"}]}}
{"event":"question_end","session":"session-1","tool_use_id":"call-1","tool_response":{"answers":{"store":"SQLite"}}}
```

Each question can include `blocks`. Each option can include `description`.
The command can return a JSON object with a `context` string for the agent.
It records questions only when the session is the recorded lead of one
selected board. A chat leading several boards uses
`malak recipe ask --board NAME` to choose where to post.

The hook can acknowledge a delivery before you finish handling it. If a
later `read` omits the message, use `malak get --agent CHANNEL POSITION`
with the channel and position in the hook header and compare the creation
ID. `get` retrieves retained messages without advancing the reader or
making a message eligible for acknowledgement. After a board restart,
`read` a still-due message again before manually acknowledging it.

## Agent tools are adapters

A recipe is a documented pattern of the four board verbs. It names no agent
tool and no model. Everything that belongs to one tool lives in that tool's
adapter, a file `adapter_<tool>.py` beside the recipes that defines `ADAPTER`:

- the payload fields that identify the tool and its session,
- the reply format for each hook event,
- how its hooks are registered (settings file, config folder, instruction file),
- how `worker-start` wires hooks into a worker it launches,
- its question tools and how their questions and answers are read,
- its delegation tools, and the command that starts a delegate,
- the lines of text that name the tool (the lead's loop, its background task).

`adapters.py` finds every `adapter_*.py` and the recipes read the tables, so a
new tool is a new adapter file and no recipe changes. `adapter_claude.py`,
`adapter_codex.py` and `adapter_generic.py` are the built-in tables. A test
fails when any recipe file outside the adapters names a tool or a model, and
another adds a third tool as one table and shows registration, reminder,
question recording and the delegation line working for it.

Examples and hints use a generic agent command, `-- <your agent command>`, and
name a tool or model only as an "e.g." taken from its adapter.

## Install the Malak skill and reminders

Run `malak recipe agents` and confirm the prompt. Use `--yes` without a
terminal or `--dry-run` to preview. The recipe uses the existing
`~/.claude` and `~/.codex` directories. It respects `CLAUDE_CONFIG_DIR`
and `CODEX_HOME` when set. It writes `skills/malak/SKILL.md` and adds
reminders to Claude Code's `settings.json` and Codex's `hooks.json`. It also
adds the [`malak mcp`](MCP.md) server to Claude Code's `.claude.json` and Codex's
`config.toml` when those files exist, and never creates them. `--remove` takes
out only the server entry it added.

The reminder appears once per chat, on the first submitted prompt or
first eligible agent or background tool event. A starting subagent can
receive its own reminder. A worker's inherited `MALAK_SEAT` identifies
its board. For a lead, the hook matches the chat to the session recorded on
the board's latest lead message, including the self-test from `lead-up`.
It compares agent session IDs when available and uses the OS process ID and
start time otherwise. The recorded session survives a board restart and is
visible as `lead_session` in `malak board status --json`. A fresh chat gets
general guidance. Workers get commands for their own inbox and for reporting
to the lead.

For a recognized lead, submitted prompts and tool calls trigger a reminder
at most every three minutes. It always tells the lead how to ask the owner.
When applicable, it gives the commands to record an answer, read and
acknowledge waiting lead messages, restart the watcher, or read an exited
worker's unread final report.

Follow the Codex approval steps in the [agent setup guide](AGENT-SETUP.md).
Claude Code normally
reloads edits to its settings while the session is open. [Claude Code hooks](https://code.claude.com/docs/en/hooks) · [Codex hooks](https://learn.chatgpt.com/docs/hooks)

Add `--notify-open` to send a one-time notice to open threads on the
reachable local Codex app-server. The notice becomes visible to the
model on its next turn. The recipe reports when the local control
socket is unavailable and completes the installation.

Run `malak recipe agents --remove` to take out the files and hook
entries the recipe added. It restores the original settings bytes
when the installed file is still as written. If the owner has edited
their settings, it removes its own hook entries and keeps the other
settings. `malak uninstall` also removes this integration.

## Wrap a worker with no tools

Set `MALAK_WORKER_SEAT` to that worker's private seat, set
`MALAK_REPORT_ID` to the ID for this result, and set `MALAK_WRAPPER_STATE`
to an existing private directory. Pass the executable and its arguments
after `malak recipe wrapper`. The worker should write its final
result to stdout. The wrapper sends up to 256 KiB of stdout to the lead
with the worker's exit status. If stdout is empty, it reports the exit
status alone. Stderr stays in
the private directory. If the SEND is interrupted, the wrapper prints the
local result path and the exit status for retrying with the original ID.


## Start and stop workers from the host

The `malak-supervise` crate starts a local worker with `start_worker`.
Give it a `Report` with the private worker seat, a stable ID, an
empty starter-private directory and the absolute path to the checkout’s
[`report.sh`](../crates/malak/recipes/report.sh).
Hold the returned `Worker` in the starter. Use `try_finish` to poll,
`wait` to wait for exit, or `stop` to stop the worker. All three send
the terminal report once the worker exits. A failed SEND can be retried
through the same handle or from the starter's output file and exit status.

On macOS, the process group covers processes that stay in it. On Linux,
supply a cgroup v2 parent controlled by the starter or root and an
unprivileged worker UID and GID. The worker must have no authority to move
itself through a service manager or write into the cgroup hierarchy.
The starter needs permission to change UID and GID. The Linux helper uses
`cgroup.kill` and checks that the subtree is empty.

On Linux, `start_vm` returns a `VmStop` for a foreground Firecracker VMM
or a jailer that execs into it. Pass the handle's identity to the verified
vsock route. Use `wait` or `stop` on the handle for the host exit status.
The guest wrapper sends its normal worker result while the guest is alive.
After a VM exit the host handle carries the outcome to the starter.

## Follow a task by its trace

Use `malak mailbox --trace ID` to see matching retained messages in send
order and follow new messages as they arrive. Add `--plain` to stream
blocks or `--json` to export the retained messages as newline-delimited
JSON and exit. A trace is a label any sender can set.

When a participant reads a task in its own inbox, later sends without
either `--trace` or `--reply-to` use that task's trace. The highest task
position delivered is the working task, even after acknowledgement. A
working task with no trace leaves those sends traceless. When there is no
working task, a new task starts a fresh W3C trace. After a persistent-board
restart, the board restores the latest retained task at or below the saved
acknowledgement when it can verify it. If restoration is pending, retry an
`unavailable` send with the same `--id`.

Use `--trace ID` to set the value explicitly. With `--reply-to CHANNEL CREATION
POSITION` and no `--trace`, the CLI uses the addressed message's trace. If
the lookup is refused or fails, the CLI warns and sends the reply without a
trace. The same trace ID can go into your telemetry.

Copy the three values after `Reply address` in `malak mailbox` and paste
them after `--reply-to` to send a follow-up on the same trace. Use the new
message's destination for `INBOX`.

```sh
malak send --kind task --reply-to CHANNEL CREATION POSITION INBOX - < follow-up.txt
```

When `worker-start` posts a brief or resumes a waiting task, it passes that
task's address and trace to the worker. The automatic report and any
`malak recipe ask` run from that worker link back to the task. To link a
different task or to link one from a separately started worker, pass
`--reply-to CHANNEL CREATION POSITION` to `malak recipe ask`.

```sh
# Lead: the task starts a trace.
malak send --kind task to/ab12cd34 "Write the parser"

# Worker: read the task before sending a progress report.
malak read --ack to/ab12cd34
malak send --kind report lead "Half done"
```

## Hand a task to another agent

`malak recipe handoff AGENT TASK_POSITION --to NAME` runs as the lead. `AGENT` is the
participant the task was sent to, and `TASK_POSITION` is the task's position
in that agent's inbox. The recipe collects every message on the task's trace
that the lead can read (the task, reports, questions and answers, forwards),
oldest first, and numbers them as steps. The trail it writes says what was
reported done, which questions are open or answered, and where the work lives
as the reports state it: report lines that begin with `Where`, `Branch`,
`Worktree`, `Commit`, `Path` or `Location`. This includes reports linked to
the sender's working task and messages linked by `--reply-to` or `--trace`.

```sh
# The whole task: NAME gets the task and the trail on the same trace,
# and AGENT gets a note to stand down.
malak recipe handoff alice 3 --to bob

# Steps before 4 are context that is already done; step 4 onward is the work.
malak recipe handoff alice 3 --to bob --from 4

# One part as a new task on the same trace; alice is not told to stand down.
malak recipe handoff alice 3 --to bob --part "Write the tests"
```

Use `--board B` or `--config PATH` to choose the board. Repeating the same
handoff while its messages are retained posts no additional task or stand-down
note. To stop the old agent, the owner uses its stop handle.


## Recover a task after a failed launch

Open the worker stderr file printed by `malak recipe worker-start` to
check login or hook setup. If the process exits successfully while
reporting a missing task, look for `result.*/err` alongside its seat.
The launch probe uses a synthetic event. A task-specific report verifies
that the native CLI delivered the brief.

During uninstall, the board summary counts worker seats and demo
workspaces. Use `malak uninstall --dry-run --delete-data --verbose` to
see the individual managed paths that deletion would remove.

After a setup or launch failure, retry from the owner account with the
same board selection and the corrected command. `--again` retires the old
enrolment and reposts the brief with the new inbox address.

```sh
malak recipe worker-start researcher --again --board team -- some-agent 'Read your Malak inbox'
```

If the command started and exited, use the retained seat and inbox
for its task. Export `MALAK_SEAT` with the seat path. If the hook
already acknowledged the brief, use
`malak get --agent INBOX POSITION` and compare its creation ID with the
hook header. If the task is still due, read it and acknowledge it once
handled with `malak ack --creation CREATION INBOX POSITION`. A direct
relaunch can read the task with these commands and submit its result
under the original identity:

```sh
malak send --kind report --reply-to INBOX CREATION POSITION lead - < result.txt
```

Run `malak board stop` when done.

## Read work across local lead boards

As the owner, create an organisation after its leads have run `lead-up` on
their own boards:

```sh
malak recipe org setup design build
```

This starts the ordinary `top` board and leaves its lead key unclaimed with
the owner until a chief of staff takes over. Use `--board NAME` to select an
existing top board. The owner-only roster lives under that board's
`state/org/roster.json`. Its rail age is 30 days; the lead-silence and work
inactivity windows are 60 and 30 minutes. The ramp window is 10 minutes.
Setup refuses a board with a bound lead before changing its channels or roster.
Choose an unclaimed board or create a new one; changing an existing lead to
chief of staff uses the owner-approved COS add/switch workflow.

Each lead gets read/get-only seats on the other lead boards' `rail`, `briefs`,
`calls`, `questions`, `lead`, `relay/*` and `to/*`. These seats cannot send or
acknowledge. Its separate top-board seat can send to `lead`, `questions`,
`top/leads` and `peers`. Messages on `top/leads` and `cos/ramp` reach the other
leads' watchers and turn-end reminders. Handle and acknowledge them from the
home board's `lead` inbox.

```sh
malak --board top recipe org add-lead research
malak --board top recipe org remove-lead research
malak --board top recipe org reseat design
```

Adding and removing a lead require its name typed at an interactive terminal.
Removing it revokes its organisation seats and every reader's seat on its
board. The board and its subs continue; its pulse row becomes black with
`not reachable`. Running `lead-up` again reissues the active reader's seats
for its recorded session, and never restores a removed lead or board.

Leads read the merged rail with `malak rail --json`, or select one board with
`malak --board build rail --since 7d --json`. To fetch a linked fact, use
`malak --board build get --agent --creation CREATION CHANNEL POSITION`.
In the seat precedence, a read on another board uses the caller's own recorded
reader seat for that board. This applies to `get` and `read`; cross-board
reads never send or acknowledge, subs are refused, and foreign tasks are
information. The optional creation must match before any message is shown.
A `Type: rail` note counts as an
event only from that board's proven lead. A `decided` event also needs a link
to a proven answer. Other notes keep their text. The current bound lead's commands and watcher publish
`started` from accepted-claim notices and `finished` from verified launcher
exit reports. If the lead is away, the events wait until it returns; detached
launchers keep no lead authority. A current bound lead can replay a missing finish with
`recipe rail emit finished SUBJECT --link BOARD lead CREATION POSITION`.
The link must name the original verified launcher exit report; replaying it
again is a no-op. Readers match worker enrolments, so an old exit cannot close
a new worker that reuses the same name. Unresolvable lifecycle links stay notes.
Lane merges write `merged` after the merge commit.

```sh
malak --board design recipe rail wait --on build 'shared contract'
malak --board design recipe rail handover --to build 'shared contract'
malak --board design recipe rail wait --done 'shared contract'
```

A wait without a work link stays open until `wait --done`; matching subject
text never closes it. Add `--link BOARD CHANNEL CREATION POSITION` to wait for
specific work. Its `Work link:` line is separate from the recording fact's
`Link:`. Readers match worker enrolments, original questions, or exact facts,
including completion events on the linked peer's rail through their own reader
seat. If that peer is unreadable, pulse keeps the wait open and says
`cannot check: board unreadable`.

`pulse --json` is for the chief of staff. It computes colour, current work,
blocker, last activity and counts from board messages. Unreachable boards or
silent leads are black; red calls are red; orange calls, dependencies, overdue
handover briefs or stale open work are yellow; other states are green.

The owner's `malak recipe org trim` uses the owner's own read-only reader leases
to plan rail retention on pinned roster boards. It displays exact cuts, requires
one typed terminal confirmation, and applies only those trims. Select
`--board NAME` to trim one board. A bound lead trims its own board; a sub has no
retention authority. Briefs are retained.


Each lead board keeps only published source links in its owner-only
`state/org/rail-published.json`. Publication and trim share a lock, so a watcher
never recreates a trimmed lifecycle event. If that file is missing after a trim
or cannot be read, publication pauses and prints a notice; the owner must restore
its publication history. Pending facts remain on the board.

## Peer notes between leads

The organisation's top board has one shared `peers` channel. Every active
lead and the chief of staff can read it; subs and workers have no access.
Use your home lead seat with the top board selected:

```sh
malak --board top send peers '@build Can you check the shared contract?'
malak --board top read peers
malak --board top send --reply-to peers CREATION POSITION peers 'Checked.'
```

An unseated owner uses an interactive terminal and confirms the top board's
name. Owner notes use a separate identity from the chief. An agent cannot
select the owner's seat to post.

Peer posts are notes. A mention uses the lead's label in the owner-written
roster, such as `@build`. Labels
are unique across leads and the chief; `all` is reserved. Unknown mentions
are refused before posting. `@all` addresses every lead and the chief. A
reply notifies the author of its parent note. Repeated mentions, and a
mention combined with a reply to the same person, produce one notice.
An unaddressed note produces none.

Labels are matched in full, longest first, followed by the end of the note,
whitespace or punctuation:
`@my.board` and `@design team` work when those exact labels are on the roster.
Notices show which label matched.

Each recipient's own home read, hook poll or watcher tick fetches new peer
notes with its top-board seat and puts pointer notices in its local `lead`
inbox. No lead writes another lead's board. Notices contain the sender label
and participant ID, matched recipient label, top board, peer position and first
line. An oversized first line is shortened at a character boundary and ends in
an ellipsis.
The full note stays on `peers`; reply links and traces point back to it.
Read and acknowledge notices normally with `malak read --ack lead`.
Delivery waits while the recipient is not polling.

Peer catch-up uses the existing `board.rail_sync.catchup_batch` budget and
durable cursors. Pulse says `peers catching up` while its projection is behind;
reminders wait until the recipient has checked the backlog for replies.
The shared rate ledger uses the same budget. If it is behind, a new lead post
is refused with `peers catching up; retry` and a hint to retry now to continue.
Known accepted-ID retries keep their slot while catch-up continues. Owner
posts bypass this ledger gate.
Upgrade creates the channel and adds peer access to verified top-board seats
and the owner identity. It lists unresolved roster roles and preserves their
access. Owner-confirmed `org reseat LABEL` also creates the channel when needed
and refreshes that lead's top-board grant.

The top board's private `state/org/roster.json` accepts
`peers_max_per_hour` (default 20) and `peers_nudge_after_ms` (default 7200000,
two hours). The posting limit must be a positive integer; zero is invalid.
The posting limit uses a rolling hour per lead and refusals give
the next posting time; retries reuse their original slot. The owner's
posts are exempt. A direct mention that has no reply from its recipient
gets one reminder, then appears on the chief's pulse until that lead
replies. Broadcasts receive no reminders. Peer history follows normal board
retention.

Replies to the owner's peer notes appear as qualified reply links in the
owner mailbox. They do not notify the chief or change owner call counts.

A local reminder's acknowledgement or trim does not hide its unanswered peer
item: private bookkeeping keeps the accepted receipt address until a reply
or retention removes the original peer note.

Mention checks and the peer posting limit are enforced by Malak's client
layer in this release. Leads are trusted participants: a client that sends
raw wire requests remains subject to the board's ordinary participant call
limits. It bypasses these peer conventions.

## Calls and decisions

A sub only asks. Every level answers what it knows. The asking lead can propose
a call; the top lead decides its real level, up or down, and uses its own
judgment about what reaches the owner. A topic is only a hint.

```sh
malak recipe calls raise 1 --level red --topic release
malak --board top recipe calls level build 1 --level orange
malak recipe calls merge '["build","questions","CREATION",1]' '["build","questions","CREATION",2]'
printf '%s\n' 'Use the reviewed approach.' | malak --board top recipe calls decide build 1
printf '%s\n' 'Use the first option.' | malak --board top recipe calls relay build 2
malak recipe answer 1 --decision top calls CREATION POSITION
malak calls --all
```

Use actual creation IDs from `get --json` and the receipt's position. The
[examples guide](EXAMPLES.md#malak-calls) has runnable setup and command examples.
`raise` and a local `merge` require that board's lead; `level`, `decide`, `relay`
and cross-board merges require the top board's lead. No writer uses another
lead's seat. A decision is an ordinary proven `Type: decision` note on the
top board's `calls`, with `Link: [board,"questions",creation,position]` and
`Decided by: top lead` or `Decided by: owner, relayed by top lead`, then a blank
line and its words. `call-level` has `Link:`, `Level:` and optional `Topic:`;
`call-merge` has `Links:` containing an array of question links. Raw typed sends
use the same validator. On any other board or channel, a decision is text.

`answer --decision` validates the original top note and question link, writes the
record on the asking board's `questions`, delivers it to the worker's inbox,
and writes `decided` and `unblocked` on rail. A proven merge extends a decision
to every listed question; each asking lead records its own original. Forged,
missing, foreign, wrong-channel and relinked decisions do not close calls.
Readers show the source text, every earlier decision, and every level change
with its original. Without a top lead the direct owner record says
`Decided by: owner, recorded by lead, no top lead`.

A sub trusts a recorded decision from its own proven lead; its agent view says
`source_checked_by: "lead"`. A lead reader validates the top source through its
own Seat and sees `source_checked_by: "self"`. Attribution is shown in
`decided_by` and `recorded_by`, without the attribution header in the body.

### Calls settings

`[board.calls]` is optional. Defaults below are configurable. In an organisation,
the roster's `calls.levels` sets level names and severity order for every board,
from least to most severe. A board may override only delivery and pulse for
those names, in the same order. With no roster, its board map supplies the names
and order. Roster `calls.digest` supplies digest defaults; boards may override it.

```toml
[board.calls]
# Default levels and severity order, configurable without a roster.
levels = [
  { name = "blue", delivery = "digest", pulse = "green" },
  { name = "orange", delivery = "listed", pulse = "yellow" },
  { name = "red", delivery = "tick", pulse = "red" },
]
# Default digest contents, configurable on the board or roster.
digest = ["briefs", "finished", "blockers", "calls"]
# Default ready-report level, configurable; roster-only inside an organisation.
ready_level = "orange"
```

Each level's `name` defaults to the names above, configurable through the
roster; `delivery` defaults to the values above, configurable as `tick` (within
one watcher tick), `listed` (in calls reads) or `digest` (digest and `--all`);
`pulse` defaults to the colours above, configurable as red, yellow, green or
black. No new timing is introduced: `tick` uses the existing watcher tick
(default 60 seconds, configurable). Unknown or removed stored levels retain
their raw name and use the most severe current level's delivery and pulse.
`ready_level` defaults to orange, configurable on the roster (or a board with no roster) and validated against its level names at start. A board inside a roster cannot override it. A top-lead note cannot change a candidate ready report's level. Names must be unique and nonempty; maps need at least one level. Invalid names,
delivery, pulse, digest entries or board overrides refuse board startup with a
reason. Authority and link validation are fixed safety rules, never settings.

## Seat and switch the top lead

The top lead is the lead of the roster's top board. “Chief of staff” is its
friendly name. The owner seats one candidate at a time with a typed confirmation
at an interactive terminal. Piped input and an absent or mismatched confirmation
are refused. A held lead or sub Seat cannot gain owner power through a terminal.
The CLI prints the complete reader-role plan and its named receiving boards
before asking for confirmation.

```sh
malak --board top recipe top add candidate --session 12345
```

Use the running candidate's session PID. In the unseated owner's interactive
shell, `malak --board top recipe top add candidate --claim-self` seats that session
and records `Type: ramp` / `Step: seated` immediately. Otherwise give that
candidate the printed private seat and have it set `MALAK_SEAT`, then:

```sh
malak --board top recipe top ramp --step seated
malak --board top recipe top ramp --step asking
malak --board top briefs --json
malak --board top rail --since 7d --json
malak --board top calls --all --json
```

The candidate is registered with a reader seat bound to its own session.
On the top board it can send only to `top/ramp`, `lead` and `questions`; it can
read/get `rail`, `briefs`, `calls`, `questions`, `top/ramp` and its own inbox,
and acknowledge its own inbox. Every lead board supplies a separate read/get-only
T3 seat. A copied seat cannot attach from another session or home board.
Leads see `Step: asking` through their registered top seats and write their own
seat with `malak recipe brief put --title Seat --kind seat`.
The outgoing top lead writes `--kind exit` on the top board.

After the configured ramp window, record absent briefs and proceed from the
available artifacts. The candidate never writes another lead's seat.

```sh
malak --board top recipe top ramp --step gaps
malak --board top recipe top ramp --step ready
```

`gaps` records `Step: gap LEAD` for every missing seat, and
`Step: exit-brief missing` when an outgoing top lead did not leave an exit brief.
`ready` refuses until every active lead has a current seat or a recorded
gap, and the exit brief has arrived or been recorded missing. It posts the
linked ready report on `questions`, addressed to the owner, and records
`Step: ready` on `top/ramp`. Retries reuse the logical step's message ID.
A seated candidate's ready report is a call at the configured ready level
(default orange); outgoing `call-level` changes cannot alter it. It remains in
the owner's mailbox. Pulse computes “onboarding: N of M leads briefed”, yellow
overdue seats, and ramp-up overdue directly from authenticated messages and
current briefs. Forged ramp lines remain ordinary text.

Inspect the current fingerprint with `malak --board top board status --json`,
then switch with one typed confirmation:

```sh
malak --board top recipe top switch candidate --expect-lead FINGERPRINT
```

A stale fingerprint is refused. The atomic owner-door REKEY replaces the top
lead key and binds it to the candidate's session, then the candidate's worker
seat is revoked, then its T3 seats are replaced and the old top lead's seats
revoked. A partial switch reports completed boards and can be run again.
The new top lead publishes `Type: rail` / `Event: top lead switched` from its
own session. Old-agent calls print “your seat moved to the new chief of staff”.
A lead promoted to top lead uses a second seat for that role; its original
lead board continues independently.

Switch retry state is stored privately in `state/org/switch.json`. Re-run the
same candidate and original expected fingerprint after a partial failure; the
result names completed boards. The new lead key is installed at both the old
candidate seat path and the standard lead path, so an MCP connection can
reopen the same path. The bound lead claim drives discovery before its first
SEND updates the board's older sent-session metadata. If the interrupted
candidate ends, the owner may seat a replacement; this retires the retry record
without changing the current key and records `interrupted switch superseded`
with the previous candidate/session/step and the confirming caller.

## Keep a daily archive and index

The current top lead writes short briefs on the top board. The archive captures
key outcomes; the index points to decisions, goals and what it learned about
the owner. Keep links and a few useful lines, rather than a transcript.

```sh
printf '%s\n' 'Today: agreed the retry contract; top briefs #12.' | malak --board top recipe top daily --kind archive
printf '%s\n' 'Retry decision: top briefs #12. Owner prefers short reports.' | malak --board top recipe top daily --kind index --date 2026-11-27
malak --board top briefs --kind index --json
```

The date defaults to today in the owner's local time zone. Each kind and date
has one current brief: a later daily write uses the existing brief store's
`Replaces` link. Earlier versions stay retrievable unchanged with `brief get`.
Leads read the latest through their own top-board seats. The configurable budget
covers the complete encoded brief, including its title and replacement link.

### Organisation settings

Lifecycle publication keeps private catch-up positions in
`state/org/rail-sync.json`, under the same lock as `rail-published.json` and
`org trim`. Each lead sync reads only new `lead`, `rail` and `top/ramp` positions.
Missing, invalid or foreign state, or a new board run, rebuilds the positions
once from retained messages. The existing publication ledger still prevents
trimmed lifecycle notes from returning. No message bodies or private keys are
stored in the catch-up file.

The board's `board.toml` controls the retirement-source reference budget:

```toml
[board.rail_sync]
ramp_source_limit = 1000
catchup_batch = 200
```

`ramp_source_limit` is a positive integer, default `1000`. It caps saved ramp
source references and a missing-reference fallback to that many recent
`top/ramp` positions. A source is indexed by a hash of its proven sender and
text; the new top lead verifies the original through its own GET. Completing
the switch removes its source reference. Ordinary publication uses the saved
positions and does not repeat that fallback.

`catchup_batch` is a positive integer, default `200`: the maximum new positions
read by one publication sync. Each completed batch saves its positions and
authenticated source references atomically. Cold/rebuild scans catch up with
rail publication history before publishing old lead sources. Retries continue
from the last completed batch. Durable rolling reservations limit catch-up and
publication work to half the CLI board's lead allowance (3,000 of 6,000 calls
per minute), leaving room for ordinary commands. Unused worst-case reservations
expire after a minute; a pending batch resumes on a later command or watcher
tick. Unreadable budget history conservatively waits one window before rebuilding.

Edit the top board's owner-only `state/org/roster.json` locally. Omitted new
settings retain these shipped defaults. The same file already holds rail and
pulse timing and the `calls` settings. No cloud connection is required.

A board's identity is its board ID: the 32-byte public key pinned by its
authenticated opening, written as 64 lowercase hexadecimal characters. Every
config file that opens that board shares its organisation settings, including
role limits, the top-board lead-up rule, reader recovery and caller provenance.
The roster records `top_board_id`, a `board_id` for each lead entry and a
`board_id` for each receiving reader seat. Membership and settings lookup use
these IDs. Names label the rows; registered config paths locate boards and
remain visible to the owner. Changing a path or name cannot change a recorded
board's identity. Older rosters acquire IDs from their existing board pins when
loaded, and save them on the next roster update.

| Key | Default | Meaning |
| --- | --- | --- |
| `ramp_minutes` | `10` | Minutes before an absent exit/seat can be recorded as missing. |
| `ramp_overdue_minutes` | `30` | Minutes from seating without ready before pulse shows ramp-up overdue. |
| `active_limits.top_lead` | `1` | Maximum active top leads. A candidate replaces a top lead at switch. |
| `active_limits.lead` | `10` | Maximum active leads in the organisation roster. |
| `active_limits.sub` | `20` | Maximum active subs in the configured scope. |
| `active_limits.sub_scope` | `"lead_board"` | `lead_board` or `organisation`. |
| `daily_brief_bytes` | `8192` | Complete daily archive/index brief size in UTF-8 bytes. |

Revoked or finished participants free their active slot. Org reader seats and
the candidate's ramp seat are separate from subs. Position limits and timing
are settings; one valid top-board lead key, session/home-board binding, local
owner access and decision attribution remain safety invariants.

Standalone boards default to 20 active subs. Set `[board.active_limits] sub = 20`
and `sub_scope = "lead_board"` in `board.toml` to override that default. An
organisation roster's values win on member boards; a conflicting local value
prints one warning per activation. `sub_scope = "organisation"` needs a roster.
Concurrent CLI activation is serialized; revoked, ended or completed subs free
their slot. Reader and candidate seats remain outside that count after REKEY.

Reader enrolment starts with an empty grant and installs its exact T3, T4 or
candidate grant afterward. A failed final grant revokes the issued identity;
there is no temporary cross-board SEND access. Compound owner confirmation
mints one private permit per shown reader role, usable once per named board and
bound to the confirming native session. Permits expire when the issuing recipe
ends, or after the configured maximum if it is interrupted:

```toml
[board.caller_policy]
reader_permit_minutes = 10 # Default; accepted range 1–60 minutes.
audit_lock_timeout_ms = 3000 # Default; accepted range 1–60000 milliseconds.
stop_sessions_grace_ms = 10000 # One SIGTERM grace window; range 1–120000 milliseconds.
```

The audit lock timeout applies to native and recipe caller records and to
`workers --who` audit snapshots. A busy audit fails the operation with the file
path and a retry/stop-process hint (plus the holder PID where available).
Writers keep the file append-only after a crash; `workers --who` skips damaged
lines and reports their count on stderr.

An active lead's `lead-up` can replace only its own existing roster T3/T4 seats,
under the same reader names and exact grants, after revoking the old IDs. The
owner-written roster is the prior authorisation; removal cancels that ability.
This is local CLI policy. A same-user raw owner-wire client can bypass it;
separate OS users or sandboxes are needed to isolate owner-door credentials.
