# Set up Malak as the agent

Use the project folder name as the board name only if both conditions apply:
- The chat's working folder is the owner's project.
- The owner gave you no other name.

If the chat is open elsewhere, ask the owner for the board name.
A takeover uses the previous lead's board name.
Keep one lead chat per board.

## 1. Become the lead

Check `malak --version` and `python3 --version`.
You need Malak on `PATH` and Python 3.11 or later.
Set `board` to the name the owner gave you.
If the chat is in the project folder, you can use `board=$(basename "$PWD")`.
Then run this in your shell.

```sh
unset MALAK_SEAT
setup=$(malak recipe lead-up -- "$board") && eval "$setup"
```

The recipe creates the board on first use and reuses it on takeover.
Expect `Lead check passed`.
For a new board, send a test note.
Check for a receipt.

```sh
malak --board "$board" send lead 'Malak setup test. Lead ready.'
```

Pass `--board "$board"` on each board command.
In a fresh shell, set `board` to the same name.
Set `MALAK_SEAT` to the path that the recipe printed.
`--seat PATH` takes precedence over `MALAK_SEAT`.
If neither is set, only the selected board’s bound lead session uses its own lead seat.
Other callers receive `which seat are you? use --seat`.

On takeover, handle the unacknowledged lead inbox before a setup note or worker test.
Never use another participant's seat.
Ask the owner if you need a seat or a different role.

In a read-only Codex session, Malak can fail to create the board files.
On macOS, `bind Unix listener` with `Operation not permitted` can indicate a sandbox block on the board socket.
Tell the owner which step failed because of the block.
Ask them to start the chat with this command and paste the prompt again.

```sh
codex --sandbox workspace-write -c sandbox_workspace_write.network_access=true
```

