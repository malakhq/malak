# CLI caller policy

Participant selection and owner operations share one native rule in `cli/caller_policy.rs`.
Participant selection is first match: `--seat PATH`, `MALAK_SEAT`, then the
selected board’s lead seat only for its bound lead session. Otherwise the CLI
refuses with `which seat are you? use --seat`. Explicit or inherited invalid
files never fall back. A seat belongs to one board; another `--board` or
`--config` is refused, naming both boards. The environment stays per process.
For foreign `get` and `read`, a lead home seat resolves only its own recorded
T3/T4 reader seat; that path never sends or acknowledges. Subs and directly
selected owner reader seats remain board-local. The owner mailbox keeps each
board’s own reader leased to its mailbox process.
Peer sends are a separate client convention: an active lead uses its own
registered T4 seat to post notes on the organisation's top-board `peers`
channel. Mention and rate checks live in that client layer. Recipients publish
pointer notices only on their own home board; no foreign lead writer is opened.
`MALAK_HANDOVER` and `--handover` are refused with the new spelling.
`malak upgrade` renames existing seat files and client path records, and updates
only generated agent configuration proven by Malak’s installation manifest.
Discovery covers Malak-managed directories and paths referenced by its client
registries or managed agent configuration. An unrecorded external `.handover`
file remains usable by its explicit `--seat PATH`; rename it to `.seat` or pass
it with `--seat`. Upgrade does not scan the home directory or launch-audit argv.
The core `HandoverFile`/`HandoverTarget` types and owner-wire field names retain
their spelling; these are separate from the client selection policy.

Raw enrol, grant, revoke, release, rekey, reissue, channel creation/removal,
trim, board start/stop/status, tail, offline recovery and the enrolment recipes
use it. A bound lead acts on its own board and its own subs. Changing the
lead's key or grant and organisation owner transactions require the unseated
owner at a terminal. The CLI makes board start/stop, upgrade and uninstall
owner-only. An unseated owner starts a brand-new board with no state, or upgrades
with no running boards, without a prompt. Existing-board starts, stopping running
boards, upgrades while any board is running, and uninstall require typed terminal
confirmation. `--yes` is accepted but grants no authority. Every target of `board stop --all`
is checked before any board is stopped. A held Seat cannot become the owner
by opening a terminal or clearing its seat environment. For offline boards,
capture reads the saved session claims through a read-only journal snapshot,
using the same native PID and start time as live STATUS. An active stored
binding retains the participant's caller attribution and scope, so clearing
`MALAK_SEAT` cannot authorise recovery. Torn, changing, unreadable or undecodable
claim state is unknown: changing owner commands refuse fallback, naming the
board and advising a board start or a terminal not bound to a seat. A genuinely
unseated owner can still confirm recovery when the complete snapshot proves
there is no matching active binding. Inspection takes no board or store
ownership, locks no files and changes no stored bytes or generations. It grants
no custody; its answer can be stale by the time it returns. A readable journal
without a complete first run is classified as never ran: no session enrolment
can have happened, and the unseated owner proceeds under the existing typed
confirmation rules without an extra flag. A selected seat still refuses owner
fallback. Accepted limit: truncating a journal back to before its first run is
indistinguishable from interrupted initialization and is treated as never ran.
`recover --claims-unknown` and `board start --claims-unknown` offer an explicit
owner escape for that board: the owner must type its name at a terminal, and
the audit records `claims-unknown recovery` or `claims-unknown resume` with the
captured caller. A selected seat or a proven native binding refuses the flag
outright. This escape relies on the same-user trust limit described below;
when claims cannot be proven, typed confirmation cannot establish that a
same-user caller is unseated. The flag does not bypass journal or store checks.
The explicit `reissue` command also calls the shared check: a bound
lead may reissue its own subs, while reissuing `lead` is owner-only. Each allowed
or refused request records its caller. Registered reader grants must still
match their complete template.
An owner-confirmed adopt recipe carries its single-use registration
permit into REISSUE. The child resolves the existing ID to that same permitted
name, board and reader classification, then consumes the existing permit through
the shared checker. A registration permit cannot reissue the lead.
The board protocol and owner-door credentials are unchanged: same-user raw
owner-wire clients remain trusted and can bypass CLI policy. Actual owner
credential isolation needs separate users or sandboxes.

