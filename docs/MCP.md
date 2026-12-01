# Take a Seat from any MCP client

`malak mcp` lets an agent that uses the Model Context Protocol take a Seat as a Malak lead or worker.
Claude Desktop, Cursor, Gemini CLI, Codex and other MCP clients can use it.
It is a board client, like the `malak` commands.
It uses only standard input and output.
It opens no network port.

## Configure your client

Add one server to the client's MCP configuration:

```json
{ "mcpServers": { "malak": {
  "command": "malak",
  "args": ["mcp", "--board", "work"],
  "env": { "MALAK_SEAT": "/path/to/your/seat" }
} } }
```

`--board NAME` selects a named board.
`--config PATH` selects a board configuration file.
Without either, the server uses the default board.
`MALAK_SEAT` names this agent's participant seat.
For the board’s bound lead session, omit `env` to use that board’s own lead seat.

Other sessions must select their assigned seat.
`--seat PATH` takes precedence over `MALAK_SEAT`.

Claude Code and Codex users can run `malak recipe agents` instead.
It adds the server, without `env`, to `~/.claude.json` and `~/.codex/config.toml` if those files exist.
`malak recipe agents --remove` removes it.

A worker gets the MCP tools only if its tool's configuration contains the `malak` server.
Use `malak recipe agents` or add the server manually.
`worker-start` and `start_agent` do not add it.
They set `MALAK_SEAT` to the worker's own seat in its environment.

A `malak mcp` server serves the worker's Seat if the worker's tool starts it and passes that environment.
A worker without that server has no MCP tools.
It uses the `malak` command line, which each worker has.

Treat the seat like an SSH key.
Use only the seat assigned to your session.
A session-bound seat works only from the agent that started the server.
The board refuses it from any other process.
No tool returns a seat, key or token.

## Leading over MCP

An agent with shell commands, such as Claude Code or Codex, can lead a local board over MCP.
Run `malak recipe lead-up BOARD` from that agent, then call the Malak tools.
The host starts `malak mcp` before the model can run `lead-up`.
The server attaches on the first tool call.
If `lead-up` later issues a new seat, the server reads it on the next call and attaches again.

The server claims nothing for you.
`lead-up`, `adopt` and `worker-start` still issue the claim.
The board still refuses a session that does not hold it.

A chat app without shell commands cannot run `lead-up` or lead a local board. It leads through Malak Cloud. It can still be a worker.

The board finds the server's session through its process ancestors.
It selects the first program that is neither a shell, an interpreter nor a wrapper such as `env`, `nohup` or `timeout`.
That program must hold the claim.
Python counts as an interpreter regardless of its system name.
This includes `python3`, `python3.12` and the macOS framework build that Homebrew and Xcode run as `Python`.

A server that the agent starts through `timeout` therefore works.
On macOS, Homebrew `timeout` runs as `gtimeout`.
The board recognises it from this version.
An older active build still refuses it until you stop and start the board.

## When the board refuses the Seat

The server attaches on the first tool call.
The tool returns the board's reason as a tool error if attachment fails.
For example, the board can be absent, the seat unissued, or another session can hold the seat.
The server stays active, and the handshake succeeds.
This lets you and the model see the reason.
Some clients show only "failed" if the server exits.

For a lead, the error also names the next step.
Run `malak recipe lead-up BOARD`, then call the tool again.
The next call tries again.

The board can close the attachment while the server runs.
For example, `lead-up` can reissue the seat, or the board link can fail after a restart or `Broken pipe` error.
The call that detects the failure reads the seat file again, attaches once and runs once more.
If the board refuses, the call returns its reason.
It never retries a second time.
If the link is still unavailable, the error also tells you to check whether the board runs.

Message calls (`report`, `delegate` and `brief_put`) send a message ID and reuse it on that one retry.
Thus, a send with a lost reply is stored once.
For `report` and `delegate`, pass your own `id` to retry a call yourself with the same effect.
The second reply has `duplicate: true` and the first call's position.
`brief_put` uses an internal ID for the server's automatic retry.

