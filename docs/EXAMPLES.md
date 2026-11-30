# Malak command examples

Use `malak COMMAND help` or `malak COMMAND --help` to see the command's
arguments and example. For a nested command, use `malak help board start`.

Run each example from a fresh scratch directory with a disposable default
board. Put Malak and Python 3.11 or later on your PATH, then open an
isolated shell:

```sh
scratch=$(mktemp -d "$HOME/malak-example.XXXXXX") &&
(
    unset MALAK_SEAT MALAK_TASK_INBOX MALAK_TASK_CREATION MALAK_TASK_POSITION MALAK_TASK_TRACE
    cd "$scratch" && HOME="$scratch" MALAK_BOARD_HOME="$scratch/.malak" XDG_CONFIG_HOME="$scratch/.config" TMPDIR="$scratch" sh
)
```

In that shell, run `malak board start --detach` before the example unless
the example is for `board start` or needs no board. Use a new scratch
shell for each example so message positions and participant names start
fresh. If the board is still running, stop it with `malak board stop`
before leaving. For live examples that ask for a second terminal, use
the same scratch directory and environment there. The five-worker demo
also requires Claude Code on your PATH and signed in within the scratch
environment.

## `malak send`

Give a nonempty body as an argument, or pass `-` to read it from standard input.
Inbox addresses accept `to/NAME` or `to/ID`; names resolve to the active
participant. An unknown inbox is refused with the nearest match.

```sh
# Send two notes to lead and read them back. to/lead is the same inbox.
malak send to/lead "Build finished."
printf '%s\n' 'A second note.' | malak send lead -
malak read lead
```

## `malak read`

If the link drops during `--wait`, Malak reconnects within the original wait window.

```sh
# Read an unseen note and acknowledge it after printing.
malak send lead "Ready for review."
malak read --ack lead
```

Use `--ack` for notices and reports. For a task, run plain `malak read` and
`malak ack` once the work is done: an acknowledged task is not shown again
after a crash.

## `malak get`

```sh
# Retrieve the first message by position, then see it still waiting to be read.
malak send lead "Keep this note."
malak get lead 1
malak read lead
```

## `malak ack`

```sh
# Acknowledge the first message after reading it, then check the inbox.
malak send lead "Please confirm."
malak read lead && malak ack lead 1
malak read lead
```

## `malak rail`

```sh
# Record a dependency and read the board's recent rail.
malak recipe rail wait --on build 'shared contract'
malak rail --since 24h --json
```

## `malak pulse`

Run this from the chief of staff's established top-board session.

```sh
# Read the organisation's current pulse as chief of staff.
malak pulse --json
```

## `malak board list`

```sh
# List known boards and their lead inbox counts as JSON.
malak board list --json
```

## `malak board start`

```sh
# Start a disposable board in the background and wait until it is ready.
export MALAK_BOARD_HOME="${MALAK_BOARD_HOME:-$HOME/.malak}"
malak board start --detach
```

`MALAK_BOARD_HOME` defaults to `~/.malak`. Set it to an absolute private
directory to keep test boards out of the shared inventory, and keep it set
for later board commands. It selects the inventory, not the configuration;
use `--config` or a private `XDG_CONFIG_HOME` for the test's config.

## `malak board status`

```sh
# Show the running board, its version and its channels.
malak board status
```

The summary shows the version and build ID. If either differs from the
CLI's, the CLI prints a restart hint to standard error.

## `malak board stop`

```sh
# Stop the disposable board and release its store.
malak board stop
```

## `malak board stop --all`

```sh
# Stop all of the account's discoverable boards.
malak board stop --all
```

## `malak upgrade`

```sh
# From a Malak checkout, preview an upgrade using that source.
malak upgrade --path . --dry-run
```

The plan shows the current and target versions, each board to restart and its
connected workers. Cargo produces the local build ID during installation.
Run `malak upgrade` to install the latest release tag and restart running
boards. With any running board, type `upgrade` at the terminal prompt. With no
running boards, an unseated owner needs no prompt. `--yes` grants no authority.

## `malak uninstall`

```sh
# Preview data deletion with board roots and any paths that stay.
malak uninstall --dry-run --delete-data
# Show individual seats and managed paths in the preview.
malak uninstall --dry-run --delete-data --verbose
```

The short deletion preview shows one block per board, followed by `Will delete`
and, when applicable, `Will keep`. This board has a notes file in its socket
folder.

