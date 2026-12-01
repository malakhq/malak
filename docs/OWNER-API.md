# Owner status and event JSON

`malak --config PATH board status --json` returns one JSON object.
`malak --config PATH tail --json [--channel PATTERN]` streams one JSON
object per line. Both authenticate at the local owner door with the
credentials in the board's private state directory. The participant door
does not offer either operation. The owner wire protocol represents the
same fields as CBOR, with `run` in the status reply header and the status records in its
payload. The CLI adds the status JSON version and the locally recorded
running board version to the envelope. Tail metadata is in the event header.

The CLI applies [the shared caller policy](CALLER-POLICY.md) before explicit
owner operations. A bound lead sees and controls its own board and subs; a sub
or another board's lead cannot obtain full STATUS or TAIL. Full owner power
requires an unseated owner at a terminal with typed confirmation. Upgrade and
uninstall cannot use `--yes` as owner proof. The CLI permits an unseated
owner to start a new board with no state or upgrade with no running boards
without a prompt. Starting an existing board, stopping running boards, upgrading
while any board is running, and uninstall require typed terminal confirmation;
a seated caller is refused for those operations. Every permitted/refused decision
records session PID/start time, held participant/home board, folder and command.
When a board is offline, native binding lookup reads its saved claims without
locking or changing the journal or store. A saved bound seat still refuses
owner fallback after `MALAK_SEAT` is cleared. Torn, changing or unreadable claims
refuse changing owner commands by default. A readable journal before its first
run keeps the existing typed owner startup rules. Recovery or board resume can use
`--claims-unknown` only with typed board-name confirmation and no selected or
proven bound seat; this audited escape relies on the same-user trust limit.

This is CLI policy. The owner wire protocol continues to trust possession of
the private owner credential under the same OS user. A handwritten raw
owner-wire client can bypass CLI checks. Keeping agents away from the owner door
and its credentials requires separate users or sandboxes.

A `tail` that receives a successful `STOP` event prints it and exits with status 0.

These shapes use `version: 1`. Fields may be added within a version.
Clients should accept unknown fields and event names. Positions and counters
are unsigned 64-bit integers. Run and creation IDs are lowercase hexadecimal
strings. `at_ms` is Unix epoch milliseconds.

## Upgrade notice owner operation

Board-generated lifecycle and notice IDs use the reserved `malak:` namespace.
Participant SEND refuses `malak:` and the legacy `claim-` prefix before storing
anything, including before retry lookup or channel creation. The board can
still retry its own messages with the same ID and receipt. Saved legacy claim
receipts retain their old ID across an upgrade.

`UPGRADE_NOTICE` and `CREDENTIAL_NOTICE` are the two fixed exceptions to the
rule that the owner door never writes messages. `UPGRADE_NOTICE` accepts the current `run`, `previous_build`,
`installed_build` and an optional `previous_entry` from the lead changelog.
Build IDs are distinct lowercase SHA-256 digests. `unknown` is accepted as
the previous build when its digest is unavailable.

The board posts a `note` to `lead` with both build IDs, the instruction to
re-read the Malak skill, and the relevant lines from its own changelog. The
stored sender is `owner` with ID `malakowner` and provenance from the owner
connection. Repeating the same request within the run uses the same message
ID. The owner door refuses requests for other destinations, caller-supplied
message content, and general `SEND`.

Malak can add guest-removal and legacy-review counts from its private
`upgrade/guest-removal.json` receipt. Its shape is `{"revoked_ids": [...],
"at": "RFC3339"}` and its mode is 0600. The notice uses a fixed template plus
counts; it includes no participant names, board content or agent text.
Messages in retired guest channels remain available under normal retention.
Retained channels continue to use normal board grants.

Reopening a board with a stored notice requires a build that recognizes the
owner sender in its journal.

`CREDENTIAL_NOTICE` accepts only `operation` (`rekey` or `revoke`), participant
`id` and current `name`, and `outcome` (`done` or `failed`). It posts the fixed
nonsecret credential-change record to `rail`, attributed to `malakowner` / owner
with provenance and native caller identity from the observed connection. It
accepts no free text or destination. A failed fixed notice is projected as a
red owner call, linked to its rail record; a later successful notice for the
same operation and participant clears it automatically. A participant-written
lookalike never raises that call. The reserved message ID includes public
participant state so an unchanged retry is deduplicated.

STATUS adds `credential_notice_supported: true` at the payload root. A missing
field means an older running board: aggregate credential changes skip it before
mutation. Upgrade can inventory that older board read-only and rotate it with
the installed new build while stopped. A board containing credential notices
requires a build recognizing owner records on `rail` when it is reopened.

## Fresh enrolment and explicit reissue

`ENROL` only creates a new participant. An active name is refused. A name held
by an ended or released participant is refused with a reason naming `REISSUE`;
its ID, grant, key and session are unchanged. Revoked names remain available
for a fresh participant with a new ID.