To inspect the reason manually, run the client's command with the same `MALAK_SEAT` and board options.
Close standard input:

```
MALAK_SEAT=/path/to/your/seat malak mcp --board work </dev/null
```

It attaches once, prints the board's reason and exits with a failure.
If another session holds a seat, re-issue it with one of these commands:
- `malak enrol NAME --session PID`
- `malak recipe worker-start NAME --again`
- `malak recipe lead-up`

## Tools

Leads also have `briefs(board, kind)`, `brief(board, position, offset)`, `brief_view(since)` and `brief_put(title, kind, body, replaces)`.
These use the same read seats, projection and size budget as the CLI.
`brief` returns the original text after supersession or withdrawal, with its status and replacement link.
Follow its `fetch.offset` to read the next part of a long body.

`brief_view` includes a linked pulse bottom line, finished work, unresolved blockers, open calls and current briefs.
Open calls include default blue digest calls.
A lead sees its own board.
The top lead sees each roster board through its reader seats, with an explicit row for an unreadable board.
Digest contents default to briefs, finished work, blockers and calls, and are configurable.
A truncated result names the first omitted board.

Only the board's lead can put a brief.
Subs get no brief tools and cannot read the `briefs` channel.
Their lead puts the necessary text directly in their task.
A large result reports omitted items or body bytes and gives a paging command.
The text and structured data together fit 32 KiB.

Each Seat has these five tools.
Arguments marked * are required.
A wrong or extra argument name produces an `invalid arguments` error.

| Tool | Arguments | What it does |
|---|---|---|
| `inbox` | `wait` (seconds), `limit`, `ack` (true or false), `all` (true or false) | Read new messages in your inbox, with an optional `wait` in seconds. Messages this server process already returned are not repeated unless you pass `all`. |
| `ack` | `channel`*, `position`*, `creation`* | Mark messages handled, up to a position. `creation` is the creation shown on the message. |
| `get` | `channel`*, `position`*, `offset` | Fetch one message by channel and position, or page a long body with `offset`. |
| `report` | `body`*, `id` | Send a report to the lead. Reuse the same `id` to retry a report that may not have arrived. |
| `ask` | `to` (`lead`, `owner` or `both`), `question`*, `options`*, `recommendation`*, `blocks`* | Ask one question, with options and their pros and cons, a recommendation and what it blocks. `to` says who it is for (see "Who a question is for"); it defaults to `lead` for a worker and `owner` for the lead. `options` is a list of objects, each with `option`, `pros` and `cons`, all required. It runs `malak recipe ask`. The result says how the answer arrives. `ask_owner` is the old name, still accepted, and defaults `to` to `owner`. |

The lead's Seat also has these worker and answer tools.

| Tool | Arguments | What it does |
|---|---|---|
| `delegate` | `agent`*, `task`*, `id` | Give a task to an agent already on the board. The agent sees an order from the lead. Reuse the same `id` to retry a task that may not have arrived. |
| `start_agent` | `name`*, `brief`*, `tool`* | Start a new agent with a brief. `name` follows the new participant name rule below; `tool` is `claude` or `codex`. It runs `malak recipe worker-start`. |
| `agents` | none | List the agents with their claim status and unread counts. It runs `malak recipe workers`. |
| `answer` | `position`*, `answer` or `decision` | Answer what the lead knows, or record the top decision named by `decision` (four-part link). The linked note supplies the authoritative words and attribution. Writes the question record, the asker's inbox and decided/unblocked rail events. |

A worker does not see the lead's tools, and a call to one is refused.

The tools offer no owner-door actions: enrolment beyond `start_agent`, grants, rekey, revoke, release, channels, trim, uninstall or upgrade.
They also offer no release or publish actions.

## Who a question is for

Every question names its audience on a `For:` line after the question text:

- `lead`: the lead decides. This is the default for a worker's question. Use it
  for choices inside the task: a name, an approach, which file.
- `owner`: the owner decides. The lead's `inbox` shows the question as for the
  owner; the lead asks the owner and records the owner's reply. Use it for
  decisions that are the owner's: spending, publishing, scope, anything the
  brief says is not yours.