A handler calls `capture(target, explicit_seat, command)`, constructs `Request`,
and calls `check(caller, request)` before owner access. Scope is chosen by the
handler: `OwnBoardAndSubs`, `OwnerOnly`, or `ExistingTopLead`. Capture considers
an explicit/inherited Seat first, then native bound participant sessions; it
never reads another participant's credential. It checks the selected key's
public fingerprint and board pin against owner status without claiming it.
An invalid Seat refuses owner fallback. A lead acts only on its own board; a
sub has no owner scope. A held Seat cannot become an owner by opening a TTY.
An unseated owner must type the handler's confirmation for a changing
operation, subject to the existing start/stop/upgrade exceptions.
Declared read-only operations require no terminal input.

`check` audits both outcomes in private `state/launches/attempts.jsonl` under a
file lock. `[board.caller_policy] audit_lock_timeout_ms = 3000` bounds lock
acquisition for native writers, recipe writers and audit readers; the accepted
range is 1–60000 milliseconds. If it expires, the command fails closed with
`audit record busy`, the audit file path and `try again or stop that process`.
On Linux, `/proc/locks` supplies the holder PID when available; macOS's flock
interface does not expose that PID. The command never proceeds without its audit.

Writers serialize the complete record before locking. The exclusive lock covers
only the append and sync, including a leading newline if a killed writer left an
unterminated fragment. The file stays append-only: earlier bytes and the damaged
fragment remain. Readers hold a bounded shared lock only to snapshot the file,
then unlock before parsing. `recipe workers --who` skips unreadable lines and
reports their count and audit path on stderr, for both text and JSON output.

The caller snapshot includes native PID/start time, held participant
and home board, current directory and command. Recipe preflight passes that
snapshot into launch records before detached launchers lose their ancestry.
Requests before a state directory exists and account-wide actions use the
private `MALAK_BOARD_HOME/launches/attempts.jsonl` instead (default board home:
`~/.malak`). The audit directory is created without creating board state, so a
refusal cannot consume the fresh-state exception. The successful
unprompted start atomically reserves its absent state before starting it.
The existing accepted-claim notice is enriched by its exact ID from the local
owner-only record, without editing its body. The same caller accompanies the
lead-authored `started` rail event. `recipe workers --who NAME` returns the
record and attempts, including refused starts with no participant ID.

The home board is identified by `home_board_id`, the board's pinned public key
in 64 lowercase hexadecimal characters. `home_board` and `home_config` retain
the roster's registered label and config path for the owner. Opening the same
board through a second config retains its role, limits, reader recovery and
provenance. Roster membership uses recorded board IDs; config paths locate
boards. Reader permits also pin existing receiving boards by ID, so an alias
uses the same registration allowance.

`check_enrol` uses the same policy and can consume a previously confirmed recipe
permit. It is not an environment-variable exemption: the environment only names
a private file, whose stored canonical path, native session, live issuing PID
and start time, expiry, participant/role, board and single-use state are checked.
A compound owner run prints its finite role-by-board plan before confirmation,
then mints one permit per reader role, usable once per named receiving board.
Every inspection/use/refusal is audited. Permits disappear when the issuing run
ends. The maximum interrupted-run lifetime is `[board.caller_policy]
reader_permit_minutes = 10`, accepted range 1–60 minutes.

The automatic owner mailbox reader has a separate, narrow native scope. The
mailbox captures its owner caller before creating any readers: an inherited
seat or seat file, or a bound lead/sub session on any discovered board,
refuses this authorisation even if `MALAK_SEAT` was cleared. Existing
participant mailbox views and explicit agent watchers keep their own seats.
An unseated owner's mailbox needs no terminal confirmation for its exact
read-only reader: GET on all channels and READ on calls, questions, briefs and
rail. Its in-memory authorisation is bound to that mailbox PID/start time,
the board's pin and the mailbox's own private registry row. It permits only
that row's reader enrolment, grant, rekey and release. Each action checks the
scope and records its original caller. A live multi-board view passes the same
owner authorisation to its board watchers; its own subsequently attached readers
do not become authority for ordinary owner commands. Native reader enrolment
uses the same activation-before-classification locks as CLI ENROL. There is no
generic `--reader-seat` or environment exemption.

