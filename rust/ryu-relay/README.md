# ryu-relay

Small WebSocket relay for Boundless Black 2 sessions: every player pushes their team as opaque JSON, the relay keeps
the last state per player per room, and one static page shows all the teams of a room side by side.

A member of the `rust/` Cargo workspace (edition 2024). GPL-3.0-or-later.

## Run

```bash
cargo run --release                 # listens on 0.0.0.0:7878
cargo run --release -- --bind 127.0.0.1:9000
```

Then open the page for a room:

```
http://localhost:7878/?room=main
```

The page is embedded in the binary (`static/index.html` via `include_str!`), so the relay is a single executable.
`GET /` serves it and `GET /ws` is the WebSocket.

## Protocol

A client sends `hello` first, then any number of `state` messages. Everything is a JSON object with a `type`.

Player joining a room:

```json
{"type": "hello", "room": "main", "player": "ana"}
```

Viewer joining the same room (the page does this — no `player`, so it receives snapshots only):

```json
{"type": "hello", "room": "main"}
```

The player's state. The payload is opaque: the relay stores the whole object, exactly as sent, and never interprets
`party`, `zone` or `badges` (that is the page's and the frontend's business). The page shows `name` (falling back to
`#species`) under the nickname `place` (falling back to the `zone` id), the held `item`, and "In battle" when `battle` is `true`; `ryu-desktop` reads the names from the ROM.

```json
{"type": "state", "zone": 443, "place": "Pueblo Ocre", "badges": 3, "battle": false,
 "party": [{"species": 25, "name": "Pikachu", "nickname": "Sparky", "level": 12, "hp": 30, "maxHp": 35, "item": "Oran Berry", "dead": false}]}
```

The relay answers every change with a snapshot to every client of the room, and one to a client right after it joins:

```json
{"type": "snapshot", "room": "main", "players": {"ana": {"type": "state", "zone": "Nacrene City", "...": "..."}}}
```

`players` holds the last state of every player that ever sent one, connected or not, so a disconnected player stays on
the page. Online state travels separately, broadcast on join and on leave, and sent to a page (or any client) that joins
without changing it, so a page opened later still sees who is online:

```json
{"type": "presence", "room": "main", "online": ["ana"]}
```

A player can message one other player of the same room:

```json
{"type": "to", "player": "beto", "body": {"offer": 3, "slot": 2}}
```

The relay stamps the sender from its `hello` (a client cannot choose its `from`) and sends the message to every live
connection of that player in the sender's room:

```json
{"type": "from", "player": "ana", "body": {"offer": 3, "slot": 2}}
```

`body` is any JSON value and is passed through unchanged. `to` messages are not stored (they never enter a snapshot or
change presence) and are never broadcast to the room. When nobody of that name is online in the room, the sender gets
the message back so it knows which one failed:

```json
{"type": "undelivered", "player": "beto", "body": {"offer": 3, "slot": 2}}
```

`to` before `hello`, from a viewer (a `hello` without `player`), with a missing, non-string or empty `player`, without a
`body`, or addressed to the sender itself is answered with an error.

A player also broadcasts its current position to the rest of the room:

```json
{"type": "pos", "pos": {"zone": 443, "x": 12.5, "y": 8.0, "facing": 1, "sprite": 240, "moving": true}}
```

The relay stamps `player` from the sender's `hello` and forwards the `pos` object unchanged to every other live
connection of the sender's room (not to the sender itself and never to another room). `pos` messages are not stored and
never enter a snapshot:

```json
{"type": "pos", "player": "ana", "pos": {"zone": 443, "x": 12.5, "y": 8.0, "facing": 1, "sprite": 240, "moving": true}}
```

`pos` before `hello`, from a viewer, or without an object `pos` is answered with an error.

A malformed message, `state` before `hello`, a second `hello`, or a `state` from a viewer is answered with an error and
the connection stays open:

```json
{"type": "error", "message": "send hello before state"}
```

## The page

`/?room=<id>` connects as a viewer and renders one card per player: level, HP bar, `dead` marked as a greyed crossed
out row (a `†` in the slot), `zone`, `badges`, and whether the player is online. Missing fields render as `—`.
Deaths are never linked between players: each player's `dead` flags are shown exactly as sent.

## Tests

```bash
cargo test                            # room unit tests + WebSocket integration tests
cargo clippy --all-targets -- -D warnings
```

`src/room.rs` is the pure hub (rooms, hello/state, snapshots, presence) with no I/O. `tests/relay.rs` starts the real
server on an ephemeral port and drives two clients with `tokio-tungstenite`, proving that a second player's state
reaches the first one.