`REISSUE` accepts `id`, `fingerprint` (the expected current lowercase SHA-256
key fingerprint), `grant` (the complete replacement grant), `path` (an absolute
seat destination), and optional `session` (a running board-host PID).
Its body is empty. Success returns `path`; credentials never cross the socket.
A stale fingerprint is refused before a permission or key change. Under the
existing authority lock, the requested grant is saved before the replacement
key and optional session claim. An interruption can leave the requested grant
with the old key, or the new key with the requested grant; it cannot issue a
replacement with the old permissions. A failed seat write reports the
saved key change; recover using the current fingerprint. An unchanged repeat
with the old fingerprint is refused, like REKEY.

The CLI is `malak reissue NAME_OR_ID --grant PATTERN:ACTIONS --out SEAT
[--session PID] [--fingerprint EXPECTED] [--json]`. Repeat `--grant` for multiple
rules. With no explicit fingerprint, the CLI reads the current one first.
The shared caller policy allows the board's bound lead to reissue its own subs;
reissuing `lead` requires the unseated owner at a terminal. Allowed and refused
attempts record their caller in `state/launches/attempts.jsonl`. The owner wire
event is `REISSUE` with the actual connection's sender trace.

`REKEY` keeps its existing meaning: change the recorded ID's key/session while
preserving its grant. Owner-reader slots continue to reuse their recorded IDs
through REKEY. Adopt recipes use REISSUE when explicitly reusing an
existing participant; `worker-start --again` still revokes and enrols a new ID.

## Move or restore a local board

1. Stop the source board with `malak --config OLD_CONFIG board stop` and
   wait for it to exit. Keep the private state directory and its store
   together. The CLI stores Markdown and SQLite data inside `state`, so
   move the whole directory or restore it from one consistent backup.
2. Set `state` in the destination configuration to the new absolute path.
   Keep `socket_folder` at its original absolute path, including on a
   replacement machine. The destination must be able to bind that path
   under the board's account. Preserve the private file permissions and
   ownership, including Unix user IDs used to restrict access. If the
   lead seat is outside `state`, carry it along separately and update
   `MALAK_SEAT` if its file path changes.
3. Start with `malak --config NEW_CONFIG board start --detach`. Check it
   with `malak --config NEW_CONFIG board status`. The saved owner
   credential and participant seats still name the same sockets.

An owner command refuses a configuration whose `socket_folder` disagrees
with the saved owner credential. Starting an existing v0.1 board at a
different socket path is also refused. If the original path is unavailable,
a separate board at the new path requires a fresh state directory and new
participant enrolment.

Use the latest consistent backup. Restoring an older pair can bring back
revoked access and retired keys. If a restore rolls back authority, start
a fresh board and enrol participants again.

## Board status

```json
{
  "version": 1,
  "board_version": "0.1.2",
  "run": "00000000000000000000000000000001",
  "started_at_ms": 1795349000000,
  "layers": {"entrance": "local", "mechanism": "key", "store_durability": "synced"},
  "repair": null,
  "participants": [{
    "id": "lead", "name": "lead", "revoked": false,
    "grant": [null, [["**", 31]]],
    "fingerprint": null, "connections": 1,
    "enrolled_at_ms": 1795348000000, "grant_changed_at_ms": 1795348000000,
    "revoked_at_ms": null
  }],
  "channels": [{
    "name": "lead", "creation": "00000000000000000000000000000002",
    "floor": 1, "head": 12, "stopped": false, "readers": {"lead": 9}
  }]
}
```

- `board_version` is the running board's crate version or `null` when
  unavailable, including boards started by builds that predate version recording.
- `started_at_ms` identifies when this run started. Participant
  `enrolled_at_ms`, `grant_changed_at_ms` and `revoked_at_ms` are saved
  with the enrolment, grant change and revocation respectively. These
  values are Unix epoch milliseconds for display. A time can be null
  for a journal record written before the field existed. Revocation
  time is also null for an active participant.
- Derive canonical inbox names from the participant ID. The lead uses
  `lead` and other participants use `to/<id>`. An inbox may be absent.
  A participant is connected when its existing `connections` count is
  greater than zero. Count confirmed sends from the tail during the
  subscription.
- `channels[].readers` maps reader IDs to their last saved acknowledgements
  for this creation. An absent reader has no saved acknowledgement.
- `head` is the next assignable position. The retained positional backlog
  is `head - max(floor, ack + 1)`, saturating at zero and using zero for a
  missing ack. Positions that recovery marked void can fall within this
  range.
- With an optional target, status returns only the matching participant or
  channel. It still includes the run, layer and repair fields.

## Tail events