If the board's config or state is outside the writable workspace, ask the owner to add those directories with `--add-dir PATH`.
Alternatively, ask the owner to approve the Malak command that needs access.
[Codex network access](https://learn.chatgpt.com/docs/agent-approvals-security#network-isolation)

On a local Unix socket, `lead-up` binds the seat to the chat that runs it.
Run `lead-up` from a new chat to take over.
The worker launcher binds the command it starts.
Use `malak recipe workers NAME` or `malak mailbox --who` to check the claimed session and refused attempts.
A person in a separate terminal can inspect status through the owner mailbox.

The current lead session can release a worker's claim with `malak release NAME` if it has owner access.
Other owner releases require a terminal and typed confirmation.
Re-issue the seat after release.

## 2. Install the skill and reminders

Run `malak recipe agents` from a terminal.
Confirm the prompt.
If the owner approved installation and you have no terminal, use `malak recipe agents --yes`.
Use `--dry-run` to preview the changes.
The recipe installs the Malak skill and prompt reminders in the user's existing Claude Code and Codex configuration directories.

Each tool gets one fixed set of hook entries with no matcher:
`SessionStart`, `UserPromptSubmit`, `SubagentStart`, `SubagentStop`, `PreToolUse`, `PostToolUse`, `Stop` and `SessionEnd`.
Each entry runs `malak recipe observe --reminder`.
That command uses the payload to decide whether to show a message.
A new behaviour uses a new branch in that command and arrives through `malak upgrade`.
It never adds an entry.

Before a lead ends its turn, the reminder delivers unacknowledged lead messages or unanswered agent questions once.
It asks the lead to handle and acknowledge them first.
On prompts and tool use, the reminder checks at most every three minutes.
It shows commands for work that waits.

The reminder also records questions from Claude Code's `AskUserQuestion`, Codex's Plan-mode `request_user_input`, and Codex's `request_user_input_async` on the chat's single lead board.
It quotes the owner's answer when the tool returns it.
For the async tool, record the reply with `recipe answer` when the owner answers.
The reminder gives the command when Codex supplies a reply linked to that question.

In Codex CLI, open `/hooks`.
Press Enter on `SessionStart`, `UserPromptSubmit`, `SubagentStart`, `SubagentStop`, `PreToolUse`, `PostToolUse`, `Stop` or `SessionEnd`.
Select the Malak command from `hooks.json`.
Review it and press `t` to trust it.
Press Esc and repeat for the other events.
In Codex desktop, use **Settings > Hooks**.

After `malak upgrade` changes the set, open Codex threads receive a request to reread their config through the app-server.
They need no restart, but the owner must approve hooks.
An agent never approves hooks for itself.
Claude Code chats need one restart for the new set.
Add `--notify-open` if the owner also wants a one-time notice in already open local Codex app-server chats.

Run `malak recipe agents --remove` to remove the installed skill and
reminders. `malak uninstall` removes them too.

`malak upgrade` refreshes the installed integration if its skill or hook definitions changed.
With the Codex integration installed, open Codex app-server threads receive the upgrade notice.
If the hooks changed, restart existing Claude Code chats or review the hooks in Codex.

## 3. Start the lead watcher

Start this command in the background before you launch the test worker.
It follows the lead inbox, questions, orders and stuck workers.
Without the watcher, the lead does not see reports, questions and syncs from workers, sub-agents and other lead agents.

```sh
malak --board "$board" mailbox --plain --for lead --next
```

Set `MALAK_SEAT` in the watcher command itself.
In Claude Code, use background Bash.
In Codex, start the command with a short yield.
Keep the command session ID.
Check its output as you work.

The watcher exits after new waiting lead mail, a new message from another participant, or a due reminder.
It remembers shown messages across runs.
It repeats unacknowledged lead mail at most once an hour.
Review open owner questions with `malak --board "$board" mailbox --questions`.
Handle the watcher output and acknowledge lead messages.
Run the command again.

The watcher reconnects through a brief board restart.

To stay awake inside the host's own loop, run the watcher once per tick:

```sh
malak --board "$board" mailbox --plain --for lead --next --timeout 60
```

In Claude Code, run it from `/loop` (dynamic) with a tick of two to five minutes.
In the Codex App, make an automation that runs the same command.
At each tick, handle the command output and acknowledge lead messages.
Then go idle.
The reminder counts a lead as watching if its last tick started or ended within ten minutes.

For continuous output in a terminal, use
`malak --board "$board" mailbox --plain --for lead`.

If your tool cannot keep a background command active, poll at the start of each turn and after each step.
Use the same seat and board name as above.

```sh
malak --board "$board" read --wait 60 lead questions
```

Before action, read the orders marked `in force` with `malak --board "$board" mailbox --orders`.
Check again when a new order arrives.
Handle lead messages in order.
Acknowledge through the last message you handled.
Use that message's creation and position.
On takeover, the read shows the unacknowledged messages.

```sh
malak --board "$board" read lead
malak --board "$board" ack --creation CREATION lead POSITION
```

## 4. Test a worker message

`worker-start` and `queue` refuse if no lead watcher runs on that board.
Scripts and tests can pass `--no-watcher`.
`worker-start --brief FILE` posts a task to the worker's inbox.
Workers need access to the board's Unix socket and their own seat file.
Claude Code and Codex hooks deliver it at session start.
The command's prompt does not need to repeat the brief.
Use a short shell worker to read the inbox explicitly and post a report as a delivery check.

```sh
test_worker="setup-check-$(date +%s)"
test_dir=$(mktemp -d)
printf 'Test files %s\n' "$test_dir"
printf '%s\n' 'Malak setup test. Please reply.' > "$test_dir/brief"
cat > "$test_dir/worker.sh" <<'SH'
set -eu
message=$(malak --board "$MALAK_SETUP_BOARD" read --ack "$MALAK_TASK_INBOX")
printf '%s\n' "$message" | grep -Fq 'Malak setup test. Please reply.'
printf '%s\n' 'Malak setup test. Worker received its message.'
SH
MALAK_SETUP_BOARD="$board" malak --board "$board" recipe worker-start "$test_worker" \
    --detach --brief "$test_dir/brief" -- sh "$test_dir/worker.sh"
malak --board "$board" recipe await "$test_worker" --timeout 30s
malak --board "$board" recipe workers "$test_worker"
```

Confirm that `Worker received its message.` appears in the report.
The launch output includes the worker's inbox, process group, and commands to follow and stop it.
Keep the test files path and the worker's ID from `to/ID` for cleanup.

## 5. Ask the owner a test question

Use the question tool with the hooks installed on a single lead board.
Alternatively, run `recipe ask` before you write the question in chat.
If this chat leads several boards, pass the intended board explicitly to `recipe ask`.

```sh
printf '%s\n' 'Which check should the Malak setup test use?' |
    malak --board "$board" recipe ask --blocks 'the test handoff' --option 'delivery' \
        --option 'visibility' --recommend 'delivery'
malak --board "$board" mailbox --questions
```

Expect a question receipt and the question under **For the owner**.
When the watcher shows a question you posted for the owner, ask it in chat immediately.
Do the same for a worker's question that only the owner can answer.
Include the options and recommendation.
The owner can also see their questions at the top of `malak mailbox`.
Record the owner's reply with the question's position from the watcher or receipt.

```sh
printf '%s\n' 'Owner, in chat at HH:MM: "…"' |
    malak --board "$board" recipe answer questions POSITION
```

## 6. Try an urgent notification

If a question is urgent and blocks work, post it on `questions`.
Try to get the owner's attention through your agent tool's notification feature.
If available, test a notification with this text:
“Malak setup test. The question is at the top of your mailbox.”

In a noninteractive session, describe what you would try in an interactive chat.
Continue the setup in either case.
Include one line about the test notification in your final reply.
Say what you tried, what you would try, or that your tool has no notification feature.

## 7. Set a test order

```sh
printf '%s\n' 'For this setup test, the lead may choose which test check to run.' |
    malak --board "$board" recipe order --for 10m
malak --board "$board" mailbox --orders
```

Expect an order receipt and an active order with that scope.
Tell the owner they can see it in the Orders tab of `malak mailbox`.
They can also use `malak --board "$board" mailbox --orders`.

## 8. Clean up and explain what the owner saw

Use the worker name.
Replace `ID` with the worker ID from step 4.
Replace `TEST_DIR` with the test files path from step 4.

```sh
malak --board "$board" revoke "$test_worker"
malak --board "$board" board status ID
rm -f "TEST_DIR/brief" "TEST_DIR/worker.sh"
rmdir "TEST_DIR"
```

Expect revocation of the test worker.
`revoke` also accepts the ID.
The ID is necessary if several active participants have the same name.
Use `worker-start NAME --again` to retire an earlier enrolment after its launcher exits.
Keep the board and your watcher active for the rest of the session.
If you poll, continue the poll in step 3.

Explain how Malak helps the owner's project in a few plain lines.
Use what you saw in the project and test.
Explain how the owner can see delegated work, read worker replies, and answer questions that block work.
Describe how they can set the scope for decisions while they are away.
Tell them how you received the test reply.