The owner-written roster separately authorises an active lead to replace only
its own prior T3/T4 seats when lead-up binds its new session. The shared module
checks the active roster entry, exact old receiving-board ID/name, old revocation
and the new bound lead session before issuing a one-target permit. It audits
the authorising roster row. It cannot add another reader or restore a removed
lead. Planned reader IDs retain an exact T3/T4/candidate final-grant constraint
across REKEY. Initial reader ENROL has no grant; failed GRANT revokes the new ID
and removes its seat, retaining the roster cleanup identity.

Every CLI enrol takes the organisation activation lock first, then the receiving
board's reader-seats registry lock, through enrol/classification. Standalone
boards use their own activation lock. Activation accounting consults reader IDs
only after taking activation. Python roster mutations release activation before
calling child enrol commands. A focused integration case holds activation and
verifies both ordinary and reader enrol leave the registry unlocked while waiting.

Test owner actors run beneath a separate native helper, with PTY stdin for typed
confirmation. Clearing a seat from an already-bound test process does not
create an owner. Refusal cases retain their actual inherited Seat and input.

## Owner command effects

Declared read-only owner operations
need no typed confirmation.
The classification is local CLI policy, independent of caller scope. Existing
caller audits still record successful and refused reads;
no participant, channel, acknowledgement or lifecycle record is added by them.
A held seat keeps its existing precedence and refusals. No flag grants authority.

| Owner entry point | Effect | Owner confirmation / evidence |
| --- | --- | --- |
| `board status [TARGET]` | Read-only | No prompt; owner STATUS only. |
| `tail [CHANNEL]` | Read-only | No prompt; subscribes to owner events. |
| `recipe __board-status` | Read-only | No prompt; existing caller-scoped metadata filtering remains. |
| `board start` (foreground or `--detach`) | Changes | Existing state prompts; absent state keeps the atomic fresh-start exception. |
| `board stop` (selected or `--all`) | Changes | Running boards prompt; all targets are checked before any stop. |
| `rekey` | Changes | Individual form retains board-name confirmation; aggregate/lead form is unseated owner-only and types `rekey` once for the exact plan. |
| `release` | Changes | Existing target-name prompt; releases a session claim. |
| `revoke` | Changes | Individual form retains board-name confirmation; `--everywhere` and `--stop-sessions` require the unseated owner to type `revoke` once. |
| `channel create` | Changes | Existing prompt; creates a channel. |
| `channel remove` | Changes | Existing prompt; removes a channel. |
| `trim` | Changes | Existing prompt; discards earlier history. |
| `grant` | Changes | Existing prompt; replaces a grant. |
| `recover` inspection | Changes | Existing prompt: `look_recovery` takes a repair claim; Markdown `take(Repair)` advances and writes `.owner` generation, and may create the store directory. It returns an in-memory plan but is not a read-only store open. |
| `recover --apply` / `--withdraw` | Changes | Existing prompt; changes repair/journal state. |
| `recipe __board-config NAME --create` (`create board`) | Changes | Existing prompt; writes configuration. |
| `enrol` | Changes | Existing prompt; enrols a participant and writes its seat. |
| `reissue` | Changes | Existing prompt; reissues a participant's key/grant/session. |
| `upgrade` | Changes | No prompt only with no running boards, no held seat and no `--rekey`; rotation always requires typed `upgrade`. `--rekey --dry-run` is read-only; the ordinary upgrade preview retains its existing owner prompt. |
| `uninstall` (including `--dry-run`) | Changes | Existing `uninstall` prompt and account preflight remain; dry-run does not bypass its operation policy. |
| Private `upgrade finish` | Changes | Existing confirmation or exact checked child continuation. |
| `recipe lead-up`, `adopt`, `worker-start`, `queue` | Changes | Existing recipe confirmation/role plan; registration, seats or launch state change. |
| `recipe org setup`, `add-lead`, `remove-lead`, `reseat` | Changes | Existing owner confirmation; writes roster/seats. |
| `recipe top add`, `switch` | Changes | Existing candidate-name confirmation; changes seats/active lead. |
| `recipe demo`, `demo --remove` | Changes | Existing planned-run/removal confirmation; creates or removes a demo board. |
| `recipe org trim` | Changes | Existing exact-cut confirmation; trims rail and saves lifecycle links. |
| Private worker-exit authorisation/report | Changes | Existing check or exact permit; writes continuation/report state. |
| Private own-roster-reader retirement | Changes | Existing checked home-lead scope/continuation; revokes a prior reader. |