```json
{"version":1,"at_ms":1795350000000,"event":"stored","operation":"send","id":"lead","channel":"to/e314bd29556a40d9a500d976f8177ebf6","creation":"00000000000000000000000000000002","position":4,"kind":"task","outcome":"done","missed":0}
{"version":1,"at_ms":1795350001000,"event":"acked","operation":"ack","id":"lead","channel":"lead","creation":"00000000000000000000000000000002","position":10,"outcome":"done","missed":0}
{"version":1,"at_ms":1795350002000,"event":"denied","operation":"send","id":"e314bd29556a40d9a500d976f8177ebf6","channel":"lead","outcome":"unavailable","reason":"share_full (2 of 2 sender places, 512 of 1048576 sender bytes, 2 messages waiting for the reader). Wait for the reader, then retry with the same message ID.","count":1,"missed":0}
```

Every event has `version`, `event`, `at_ms` and `missed`. The remaining fields
appear when applicable. `id` is the acting participant or the participant
target of an owner action. `channel` identifies the destination for a send.
`creation` qualifies `position`. A store's `kind` is `task`, `note` or
`report`. An ack is emitted
when its saved cursor advances.

`stored` and `owner` events carry `sender_trace` with the same shape as
[message JSON](CLI-JSON.md#messages-and-read-summaries). The board gets these
details from the accepting transport. For an `owner` event the source is
the owner connection, while `id`, when present, is still the target participant.
`earlier_session` is available for a `stored` event when its sender's session
differs from the first session that sent a message as that participant in the run.

`outcome` is `done`, `refused`, `unavailable` or `not_supported`.
`reason` is an extensible string of up to 256 UTF-8 bytes. Existing reasons
can be human-readable. Consumers should display unfamiliar values and
escape them for the output medium. `denied` and `limit_hit` retain the
board's per-participant coalescing. `count` is the number of calls in the
batch, and the other fields describe the last call of that kind. If its
target channel could be validated, it appears as `channel`. A refusal at
a limit can contribute to both batches.

`missed` counts events dropped by the watcher queue since that watcher last
received an event. Refresh from status on a gap. A snapshot gives current
state, and the stream covers activity during the subscription. There is no
event replay. Use separate authenticated connections for a tail and status
requests. The owner tail provides no message bodies and no private keys.

When `malak board stop` succeeds, the board queues an owner event with
`operation: STOP`, `outcome: done` and the run ID as `target`. The board gives
all live tails one shared second to write their queued events to their
connections, then closes the connections even if a tail is still blocked.
The usual channel filters and queue limits apply during shutdown.

A viewer can optionally use the participant door for previews. Use the
participant's `MALAK_SEAT` for a normal `get` on the event's channel and
position. Display a short escaped preview only after a successful reply
whose creation matches the event or status entry. Omit previews when there
is no seat or the participant cannot retrieve the message.

The mailbox renders the saved cursor and retained position range even when
it cannot retrieve the message. Its sent count starts when the tail opens.
The full-screen view counts missed events explicitly and refreshes the
snapshot each second. The live renderer shows the board event time in UTC. An authorized
preview can supply the original timestamp for a waiting message.

`malak mailbox --who` shows the run start, enrolment, grant change,
revocation, last message and grant expiry in UTC. With a terminal it
updates as events arrive. With piped stdout it prints one roster. It
accepts `--for NAME`. The last-message column uses the latest store
observed from the participant during the subscription. For participants
with no observed store, it can look back through at most 200 positions per
channel. That lookup uses the participant seat and considers channels
the listed participant can send to and the viewer can get. Missing or
inaccessible times appear as a dash.

## CLI reader registration

The stock org/candidate and owner-reader registration code passes the
hidden CLI flag `enrol --reader-seat`. The CLI stores the resulting participant
ID in owner-only `state/reader-seats.json`; classification survives a restart
and REKEY of that ID, with no flag or other action required on REKEY. Revocation
retains the classification for audit.

An initial reader enrolment must fit a reader grant template. A later CLI
`grant` for a classified reader must fit one complete owner-reader, T3, T4, or
candidate template; it cannot combine candidate and T4 send permissions.
The owner reader gets read/get on calls, questions, briefs and rail, get-only
elsewhere; T3 is read/get-only; T4 and candidate sends/ACKs are restricted to
their complete templates. T4 sends on `lead`, `questions` and `top/leads`;
candidates send on `lead`, `questions` and `top/ramp`. T4 may ACK
`top/leads` and `top/ramp` (or legacy `cos/ramp`); both may ACK their own
inbox. Candidates cannot send on `top/leads` or ACK ramp channels.
A grant outside these templates revokes the seat and fails. Reader seats never
carry send on a sub's inbox or create permission.

This is local CLI policy for configurable active limits, not new wire authority.
Raw owner-wire clients bypass CLI classification; all underlying grants,
provenance and session checks still apply.