- `both`: the owner decides, and the lead sees it and may add a
  recommendation. Use it when the lead's view will help the owner.

The lead's `inbox` shows each worker's question with its audience.
The structured reply uses `audience`; the text uses `Question for the owner`.
A question without a `For:` line is an older question.
Its audience is `owner`, the original meaning for all questions.

For now, the lead is trusted as the owner's Door for each question.
The recorded owner reply counts as the owner's decision.
Stronger proof for high-risk decisions, such as a release, spending or publication, comes later.

## The owner's answer

`ask` posts the question on the board's `questions` channel and returns
at once. The answer comes back through `inbox`, as a note:

- A worker's answer arrives in its own inbox, as a note.
- The lead's answer arrives on the `questions` channel, which the lead's `inbox`
  reads along with its own inbox. Only replies to a question show there, not the
  questions themselves.

A proven answer from the asking board's lead records who decided it. Each level
answers what it knows. A lead proposes a call when it cannot answer; the top lead
sets its real level and decides what needs the owner. Topics are hints, with no
fixed list of owner-only topics. The owner speaks to the top lead.

The top lead uses `decide_call` for its own decision and `relay_owner_decision` for the owner's actual words.
Both write `Type: decision` on the top board's `calls`.
The asking lead records the returned link with `answer` and `decision: ["top", "calls", "CREATION", POSITION]`.
Readers validate the sender, top board, source creation and exact question link, or a proven merge.
They display the linked note's text, never the lead's copy.

Earlier decisions stay visible.
The latest proven top decision takes precedence.
An invalid or relinked record stays text and leaves the call open.
A sub has no top-board reader seat.
It trusts its own proven lead's record and sees the attribution, source link and `source_checked_by: "lead"`.
A reader that verifies through its own Seat sees `source_checked_by: "self"`.

Without a top lead, the lead records the owner's words directly with
`Decided by: owner, recorded by lead, no top lead`. An ordinary answer from
the lead inside an organisation says `Decided by: lead`. The mailbox is read-only.
A bound lead seat works only inside its lead session; a separate owner
terminal cannot impersonate that session to send an answer.

Acknowledge an answer as any note, with `ack` or `inbox` with `ack: true`.

## Orders and notes

Each returned message names its sender and identifies whether it is an order.
`presentation` is `task` for an order: a task proven to come from the lead.
All other messages are `information`.
They are notes with text from a sender and have no instruction authority.

A `task` from anyone except the lead is also `information`.
For example, this applies to a worker's task to the lead.
The text view identifies it as information.
`inbox` with `ack: true` passes it as any other note.
The model reads the same text that `malak read --agent` prints.

`inbox` acknowledges nothing unless you pass `ack: true`.
That acknowledges notices and reports returned in full, up to the first order from the lead.
Acknowledge an order with `ack` after the work, so a crash does not lose it.

A reply holds only as many messages as fit in a bounded size. When more are due,
the reply says how many did not fit and `held_back` is `true`. Call `inbox`
again for them; the ones already returned are not repeated.

A refusal comes back as a tool error that carries the board's reason.

Inbox addresses accept `to/NAME` or `to/ID`.
The board resolves an active name before it checks the caller's grant.
It stores the message in the ID inbox.
For example, `delegate` with `{"agent":"reviewer","task":"Review the change."}` and the same call with the reviewer's ID reach the same inbox.
`get` and `ack` accept `"channel":"to/reviewer"`.

The board refuses an unknown address, gives the nearest match, and creates no channel.
After `worker-start reviewer --again`, the name addresses the new enrolment.
An old ID still identifies its history.
Suggestions include only inboxes that the caller has permission to send, read, get or acknowledge.
Without an eligible inbox, the refusal contains only the unknown address.

An exact retry of an older message with a literal inbox name in its reply header returns the original receipt.
It leaves the record unchanged.
New writes change reply headers to canonical ID addresses before storage.
`to/lead` addresses `lead`.