The typed `Operation` entries declare each `command` / `command_with` name
and effect together. The list macro requires both, and its inventory test visits
every entry. Other `Request` constructors must supply an `Effect` explicitly;
there is no default, no deserialised effect and no argument-based inference.
The first fifteen rows cover all `command` / `command_with` entry points.
Other rows cover requests reaching `check_confirmation` through `check`, plus
the account preflight/confirmation path. Private audit/permit helpers do not
supply additional interactive exceptions. The automatic owner mailbox reader
retains its separate existing narrow native authority; it does not use
`check_confirmation` or authorise ordinary owner commands. `board list` and
participant verbs do not enter this owner confirmation path.

## Launch completion records

Private `state/launches/ID.json` records keep the first result in `report` when
the launcher can verify the full original, or `report_receipt` when an unbound
detached/owner launcher has only its authenticated worker SEND receipt.
`completed_at_ns` records when that first receipt was saved. Resume runs keep
the first result and use `last_report` or `last_report_receipt` for the latest
report. These fields grant no participant authority.

The real bound lead resolves receipts through its own Seat for `await`, queue
handoff and lifecycle publication. It requires the same ID, channel creation
and position and a proven report from that exact worker. Queue deadlines use
the fetched original's server `sent_at`, never local `completed_at_ns`.
A pending receipt survives a board outage so the lead can decide its timestamp
after reconnecting; it never releases a dependency without that verification.
Detached launchers do not GET through a lead credential after losing their
calling ancestry.

## Planned demo API

`caller.authorise(planned_config, "demo", "demo", command, owner=True,
confirmation="start demo", planned_root=private_root, plan=plan)` accepts a
missing config inside an existing, canonical, owner-only directory. The config
and its board directory must be new (the private root itself may already exist).
The caller is checked and the confirmation audited before any board files are
created. The plan has exactly five distinct worker names/roles and one reader
role `owner`, named `owner-reader`, all naming that one config. It is displayed
before the owner types. The result includes the original `caller`, `permits`
keyed by those roles plus `cleanup`, and `planned_root`/`control` paths. Only
audit and private control files are created during authorisation. A held Seat
cannot confirm as owner.

The startup child selects the cleanup permit through `MALAK_CALLER_PERMIT` for
one exact start of that new, confined board; it cannot start an existing board
or change lead-account/seat arguments. After starting the board, call
`caller.bind_created(config, proof["permits"]["cleanup"])`. It returns
`{"bound": true, "config": ...}` and records the board public key. State and
sockets must be inside the new board directory; a pre-existing credential or a
changed board key is refused. Each registration permit is usable once, only
for its planned name and board. `caller.use_reader(config, role)` selects its
permit through `MALAK_CALLER_PERMIT`; despite its historic name it also selects
worker registration permits. Ordinary ENROL starts empty or with `lead:send`;
the native completion records the issued ID/seat and installs the existing
worker-access grant and relay/probe channels. The owner reader uses one atomic
ENROL with `--reader-seat` and exactly `**:get`, plus `read` on `questions`,
`calls`, `briefs` and `rail`; rule order does not matter. It never needs SEND,
ACK or a later GRANT.

`caller.authorise_launch(config, name, participant_id, registration_permit,
command)` returns `token`, `env` containing `MALAK_OWNER_LAUNCH_TOKEN`,
`participant_id` and the original `caller`. `command` is the exact full Malak
argv: absolute executable, `--config CONFIG recipe worker-start NAME`,
`--unbound --detach`, other allowed flags, `--`, and the worker command. One
launch token can be minted for an ID enrolled by that registration permit.
Detached worker-start consumes it once before detaching; another ID, changed
command, `--brief`, queue, prepared work and replay are refused. It expires with
the original native run/session, with the same ten-minute default maximum.
The child gets authority `owner launch`, its enrolled ID and its own seat.
It skips lead-side preparation, records the original caller, and records its
authenticated report receipt without opening the lead credential. The native
demo lead posts each task with its own Seat.