```text
Board data for lanes
  Config    ~/.malak/lanes/board.toml
  State     ~/.malak/lanes/st
  Sockets   ~/.malak/lanes/d
  Contains  42 worker seats, 6 demo workspaces
  Status    Would stop board.
  Run       633b691f10fe98ebeda3d79acdcf3d04
Will delete
  ~/.malak/lanes/st
  ~/.malak/lanes/board.toml
  ~/.malak/boards.jsonl
Malak will also delete managed entries from the folders listed below.
Will keep
  ~/.malak/lanes/d (directory contains other entries)
  ~/.malak/lanes/d/notes.txt (outside Malak's managed data)
```

## `malak enrol`

```sh
# Give Alice a private seat and use it to send as Alice.
malak enrol alice --grant lead:send --out alice.key
MALAK_SEAT="$PWD/alice.key" malak send lead "Hello from Alice."
```

## `malak grant`

```sh
# Replace Alice's grant with permission to send to lead.
id=$(malak enrol alice --out alice.key --json | python3 -c 'import json, sys; print(json.load(sys.stdin)["id"])')
malak grant "$id" lead:send
MALAK_SEAT="$PWD/alice.key" malak send lead "Grant works."
```

## `malak rekey`

```sh
# Replace Alice's key and use the new seat to send.
id=$(malak enrol alice --grant lead:send --out alice.key --json | python3 -c 'import json, sys; print(json.load(sys.stdin)["id"])')
malak rekey "$id" --out alice-new.key
MALAK_SEAT="$PWD/alice-new.key" malak send lead "New key works."
```

## `malak reissue`

```sh
# Reissue the same participant with exactly these permissions.
malak enrol alice --grant lead:send --out alice.key
malak reissue alice --grant lead:send --out alice-new.key --session "$$"
```

Fresh `enrol` never revives an ended or released participant. `reissue` keeps
the participant ID, compares its current key fingerprint and replaces its
complete grant before issuing the new key and optional session binding.
Supply `--fingerprint` to require a previously observed fingerprint.

## `malak release`

The current lead session can release a worker's claim through the owner door.

```sh
# Release a worker claim from the current lead session.
eval "$(malak recipe lead-up)"
malak enrol alice --session "$$" --out alice.seat
malak release alice
```

## `malak revoke`

```sh
# Revoke Alice's access and show her revoked status.
id=$(malak enrol alice --out alice.key --json | python3 -c 'import json, sys; print(json.load(sys.stdin)["id"])')
malak revoke alice
malak board status "$id"
```

## Message another board's lead

With both local boards running, the owner at an interactive terminal first
creates the guest on `review`. Set `SENDING_SESSION_PID` to the sending lead's
native session PID, and confirm the receiving board name when asked. Give the
printed seat privately to that lead.

```sh
guest_seat="$HOME/.malak/team-to-review.seat"
malak --board review recipe guest team-to-review --session "$SENDING_SESSION_PID" --out "$guest_seat"
```

The sending lead uses its assigned guest seat to send, then follows the
printed `Watch` command for replies. It may register the seat on its own
board with `recipe guest --register-home` to include replies in its lead inbox.

```sh
guest_seat="$HOME/.malak/team-to-review.seat"
printf '%s\n' 'The team build is ready for review.' |
    MALAK_SEAT="$guest_seat" malak send lead -
```

The owner revokes the guest after the exchange:

```sh
malak --board review revoke team-to-review
```

## `malak channel create`

```sh
# Create a channel named updates and send its first note.
malak channel create updates
malak send updates "First update."
```

## `malak channel remove`

```sh
# Create a scratch channel and remove it.
malak channel create scratch
malak channel remove scratch
```

## `malak trim`

```sh
# Discard history before position 2 and show the retained message.
malak send lead "Old note." && malak send lead "Keep this note."
malak trim lead 2
malak read lead
```

## `malak tail`

```sh
# Follow lead events. Send a note to lead in a second terminal. Press Ctrl-C to exit.
malak tail --channel lead
```

## `malak recover`

Offline session bindings still apply after clearing `MALAK_SEAT`. If stored
claims are unknown, an unseated owner can use `malak recover --claims-unknown`
or `malak board start --claims-unknown` and type the board name at a terminal.
The audited override relies on same-user trust and refuses selected or proven
bound seats. It does not bypass journal or store checks.