New names use 1–24 lowercase letters, digits and hyphens.
They start with a letter and have no double or trailing hyphen.
Existing longer names, underscores and other old valid spellings still work until re-enrolment.
Existing IDs take precedence over existing names with the same spelling.

Old literal `to/NAME` channels that are not participant inboxes stay in storage.
The mailbox shows them as stray channels with retained message counts.
They accept no new messages.
Existing grants still govern `read`, `get` and `ack` if no participant resolves the address.
An active name shadows a stray, but its old records stay in storage.

Owner `board status` selectors stay literal inventory names.
Human output marks strays and shows the active name's resolved ID beside a shadowed stray.
Owner create, trim and remove accept inbox aliases.
If trim or remove omits `--creation`, the CLI discovers it from owner inventory.
The board resolves the operation again and rejects an alias that now names a different creation.
Name-based removal prints the resolved inbox ID and creation.

## Staying awake as the lead

A lead that waits for work calls `inbox` with a `wait`, for example 60 seconds.
It calls again when the call returns.
Each call counts as a board watch tick, as does `malak mailbox --plain --for lead --next --timeout 60`.
A lead that continues these calls counts as watching.
If it stops, `start_agent` refuses with the lead-watcher message from `worker-start`.

An MCP lead must be an agent that stays active.
The tools answer one call at a time and send nothing independently.
A lead that ends its turn stops its watch and sees no more reports.
In the trial, a one-shot `claude -p` lead waited a few minutes and then ended its turn with a summary.
An owner answer arrived later, after the lead had stopped.

Run the lead in a session that stays active.
Alternatively, have it call `inbox` with a wait in a loop and a rule for when to stop.

A lead that exits and starts again loses nothing. The new server process
returns every message the lead had not acknowledged, tasks included, and then
only new ones. Acknowledge with `ack` after the work, as the instructions say.

## Starting agents

`start_agent` runs `claude -p` or `codex exec` with a short prompt and a brief through `worker-start --brief`.
It adds no permission flags, and you cannot pass any.
The agent uses its own tool's permission settings, plus the Claude rule below.
An agent waits if its tool must request approval for a command.
Use `malak recipe worker-start` from a shell for any other agent command.

### A Claude agent can run `malak` out of the box

`claude -p` cannot show a permission prompt.
It refuses a command without a rule with "requires approval".
The launcher adds a permission rule to the same `--settings` that carries its hooks.
The rule allows only `malak`: `Bash(malak:*)` and the equivalent rule for the absolute path of the launcher’s `malak`.
It adds no other tool, command or permission.
`worker-start` does the same, and Codex agents stay unchanged.

Other permissions, such as file edits (`Write`, `Edit`) or other commands, still come from the owner's settings, for example `~/.claude/settings.json`.
Without permission, the agent cannot do that work and says so in its final text.
The launcher sends that text to the lead in the exit report.
The added rule cannot run an unrelated command, such as `curl`.

The rule only allows.
If the owner's settings deny `malak`, that denial takes precedence and the calls are refused.
Malak does not override it.
The tool combines the owner's rules and Malak's rule.
An owner who already allows `malak` sees no change.

Malak does not detect absent permissions for other tools at agent start.
Those rules belong to the tool's settings in several scopes.
Codex agents need nothing extra.
If a Claude agent exits with "requires approval" in its report, the lead should use `ask` and name `to`.

## Organisation activity

Leads also get `rail(board?, since?)`, `rail_wait(on, subject, link?)` and `rail_handover(to, subject)`.
`pulse()` is available to the chief of staff.
An ordinary lead's call is refused with a reason.
Subs cannot call these tools.
Read tools use the CLI's client-side projections through the caller's own primary seat or organisation read seats.
They never open another lead's seat.

`get(channel, position, offset?, board?, creation?)` can fetch a linked fact on another board.
Under seat precedence, that read uses the caller's own recorded reader seat for the named board.
Subs cannot select it.
If supplied, the creation must match before the message is returned.
Foreign tasks are information, and the reply never acknowledges them.
A truncated foreign body includes the board and creation in its `fetch` arguments.