`caller.cleanup(config, cleanup_permit, participant_ids=(), stop=False)` returns
`revoked` IDs and `stopped`. It permits only IDs this run enrolled (the workers
and owner reader) and the board whose public key was bound by this run. It
remains usable after the supervisor binds its read-only Seat, while the original
run/session is live. Another ID or board is refused. `caller.close(config,
cleanup_permit)` expires and removes the private token files and returns
`{"closed": true}`; call it after cleanup and before deleting board files,
including for `--keep`. Planned runs start before a board config exists, so use
the shipped ten-minute maximum. Every allowed or refused checked action is
audited. These are local private recipe bridges, not new owner-wire authority.


## Scoped recipe metadata

The private `recipe __board-status` bridge authenticates the selected Seat or
native binding and returns only that participant and channels its grant reaches.
A bound home lead retains its own board and sub metadata. A foreign home key
never substitutes for a receiving reader Seat. The bridge opens only that
caller's recorded receiving reader, validates its pin and authentication, and
filters by its grant without publishing lifecycle facts. An active owner-written roster
also permits inspection of the exact old reader rows that the lead may replace;
it does not expose other participants or a foreign channel inventory. Channel
reader counters are filtered to returned participant IDs. The bridge audits its
caller and cannot issue mutations. Board-list counts use this scoped view too.

## Compound operations

A confirmed compound recipe displays its finite child plan before the owner
types. Private action permits bind the original caller, native session and live
run to an operation, receiving board, participant and exact grant/channel/run
parameters. They use the existing `reader_permit_minutes` limit. A different
board, participant, changed parameters, expired run or replay is refused. New
IDs in a displayed registration plan are bound to the ID the native enrolment
actually issued. Only its exact stock final grant, any declared additional
adoption grants, helper channels and cleanup revoke are permitted. Additional
grants are displayed before confirmation; reader templates stay exact. These
tokens are removed from worker command environments.
They are private CLI continuations, not owner-wire capabilities or an environment
variable exemption.

A launcher receives only its own worker's exit-report continuation, bound to its
native PID/start time, result path and trace. It stays pending while that exact
launcher lives, so a long-running job can still report. The first report attempt
starts the fixed `reader_permit_minutes` window and fixes the exit status;
retries cannot restart the window. Generic compound actions keep issuance-time
expiry. A connection failure leaves that same logical report pending for the
existing bounded retry loop; it cannot change the report's parameters. A saved
receipt can be returned without replaying an owner operation. Every attempt keeps
the original caller. The board's reserved lifecycle ID supplies report retry
identity; no wire or journal format is changed.

For `org trim`, the native retention host captures the caller before opening
reading seats. An unseated terminal owner uses its own narrow automatic reader
leases on pinned roster boards, computes and displays exact rail creation and
position cuts, confirms once, and consumes those single-use trim permits. The
leases stay live through execution and close afterward. A bound lead trims its
own board. Retention uses the existing publication-history lock and saves only
authenticated lifecycle source links before their rail copies are trimmed.
No path borrows a lead key or gives a T3 reader mutation authority.

## Message authority

A message body cannot generate reissue metadata or a notice deduplication key.
Those require a proven board lifecycle identity matching its sender and named
participant. CLI and MCP views share the check.

Orders require the proven lead and kind `note`, the exact kind emitted by
`recipe order`. Their `Until` time, or the existing eight-hour default, still
applies. Other message kinds are information. Withdrawal and scope checks are
deferred; no new syntax or matching rule is introduced.

Aggregate credential plans use the same held-seat/native-binding check before
inventory. A successful dry run writes no audit or cleanup state; refusals still
record caller evidence. Each changed board gets caller audit and a fixed owner
rail credential event. Unknown inventories are shown and skipped; an execution
failure stops later boards and retains exact completed-step output. Public
`state/managed-seats.json` indexes only issued ID/path/fingerprint; private
`state/rekey-progress.json` records pending publication without secret bytes.
Both files remain private to the owner despite containing only public metadata.

`[board.caller_policy] stop_sessions_grace_ms = 10000` sets one total grace
window after SIGTERM has been sent to all selected processes; the accepted range
is 1..120000 milliseconds. No SIGKILL follows the window. PID/start-time and
same-user checks are repeated immediately before signalling; the caller and
ancestors are protected. Unknown legacy start times are reported and skipped.