```sh
# Inspect the stopped Markdown board for damaged channels.
malak board stop
malak recover
```

## `malak hook`

On the scratch board, acknowledge the lead's claim notice before posting the
note the hook will deliver.

```sh
# Deliver a waiting note as JSON context to a generic agent session.
setup=$(malak recipe lead-up) && eval "$setup"
malak read --ack --wait 60 lead && malak send lead "Check the build."
printf '%s\n' '{"event":"session_start","session":"example"}' | MALAK_HOOK_INBOX=lead MALAK_HOOK_STATE="$PWD/hook-state" malak hook --tool generic
```

## `malak mcp`

An MCP client starts this command and talks to it over stdio. Here standard
input is closed, so the server starts as the lead and stops at once.

```sh
# Serve the lead's Seat over stdio; set MALAK_SEAT to serve a worker's Seat.
setup=$(malak recipe lead-up) && eval "$setup"
malak mcp </dev/null
```

## `malak mailbox`

```sh
# Open Calls and Pulse as the owner. Press d for the blue digest,
# 3 for Briefs, 4 for Rail, o for a qualified message link, and q to quit.
export MALAK_BOARD_HOME="${MALAK_BOARD_HOME:-$HOME/.malak}"
env -u MALAK_SEAT malak mailbox
```

The live mailbox discovers boards only in the selected inventory and its
immediate board folders. With an explicit `MALAK_BOARD_HOME`, the usual
default config is discovered automatically only when it is inside that
root. A config explicitly registered by `board start` can live elsewhere.
Global Calls and Pulse counts remain visible when you select a board.
Clashing board names show an eight-digit ID suffix. Qualified links use
the full board ID; unique name-only links remain supported. `--board` also
accepts a full ID or a unique prefix of at least eight hex digits.
An explicit `--board` or `--config` opens only that board, warns that other
boards' calls are not shown, and creates no readers on them.

## `malak mailbox --plain`

```sh
# Stream the default board's Calls and Pulse. Press Ctrl-C to exit.
env -u MALAK_SEAT malak mailbox --plain
```

## `malak mailbox --next`

```sh
# Wait one second for a lead event, or show waiting mail immediately.
setup=$(malak recipe lead-up) && eval "$setup"
malak mailbox --plain --for lead --next --timeout 1
```

## `malak mailbox --for`

```sh
# Watch Alice as the board's own lead. Press q to quit.
setup=$(malak recipe lead-up) && eval "$setup"
malak enrol alice --out alice.key
malak mailbox --for alice
```

## `malak mailbox --who`

```sh
# Show when Alice was enrolled and granted access. Press q to quit on a terminal.
malak enrol alice --out alice.key
malak mailbox --who
```

## `malak mailbox --questions`

```sh
# As the unseated owner, list the lead's questions while they remain open.
env -u MALAK_SEAT malak mailbox --questions
```

## `malak mailbox --orders`

```sh
# Give the lead permission for one hour and show the order in force.
setup=$(malak recipe lead-up) && eval "$setup"
printf '%s\n' 'The lead may choose the test order.' | malak recipe order --for 1h
malak mailbox --orders
```

## `malak mailbox --waiting`

```sh
# Send Alice a task and show that her inbox is waiting for acknowledgement.
setup=$(malak recipe lead-up) && eval "$setup"
malak enrol alice --out alice.key && malak send --kind task to/alice "Review the build."
malak mailbox --waiting
```

## `malak mailbox --trace`

```sh
# Follow the history of a known trace. Press Ctrl-C to exit.
setup=$(malak recipe lead-up) && eval "$setup"
malak send --kind task --trace 0123456789abcdef0123456789abcdef lead "Run the checks."
malak mailbox --trace 0123456789abcdef0123456789abcdef --plain
```

## `malak recipe`

```sh
# List the recipes shipped with Malak. No board is needed.
malak recipe
```

## `malak recipe adopt`

```sh
# Use the PID of a running Claude Code or Codex session.
malak recipe adopt researcher --session "$agent_pid"
```

## `malak recipe agents`

```sh
# Install the Malak skill and reminders for the configured agent tools.
malak recipe agents --yes
```

## `malak recipe agents-md`

```sh
# Add Malak instructions to the current project's AGENTS.md and CLAUDE.md.
malak recipe agents-md
```

## `malak recipe answer`