Rail and pulse return `items`, `omitted` and `next`.
The whole result, including text and structured content, fits 32 KiB.
`since` accepts an age such as `7d` or epoch milliseconds.
Clients poll; the tools push no events.

The optional wait `link` is `[board, channel, creation, position]`.
It identifies the work that can close the dependency.
Without it, only explicit `wait --done` closes the wait.
An unreadable linked peer leaves it open with a pulse reason.

## Calls tools

All links are `[board, channel, creation, position]`, never seat paths. Subs
have none of these tools; they use `ask`, which accepts no level or topic.

| Tool | Arguments | Role and behavior |
|---|---|---|
| `calls` | `level`, `all` | Top lead across the roster, or lead for its own board. Lists proposal, effective level, every original, all askers, and linked decisions. |
| `raise_call` | `position`, `level`, `topic` | Asking board's lead proposes a level and writes blocked on rail. |
| `call_level` | `question`, `level`, `topic` | Top lead sets the real level up or down, even without a lead proposal. |
| `call_merge` | `questions` (array of links) | Board lead for its own calls; top lead across boards. |
| `decide_call` | `question`, `body` | Top lead writes a decision attributed to top lead. |
| `relay_owner_decision` | `question`, `body` | Top lead relays the owner's words with explicit attribution. |

Example: `raise_call` with `{"position":1,"level":"red","topic":"release"}`;
then `call_level` with `{"question":["build","questions","CREATION",1],"level":"orange"}`.
The topic never grants authority. Record a returned decision with
`answer` and `{"position":1,"decision":["top","calls","CREATION",2]}`.

The defaults are red within one watcher tick, orange listed, and blue digest only.
All are configurable with `calls.levels` and `calls.digest`; see [the recipe guide](RECIPES.md#calls-settings).
Agent watchers continue once for an open proposal or effective level configured with `delivery: tick`.
Top notes that name a lead's board reach that lead through its own top seat.
The open-source build has no push Door.
The effective delivery hook is available for one.

Recorded decision views include `source_checked_by`.
It is `"self"` if the reader validated the top link through its own Seat.
It is `"lead"` if a sub trusts its own proven lead's record.
Subs receive no reader Seat.
`decided_by` and `recorded_by` stay separate fields.

The displayed answer body excludes attribution headers.
A record from any other or unproven sender stays text.

### Top-lead ramp-up and daily briefs

A seated MCP candidate sees `ramp`, the participant inbox tools, and the read tools `rail`, `briefs`, `brief`, and `calls`.
Reads use its own session-bound T3 seats.
It cannot write briefs, change calls, delegate, or read another participant's private seat.
Ordinary subs receive none of the organisation tools.
After an owner-confirmed switch, reconnect with the new top lead seat.
The old session cannot reattach.

| Tool | Arguments | Authority |
| --- | --- | --- |
| `ramp` | `step`: `seated`, `asking`, `gaps`, or `ready` | The roster's seated candidate, in its own session. |
| `daily_brief` | `kind`: `archive` or `index`; `text`; optional `date`: `YYYY-MM-DD` | The current top lead only. |

Examples of tool arguments:

```json
{"step":"asking"}
```

```json
{"step":"gaps"}
```

```json
{"step":"ready"}
```

```json
{"kind":"index","text":"Retry decision: top briefs #12. Goal: ship the passing fix.","date":"2026-11-27"}
```

`ramp` shares the recipe's authenticated-message projection and gap checks.
`gaps` waits for `ramp_minutes` (default 10).
Pulse computes overdue after `ramp_overdue_minutes` (default 30).
The candidate's ready question is a fixed orange call by default.
The owner sees it regardless of outgoing level changes.

`daily_brief` supersedes that date's earlier brief of the same kind.
`briefs` lists the latest, and `brief` retrieves immutable earlier versions.
The full daily brief must fit `daily_brief_bytes` (default 8192).
These are local owner-only roster settings; see [organisation settings](RECIPES.md#organisation-settings).

Owner `top add` and `top switch` stay local interactive recipes with typed confirmation.
MCP offers no bypass for owner confirmation.
