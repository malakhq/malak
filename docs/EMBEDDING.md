# Embedding a Malak board

A Rust program can run a Malak board inside itself.
The program owns the board and gives each participant a handle.
It needs no socket, command line or second process.
It uses the same router and authority rules as the `malak` command.

There is no stability promise until 1.0. [`public-api.txt`](public-api.txt)
lists the exact public API, and [CHANGELOG.md](../CHANGELOG.md) lists each
change to it.

## Add the crate

Disable the default features to build only the board.

```toml
[dependencies]
malak = { version = "0.1", default-features = false }
```

| Feature | Adds |
|---|---|
| `markdown` | The Markdown store and `malak::create_durable` / `malak::restart_durable` |
| `sqlite` | The SQLite store |
| `unix` | The Unix socket transport |
| `key` | The key mechanism |
| `cli` (default) | The `malak` command, mailbox screen and recipes, with all of the above |

The board with the memory store links to approximately 0.5 MB in a build optimised for size.
`scripts/board-size` measures it, and CI keeps it below a budget.
It needs no Python.

## The model

- `malak::in_memory()` starts a board and returns an `Owner`, the program's
  administrative capability.
- `owner.lead()` returns the lead's `Handle`. `owner.enrol(name, grant)` enrols a
  participant and returns its `Handle`. A grant says which channels the
  participant may send to, read, get from and acknowledge.
- A `Handle` has the four verbs: `send`, `read`, `get` and `ack`. Every call is
  checked against the caller's grant and the board's limits.
- A new board holds the lead's inbox, `lead`. Enrolment of a participant creates its inbox, `to/<id>`. Any other channel, such as `questions` or `orders`, you
  create with `owner.create_channel`. Delegation is a message on a channel.

## A lead and two helpers

[`crates/malak/examples/team.rs`](../crates/malak/examples/team.rs) runs the
whole flow in one process:

```sh
cargo run -p malak --example team --no-default-features
```

It follows these steps.

1. **Enrol.** Each helper gets a grant for `lead`, `questions` and, once it
   exists, its own inbox. A new participant's inbox name is known only after
   `enrol`, so the example adds the inbox rule with `owner.replace_grant`.
2. **Send.** The lead sends each helper a `Kind::Task` in its inbox.
3. **Read and ack.** A helper calls `read` with a wait, then `ack` with the
   message's `receipt.creation` and `receipt.position`. A read does not acknowledge a message; `ack` does.
4. **Report.** One helper sends a `Kind::Report` to `lead`.
5. **Ask.** The other helper sends a note to `questions`. The channel has to
   exist, so the program creates it first with `owner.create_channel`.
6. **Answer.** The lead replies on `questions` with a `reply_to` header that
   names the question's channel, creation and position. The helper finds it by
   that header.
7. **Stop.** `owner.status(None, None).run` names the board's run, and
   `owner.stop(run)` stops it and releases its store. The in-process board also ends when the program drops the `Owner` and every `Handle`.

The program asserts each result, and CI runs it. This keeps the guide consistent with the code.

## Durable boards

With the `markdown` feature, `malak::create_durable(folder, sync)` keeps the board's history in a private state folder.
`malak::restart_durable` verifies the witness and reopens the board.
The memory store keeps nothing across restarts.

## Your own store

The four layers are traits in `malak::layers`: `Store`, `Transport`, `Mechanism` and `Observer`.
`Owner::in_memory(store, limits)` and `Owner::create_durable` accept any `Store`.
A store implements five functions.
The router checks each grant and limit before it calls the store.
The store never checks them.

## Serve the board over a transport

With the `unix` feature, `malak::server::Server` accepts board links over any `Transport` and proves callers with any `Mechanism`.
It adds no layer.
The transport moves bytes, and the mechanism proves identity.
The router is the same one that the `malak` command runs.

1. `Server::create(store, limits, state, startup, mechanism, lead_uid)` creates a durable board and returns its `Owner` and the `Server`.
   `startup` names the owner, lead and general addresses and the destination for the lead's credentials.
2. `server.listen(entrance, transport, address, capacity)` starts one thread to accept links at an entrance.
   The server drops links beyond `capacity` or before `server.ready()`.
3. `server.ready()` lets the board serve the links that the listeners accept.
   `server.run()` blocks until the owner stops the board, a caller uses a `StopHandle`, or a listener fails.

[`examples/socket_board.rs`](../crates/malak/examples/socket_board.rs) serves a board over Unix sockets in approximately thirty lines.
`tests/layers.rs` serves one over an in-memory transport and a passphrase mechanism written outside the core.
`scripts/board-size` tracks the server's size.

## Connect to a served board

`malak::client::Client` is the other end of a served board.
`Client::connect(transport,
path, mechanism)` reads a seat file, connects to its address, performs the handshake and attaches.
Pass the seat's mechanism for a participant.
Pass `None` for the lead.
The client offers `send`, `read`, `get` and `ack` with the types that `Handle` uses.

Code for an in-process board can use a served board through a change to its connection setup.
A failed call closes the connection.
Connect again to continue.

[`examples/socket_client.rs`](../crates/malak/examples/socket_client.rs) attaches to the board that `socket_board` serves.
`tests/layers.rs` does the same over an in-memory transport and a passphrase mechanism.
Both ends use the public API.

## What is not public yet

The constructors that the server uses, `create_local` and the `Local*` types, stay
`#[doc(hidden)]`. The owner door has no public client: the `malak` command is its
client.

## Inbox addresses

The board resolves `to/NAME` and `to/ID` before it checks grants.
For example, `lead.send(SendRequest::note("to/worker", "request-1", b"Check this"))?` stores the message under that active worker's ID inbox.
`read`, `get`, `ack` and reply headers accept the same addresses.
Grants still match the resolved ID channel.

A name follows the active enrolment after a rerun.
An explicit ID still identifies the original history.
The board refuses unknown inboxes and creates no channel.
Nearby suggestions include only inboxes covered by the caller's send, read, get or ack grants.