Giving only a position prefers an open question on `questions`, then looks
on `lead`. The receipt names the channel. Use `answer lead 1` to choose
`lead` explicitly.

```sh
# As the lead with your own seat loaded, answer questions #1 and read it.
malak send questions "Which build should ship?"
printf '%s\n' 'Ship the passing build.' | malak recipe answer 1
malak get questions 2
```

## `malak recipe ask`

```sh
# Ask which build to ship with two options and a recommendation.
printf '%s\n' 'Which build should ship?' | malak recipe ask --blocks 'the release' --option 'stable' --option 'preview' --recommend 'stable'
malak read questions
```

## `malak recipe await`

```sh
# Wait for the builder's own final report without acknowledging lead.
malak recipe worker-start builder --no-watcher --detach -- printf '%s\n' 'Build finished.'
malak recipe await builder --timeout 30s
```

## `malak recipe brief`

```sh
# Store text; subsequent briefs can supersede or withdraw it.
printf '%s\n' 'The retry must reuse its message ID.' | malak recipe brief put --title 'Retry contract' --kind learned
```

## `malak recipe demo`

```sh
# Start a disposable board and run five workers.
malak recipe demo claude "Name five different fruits."
```

Run the printed mailbox command in a second terminal to watch the demo.
The demo prints the result and removes its board before returning. Pass
`--keep` to retain the board, logs and outcome file.

## `malak recipe forward`

```sh
# Forward the first lead message into Alice's inbox with its source.
id=$(malak enrol alice --out alice.key --json | python3 -c 'import json, sys; print(json.load(sys.stdin)["id"])')
malak send lead "The build is ready."
malak recipe forward lead 1 alice && malak get "to/$id" 1
```

## `malak recipe guest`

Run this own-board registration as that board's bound lead. A cross-board
sender asks the terminal owner to create its guest with `--session` first.

```sh
# Enrol a guest and print commands to send a note and watch for replies.
malak recipe guest team-to-review --out team-to-review.seat
```

## `malak recipe handoff`

```sh
# Pass Alice's first task to Bob on the same trace.
id=$(malak enrol alice --out alice.key --json | python3 -c 'import json, sys; print(json.load(sys.stdin)["id"])')
malak enrol bob --out bob.key && malak send --kind task "to/$id" "Review the build."
malak recipe handoff alice 1 --to bob
```

## `malak recipe lead-up`

```sh
# In the agent shell, apply the export for a configured default board.
setup=$(malak recipe lead-up) && eval "$setup"
printf 'Lead seat: %s\n' "$MALAK_SEAT"
```

## `malak recipe observe`

```sh
# Simulate an agent session starting without a board and print the reminder.
printf '%s\n' '{"session_id":"example","hook_event_name":"SessionStart","source":"startup"}' | MALAK_OBSERVE=1 malak recipe observe
```

## `malak recipe org`

```sh
# Create a top board whose lead key remains unclaimed with the owner.
malak recipe org setup
malak --board top board status --json
```

## `malak recipe order`

```sh
# Record what the lead can decide over the next hour.
printf '%s\n' 'The lead may choose the test order.' | malak recipe order --for 1h
malak read orders
```

## `malak recipe rail`

```sh
# Track a dependency until its subject is done.
malak recipe rail wait --on build 'shared contract'
malak recipe rail wait --done 'shared contract'
```

## `malak recipe queue`

```sh
# Start a reviewer after the researcher's verified final report.
printf '%s\n' 'Review the build.' > review.txt
malak recipe worker-start researcher --no-watcher -- printf '%s\n' 'Research finished.'
malak recipe queue reviewer --no-watcher --after researcher --brief review.txt -- printf '%s\n' 'Review finished.'
```

## `malak recipe worker-start`

```sh
# Post the builder's brief and start the command in the background.
printf '%s\n' 'Build the project.' > brief.txt
malak recipe worker-start builder --no-watcher --brief brief.txt --detach -- printf '%s\n' 'Build finished.'
malak recipe await builder
```

The launch output includes commands to follow the logs, wait for the report,
revoke the enrolment, and send `SIGTERM` to the worker's process group.

## `malak recipe workers`

```sh
# Look up the builder after its command has exited.
malak recipe worker-start builder --no-watcher -- printf '%s\n' 'Build finished.'
malak recipe workers builder
```

## `malak briefs`

```sh
# Store a learned brief and list it through your own seat.
printf '%s\n' 'Reuse the message ID.' | malak recipe brief put --title 'Retry contract' --kind learned
malak briefs --kind learned --json
```

## `malak brief get`

```sh
# The original text remains available after supersession.
printf '%s\n' 'Original text.' | malak recipe brief put --title 'Contract' --kind spec
printf '%s\n' 'Updated text.' | malak recipe brief put --title 'Contract' --kind spec --replaces 1
malak brief get malak 1
```

## `malak brief view`

```sh
# A linked digest for this board.
malak brief view --since 24h --json
```

## `malak recipe wrapper`

```sh
# Run a command and post its stdout as Alice's report.
malak enrol alice --grant lead:send --out alice.key
MALAK_WORKER_SEAT="$PWD/alice.key" MALAK_REPORT_ID=wrapper-example MALAK_WRAPPER_STATE="$PWD" malak recipe wrapper -- printf '%s\n' 'Build finished.'
malak read lead
```

## `malak calls`

The default levels and delivery are configurable: red is shown within one watcher
tick, orange is listed, and blue appears in the digest or with `--all`.

```sh
# Raise a question, then read proposed and effective levels.
malak send questions 'May we proceed? For: owner'
malak recipe calls raise 1 --level red
malak calls --all
```

## `malak recipe calls raise`

Only the asking board's lead may propose a level. Default levels are blue,
orange and red, configurable in severity order.

```sh
# Raise an owner question at the default red level.
malak send questions 'May we proceed? For: owner'
malak recipe calls raise 1 --level red --topic release
malak calls
```

## `malak recipe calls level`

On an organisation with an active top lead on `top`, and an open question #1
on `malak`, the top lead can raise or lower its effective level. The proposal
and every original stay visible. Run this as that top lead's session.

```sh
# Lower a call while keeping its lead's proposal visible.
malak --board top recipe calls level malak 1 --level orange
malak --board top calls
```

## `malak recipe calls merge`

With two raised questions #1 and #2 on the current board, merge them by their
immutable four-part source links. Each original still needs its lead's record.

```sh
# Merge two questions that ask the same thing.
creation=$(malak get --json questions 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["creation"])')
malak recipe calls merge "[\"malak\",\"questions\",\"$creation\",1]" "[\"malak\",\"questions\",\"$creation\",2]"
malak calls --all
```

## `malak recipe calls decide`

On an organisation with an active top lead on `top`, and an open call for
question #1 on `malak`, decide it as that top lead. Its lead records the returned
link with `recipe answer POSITION --decision BOARD calls CREATION POSITION`.

```sh
# Decide what the top lead knows; the topic is only a hint.
printf '%s\n' 'Proceed with the documented approach.' | malak --board top recipe calls decide malak 1
malak --board top calls
```

## `malak recipe calls relay`

With the same organisation and call as above, relay the owner's actual words
as the top lead. The record always identifies the relay.

```sh
# Relay an owner answer with its source attribution.
printf '%s\n' 'Use the first option.' | malak --board top recipe calls relay malak 1
malak --board top calls
```

## `malak recipe top`

```sh
# Inspect top-lead onboarding and its local settings.
malak recipe top --help
```

## `malak recipe top add`

Run in an interactive terminal in the candidate's own session. Type `candidate`
at the confirmation prompt. The organisation is already set up on `top`.

```sh
# Seat one candidate while the existing top lead keeps working.
malak --board top recipe top add candidate --claim-self
```

## `malak recipe top ramp`

Run as the seated candidate with its own `MALAK_SEAT` on `top`.

```sh
# Ask every active lead for a handover brief on its own board.
malak --board top recipe top ramp --step asking
```

## `malak recipe top switch`

Run as the owner in an interactive terminal. Type `candidate` once at the
confirmation prompt. The candidate has completed its ramp-up.

```sh
# Compare the current lead key before switching to the candidate.
fingerprint=$(malak --board top board status --json | python3 -c 'import json,sys; print(next(p["fingerprint"] for p in json.load(sys.stdin)["participants"] if p["id"] == "lead"))')
malak --board top recipe top switch candidate --expect-lead "$fingerprint"
```

## `malak recipe top daily`

Run from the current top lead's session on `top`.

```sh
# Keep a short index of the day's decisions, goals and owner learnings.
printf '%s\n' 'Decision: reuse message IDs. Link: top briefs #1.' | malak --board top recipe top daily --kind index --date 2026-11-27
```
