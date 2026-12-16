//! Relay client: sends this player's state to `ryu-relay` over a WebSocket.
//!
//! The emulator loop never waits on the network: it hands each new state to a background thread
//! through a channel. The thread connects, says `hello`, sends the latest state, and reconnects
//! with a growing delay when the relay goes away.

use std::io;
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::Message;
use tungstenite::stream::MaybeTlsStream;

/// How long one socket read waits before the loop looks at the outgoing queue again. Short: a
/// link battle sends about one packet a frame each way, so reads and writes must interleave.
const READ_TIMEOUT: Duration = Duration::from_millis(5);

/// How long the loop waits for something to send when nothing arrived.
const SEND_WAIT: Duration = Duration::from_millis(5);

/// At most this many messages are read before the loop sends what is queued (a busy room never
/// starves the writer).
const MAX_READS_PER_TURN: usize = 64;

/// At most this many queued messages are written before the loop reads again (a sustained
/// backlog never starves the room's incoming messages).
const MAX_WRITES_PER_TURN: usize = 256;

/// How long one socket write may take before the connection is judged dead.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How often an idle connection is pinged, so a connection the relay dropped is noticed.
const PING_EVERY: Duration = Duration::from_secs(15);

/// Where and as whom to connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayConfig {
    /// `ws://host:port/ws`.
    pub url: String,
    pub room: String,
    pub player: String,
}

/// One relay `to` message addressed to `player` with `body` unchanged.
pub fn to_message(player: &str, body: Value) -> String {
    json!({ "type": "to", "player": player, "body": body }).to_string()
}

/// One relay text that belongs to the trade engine: a `from` or `undelivered` envelope whose body
/// carries `{trade:{...}}`.
#[derive(Clone, Debug, PartialEq)]
pub enum RelayTrade {
    From { from: String, body: Value },
    Undelivered { player: String, body: Value },
}

/// One relay text that belongs to the battle session: a `from` or `undelivered` envelope whose
/// body carries `{battle:{...}}`.
#[derive(Clone, Debug, PartialEq)]
pub enum RelayBattle {
    From { from: String, body: Value },
    Undelivered { player: String, body: Value },
}

/// Where an incoming relay text goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// To the page unchanged (`snapshot`, `presence`, anything that is not a trade, battle or pos
    /// message).
    Page(String),
    /// To the trade engine.
    Trade(RelayTrade),
    /// To the battle runtime.
    Battle(RelayBattle),
    /// A relay `pos` broadcast for the shared world's ghost driver.
    Pos(crate::shared::pos::PosEnvelope),
}

/// The online names of a relay `presence` text, or `None` when the text is not a presence
/// message. Used by the shared world to end a friend's ghost as soon as presence says they left.
pub fn presence_online(text: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(text).ok()?;
    if value.get("type")?.as_str()? != "presence" {
        return None;
    }
    let online = value.get("online")?.as_array()?;
    Some(
        online
            .iter()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect(),
    )
}

/// One `world` status message: whether the shared world is on, whether the patched ROM made it
/// available, and which friends are shown now.
pub fn world_message(on: bool, available: bool, shown: &[String]) -> String {
    json!({ "type": "world", "on": on, "available": available, "shown": shown }).to_string()
}

/// Route an incoming relay text: `from`/`undelivered` bodies carrying `{trade:{...}}` go to the
/// trade engine, relay `pos` broadcasts go to the shared world, and everything else passes
/// through to the page unchanged.
pub fn classify_incoming(text: &str) -> Incoming {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        let kind = value.get("type").and_then(Value::as_str);
        if kind == Some("pos")
            && let Some(pos) = value.get("pos").and_then(crate::shared::pos::parse_pos)
            && let Some(player) = value.get("player").and_then(Value::as_str)
        {
            return Incoming::Pos(crate::shared::pos::PosEnvelope {
                player: player.to_string(),
                pos,
            });
        }
        let is_battle = value
            .get("body")
            .and_then(|body| body.get("battle"))
            .is_some_and(Value::is_object);
        if is_battle && matches!(kind, Some("from" | "undelivered")) {
            let player = value
                .get("player")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let body = value.get("body").cloned().unwrap_or(Value::Null);
            return Incoming::Battle(if kind == Some("from") {
                RelayBattle::From {
                    from: player,
                    body,
                }
            } else {
                RelayBattle::Undelivered { player, body }
            });
        }
        let is_trade = value
            .get("body")
            .and_then(|body| body.get("trade"))
            .is_some_and(Value::is_object);
        if is_trade && matches!(kind, Some("from" | "undelivered")) {
            let player = value
                .get("player")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let body = value.get("body").cloned().unwrap_or(Value::Null);
            return Incoming::Trade(if kind == Some("from") {
                RelayTrade::From {
                    from: player,
                    body,
                }
            } else {
                RelayTrade::Undelivered { player, body }
            });
        }
    }
    Incoming::Page(text.to_string())
}

/// The first message on every connection.
pub fn hello(cfg: &RelayConfig) -> String {
    json!({ "type": "hello", "room": cfg.room, "player": cfg.player }).to_string()
}

/// What one player sends; `None` fields go out as `null` (unknown).
#[derive(Debug, Default)]
pub struct State<'a> {
    /// `party[]` as `ryu_core::party::party_json` builds it.
    pub party: Value,
    pub zone: Option<u16>,
    pub place: Option<&'a str>,
    pub badges: Option<u8>,
    pub battle: Option<bool>,
    /// Contract v2's `cap`: the run's next level cap, `{ boss, level }`, or `null`.
    pub cap: Value,
    /// Contract v2's `fight`: the battle on screen, or `null` outside one.
    pub fight: Value,
}

/// One state message of `kind` (`state` to the relay, `me` to the page): the same fields either way.
fn state_json(kind: &str, state: &State<'_>) -> Value {
    json!({
        "type": kind,
        "party": state.party,
        "zone": state.zone,
        "place": state.place,
        "badges": state.badges,
        "battle": state.battle,
        "cap": state.cap,
        "fight": state.fight,
    })
}

/// One `state` message: what this player sends to the relay.
pub fn state_message(state: &State<'_>) -> String {
    state_json("state", state).to_string()
}

/// One `me` message: this player's own state for the page's panel.
pub fn me_message(state: &State<'_>) -> String {
    state_json("me", state).to_string()
}

/// One `status` message: the playback switches and the pad that plays, for the page.
pub fn status_message(paused: bool, speed: u8, pad: Option<&str>) -> String {
    json!({ "type": "status", "paused": paused, "speed": speed, "pad": pad }).to_string()
}

/// Reconnect delay after `failures` failed attempts in a row: 1 s doubling up to 30 s.
pub fn backoff(failures: u32) -> Duration {
    let secs = 1u64 << failures.saturating_sub(1).min(5);
    Duration::from_secs(secs.min(30))
}

/// Install the TLS crypto provider `wss://` needs (rustls with ring). Safe to call more than once.
#[expect(
    deprecated,
    reason = "ring keeps the Windows build free of aws-lc-rs's CMake/NASM toolchain; post-quantum key exchange is not needed for a game relay"
)]
pub fn ensure_tls() {
    // Err only means a provider is already installed, which is what we want.
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// One connection's direct text sender: the relay's `to` messages bypass the state dedup and do
/// not replace the state resent on reconnect.
#[derive(Clone, Debug)]
pub struct Direct {
    tx: Sender<Outgoing>,
}

impl Direct {
    /// Queue one JSON text for the relay.
    pub fn send_raw(&self, msg: String) {
        let _ = self.tx.send(Outgoing::Direct(msg));
    }
}

enum Outgoing {
    /// A `state` message: identical consecutive states are skipped and the newest is resent on
    /// reconnect.
    State(String),
    /// A one-off text such as a `to` trade message: always sent, never kept as the reconnect state.
    Direct(String),
}

/// Handle to the background sender.
pub struct Relay {
    tx: Sender<Outgoing>,
    last: Option<String>,
}

impl Relay {
    /// Start the background thread and also return what the room sends back: the relay's
    /// `snapshot` and `presence` messages, unchanged.
    pub fn spawn_inbox(cfg: RelayConfig) -> (Relay, Receiver<String>) {
        ensure_tls();
        let (tx, rx) = mpsc::channel::<Outgoing>();
        let (inbox, incoming) = mpsc::channel();
        thread::Builder::new()
            .name("ryu-relay-client".into())
            .spawn(move || run(cfg, rx, inbox))
            .expect("spawn the relay client thread");
        (Relay { tx, last: None }, incoming)
    }

    /// Queue a state message; identical consecutive states are not sent again.
    pub fn send(&mut self, msg: String) {
        if self.last.as_deref() == Some(msg.as_str()) {
            return;
        }
        self.last = Some(msg.clone());
        let _ = self.tx.send(Outgoing::State(msg));
    }

    /// A direct sender for `to` messages, independent of the state dedup.
    pub fn direct(&self) -> Direct {
        Direct {
            tx: self.tx.clone(),
        }
    }
}

fn run(cfg: RelayConfig, rx: Receiver<Outgoing>, inbox: Sender<String>) {
    let mut latest: Option<String> = None;
    let mut failures = 0u32;
    loop {
        match connect(&cfg.url) {
            Ok(mut ws) => {
                eprintln!(
                    "relay: connected to {} as {} in room {}",
                    cfg.url, cfg.player, cfg.room
                );
                failures = 0;
                let mut ok = ws.send(hello(&cfg).into()).is_ok();
                if let (true, Some(msg)) = (ok, &latest) {
                    ok = ws.send(msg.clone().into()).is_ok();
                }
                let mut last_ping = Instant::now();
                while ok {
                    // Read what the room broadcasts before sending: the relay answers a hello with
                    // the room's snapshot and presence, and keeps both coming as players change.
                    ok = pump(&mut ws, &inbox);
                    if !ok {
                        break;
                    }
                    // Send everything queued: wait briefly for the first, then drain the rest.
                    let mut next = match rx.recv_timeout(SEND_WAIT) {
                        Ok(msg) => Some(msg),
                        // Keep the connection alive while the team does not change.
                        Err(RecvTimeoutError::Timeout) => {
                            if last_ping.elapsed() >= PING_EVERY {
                                last_ping = Instant::now();
                                ok = ws.send(Message::Ping(Vec::new().into())).is_ok();
                            }
                            None
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    };
                    if ok {
                        let mut first = next.take();
                        let (wrote, state, _written) = drain_writes(
                            || first.take().or_else(|| rx.try_recv().ok()),
                            |msg| ws.write(msg.to_string().into()).is_ok(),
                        );
                        ok = wrote;
                        if let Some(state) = state {
                            latest = Some(state);
                        }
                    }
                    if ok {
                        ok = ws.flush().is_ok();
                    }
                }
                eprintln!("relay: connection lost, reconnecting");
            }
            Err(err) => {
                failures = failures.saturating_add(1);
                if failures == 1 {
                    eprintln!(
                        "relay: cannot connect to {} ({err}); retrying in the background",
                        cfg.url
                    );
                }
            }
        }
        // Keep only the newest state while offline; direct messages are dropped (the trade engine
        // resends what it still needs).
        while let Ok(msg) = rx.try_recv() {
            if let Outgoing::State(state) = msg {
                latest = Some(state);
            }
        }
        thread::sleep(backoff(failures));
    }
}

/// One turn of the outgoing queue: write queued messages through `write` until the queue is
/// empty, a write fails, or [`MAX_WRITES_PER_TURN`] messages were attempted. Never dequeues another
/// message after a failed write: the State being written stays in the returned `latest` for the
/// reconnect, and a queued Direct stays in the channel for the offline drain. Returns whether the
/// connection is still good, the newest State attempted and how many messages were attempted.
fn drain_writes(
    mut next: impl FnMut() -> Option<Outgoing>,
    mut write: impl FnMut(&str) -> bool,
) -> (bool, Option<String>, usize) {
    let mut ok = true;
    let mut latest = None;
    let mut attempted = 0;
    while ok && attempted < MAX_WRITES_PER_TURN {
        let Some(msg) = next() else {
            break;
        };
        attempted += 1;
        match msg {
            Outgoing::State(msg) => {
                ok = write(&msg);
                latest = Some(msg);
            }
            Outgoing::Direct(msg) => ok = write(&msg),
        }
    }
    (ok, latest, attempted)
}

/// Connect and put a read and a write timeout on the socket, so the loop never blocks on a silent
/// connection and a write to a dead one fails instead of hanging.
fn connect(
    url: &str,
) -> Result<tungstenite::WebSocket<MaybeTlsStream<TcpStream>>, tungstenite::Error> {
    let (mut ws, _) = tungstenite::connect(url)?;
    set_timeouts(ws.get_mut());
    Ok(ws)
}

/// Set the socket's timeouts, plain or behind TLS.
fn set_timeouts(stream: &mut MaybeTlsStream<TcpStream>) {
    let tcp = match stream {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::Rustls(tls) => &mut tls.sock,
        _ => return,
    };
    let _ = tcp.set_read_timeout(Some(READ_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(WRITE_TIMEOUT));
}

/// Forward the text messages that arrived since the last call (up to [`MAX_READS_PER_TURN`]).
/// `false` once the connection is gone.
fn pump<T: std::io::Read + std::io::Write>(
    ws: &mut tungstenite::WebSocket<T>,
    inbox: &Sender<String>,
) -> bool {
    for _ in 0..MAX_READS_PER_TURN {
        match ws.read() {
            Ok(Message::Text(text)) => {
                // The page gets the relay's own envelope (`snapshot`, `presence`) unchanged.
                let _ = inbox.send(text.to_string());
            }
            Ok(Message::Close(_)) => return false,
            // Ping, Pong, Binary and Frame: nothing the page shows. Tungstenite queues the pong a
            // ping asks for; the flush writes it.
            Ok(_) => {
                if ws.flush().is_err() {
                    return false;
                }
            }
            Err(tungstenite::Error::Io(err))
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                // The read timeout: no message this time, the connection is fine.
                return true;
            }
            Err(_) => return false,
        }
    }
    // A busy room: let the loop send what is queued before reading on.
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> RelayConfig {
        RelayConfig {
            url: "ws://127.0.0.1:7878/ws".into(),
            room: "boundless".into(),
            player: "ImKaleb".into(),
        }
    }

    #[test]
    fn the_world_status_names_on_availability_and_shown_friends() {
        let v: Value =
            serde_json::from_str(&world_message(true, true, &["ana".to_string()])).expect("json");
        assert_eq!(
            v,
            json!({ "type": "world", "on": true, "available": true, "shown": ["ana"] })
        );
        let unavailable: Value = serde_json::from_str(&world_message(false, false, &[]))
            .expect("json");
        assert_eq!(
            unavailable,
            json!({ "type": "world", "on": false, "available": false, "shown": [] })
        );
    }

    #[test]
    fn a_relay_pos_broadcast_goes_to_the_shared_world_not_the_page() {
        let text = r#"{"type":"pos","player":"ana","pos":{"zone":443,"x":7.5,"y":14.5,"facing":1,"sprite":240,"moving":false}}"#;
        match classify_incoming(text) {
            Incoming::Pos(envelope) => {
                assert_eq!(envelope.player, "ana");
                assert_eq!(envelope.pos.zone, 443);
                assert_eq!(envelope.pos.x, 7.5);
                assert_eq!(envelope.pos.facing, 1);
                assert_eq!(envelope.pos.sprite, 240);
                assert!(!envelope.pos.moving);
            }
            other => panic!("expected a pos envelope, got {other:?}"),
        }
        for page in [
            r#"{"type":"pos","pos":{"zone":443,"x":7.5,"y":14.5,"facing":1,"sprite":240,"moving":false}}"#,
            r#"{"type":"pos","player":"ana","pos":{"zone":443,"x":7.5,"y":14.5,"facing":9,"sprite":240,"moving":false}}"#,
            r#"{"type":"pos","player":"ana"}"#,
        ] {
            assert_eq!(classify_incoming(page), Incoming::Page(page.to_string()), "{page}");
        }
    }

    #[test]
    fn presence_names_online_players() {
        assert_eq!(
            presence_online(r#"{"type":"presence","room":"r","online":["ana","beto"]}"#),
            Some(vec!["ana".to_string(), "beto".to_string()])
        );
        assert_eq!(presence_online(r#"{"type":"snapshot","room":"r","players":{}}"#), None);
        assert_eq!(presence_online("not json"), None);
    }

    #[test]
    fn hello_names_room_and_player() {
        let v: Value = serde_json::from_str(&hello(&cfg())).expect("json");
        assert_eq!(
            v,
            json!({ "type": "hello", "room": "boundless", "player": "ImKaleb" })
        );
    }

    #[test]
    fn state_carries_party_zone_place_badges_battle_and_the_v2_state() {
        let msg = state_message(&State {
            party: json!([{ "species": 1 }]),
            zone: Some(443),
            place: Some("Pueblo Ocre"),
            badges: None,
            battle: Some(true),
            cap: json!({ "boss": "Cheren", "level": 15 }),
            fight: json!({ "kind": "wild", "active": [1], "foes": [], "catch": 40 }),
        });
        let v: Value = serde_json::from_str(&msg).expect("json");
        assert_eq!(
            v,
            json!({ "type": "state", "party": [{ "species": 1 }], "zone": 443, "place": "Pueblo Ocre",
                    "badges": null, "battle": true,
                    "cap": { "boss": "Cheren", "level": 15 },
                    "fight": { "kind": "wild", "active": [1], "foes": [], "catch": 40 } })
        );
        // Nothing known: the v2 fields are present and null too, never missing.
        let empty: Value = serde_json::from_str(&state_message(&State::default())).expect("json");
        assert_eq!(
            empty,
            json!({ "type": "state", "party": null, "zone": null, "place": null, "badges": null,
                    "battle": null, "cap": null, "fight": null })
        );
    }

    #[test]
    fn me_carries_the_same_fields_under_its_own_type() {
        let msg = me_message(&State {
            party: json!([{ "key": "k", "species": 1, "name": "BULBASAUR", "nickname": "BULBA",
                           "level": 11, "hp": 33, "maxHp": 33, "item": null, "isEgg": false,
                           "dead": false }]),
            zone: Some(443),
            place: Some("Pueblo Ocre"),
            badges: Some(2),
            battle: Some(false),
            cap: json!({ "boss": "Burgh", "level": 28 }),
            fight: Value::Null,
        });
        let v: Value = serde_json::from_str(&msg).expect("json");
        assert_eq!(
            v,
            json!({ "type": "me",
                    "party": [{ "key": "k", "species": 1, "name": "BULBASAUR", "nickname": "BULBA",
                                "level": 11, "hp": 33, "maxHp": 33, "item": null, "isEgg": false,
                                "dead": false }],
                    "zone": 443, "place": "Pueblo Ocre", "badges": 2, "battle": false,
                    "cap": { "boss": "Burgh", "level": 28 }, "fight": null })
        );
        // Nothing known yet: every optional field is present and null, never missing.
        let empty: Value = serde_json::from_str(&me_message(&State::default())).expect("json");
        assert_eq!(
            empty,
            json!({ "type": "me", "party": null, "zone": null, "place": null, "badges": null,
                    "battle": null, "cap": null, "fight": null })
        );
    }

    #[test]
    fn status_names_pause_speed_and_pad() {
        let v: Value =
            serde_json::from_str(&status_message(true, 3, Some("Pro Controller"))).expect("json");
        assert_eq!(
            v,
            json!({ "type": "status", "paused": true, "speed": 3, "pad": "Pro Controller" })
        );
        let keyboard: Value = serde_json::from_str(&status_message(false, 1, None)).expect("json");
        assert_eq!(
            keyboard,
            json!({ "type": "status", "paused": false, "speed": 1, "pad": null })
        );
    }

    #[test]
    fn the_relay_forwards_what_the_room_sends_back() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("address").port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("a client");
            let mut ws = tungstenite::accept(stream).expect("handshake");
            let hello = ws.read().expect("hello").into_text().expect("text");
            assert!(
                hello.contains(r#""type":"hello""#),
                "the client said hello: {hello}"
            );
            ws.send(Message::Text(
                r#"{"type":"presence","room":"boundless","online":["ana"]}"#.into(),
            ))
            .expect("presence");
            ws.send(Message::Text(
                r#"{"type":"snapshot","room":"boundless","players":{}}"#.into(),
            ))
            .expect("snapshot");
            // Hold the connection until the client goes away.
            let _ = ws.read();
        });

        let (relay, inbox) = Relay::spawn_inbox(RelayConfig {
            url: format!("ws://127.0.0.1:{port}/ws"),
            room: "boundless".into(),
            player: "ana".into(),
        });
        let presence = inbox
            .recv_timeout(Duration::from_secs(5))
            .expect("the presence message reached the page side");
        let snapshot = inbox
            .recv_timeout(Duration::from_secs(5))
            .expect("the snapshot message reached the page side");
        assert_eq!(
            serde_json::from_str::<Value>(&presence).expect("json"),
            json!({ "type": "presence", "room": "boundless", "online": ["ana"] }),
            "passed through unchanged"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&snapshot).expect("json"),
            json!({ "type": "snapshot", "room": "boundless", "players": {} })
        );
        drop(relay);
        let _ = server.join();
    }

    #[test]
    fn to_message_addresses_the_peer_and_keeps_the_body() {
        let msg = to_message("beto", json!({ "trade": { "kind": "offer", "id": "t1" } }));
        let v: Value = serde_json::from_str(&msg).expect("json");
        assert_eq!(
            v,
            json!({ "type": "to", "player": "beto",
                    "body": { "trade": { "kind": "offer", "id": "t1" } } })
        );
    }

    #[test]
    fn battle_envelopes_take_the_battle_route_and_not_the_page() {
        let from_battle = r#"{"type":"from","player":"ana","body":{"battle":{"kind":"invite","id":"b1"}}}"#;
        assert_eq!(
            classify_incoming(from_battle),
            Incoming::Battle(RelayBattle::From {
                from: "ana".into(),
                body: json!({ "battle": { "kind": "invite", "id": "b1" } }),
            })
        );
        let undelivered =
            r#"{"type":"undelivered","player":"beto","body":{"battle":{"kind":"pkt","id":"b1","seq":0,"hex":"00"}}}"#;
        match classify_incoming(undelivered) {
            Incoming::Battle(RelayBattle::Undelivered { player, .. }) => assert_eq!(player, "beto"),
            other => panic!("expected a battle undelivered envelope, got {other:?}"),
        }
        let page = r#"{"type":"from","player":"ana","body":{"battle":"not an object"}}"#;
        assert_eq!(classify_incoming(page), Incoming::Page(page.to_string()));
    }

    #[test]
    fn only_trade_envelopes_leave_the_page_route() {
        let from_trade = r#"{"type":"from","player":"ana","body":{"trade":{"kind":"offer","id":"t1"}}}"#;
        assert_eq!(
            classify_incoming(from_trade),
            Incoming::Trade(RelayTrade::From {
                from: "ana".into(),
                body: json!({ "trade": { "kind": "offer", "id": "t1" } }),
            })
        );
        let undelivered = r#"{"type":"undelivered","player":"beto","body":{"trade":{"kind":"done","id":"t1"}}}"#;
        assert_eq!(
            classify_incoming(undelivered),
            Incoming::Trade(RelayTrade::Undelivered {
                player: "beto".into(),
                body: json!({ "trade": { "kind": "done", "id": "t1" } }),
            })
        );
        for page in [
            r#"{"type":"presence","room":"boundless","online":["ana"]}"#,
            r#"{"type":"snapshot","room":"boundless","players":{}}"#,
            r#"{"type":"from","player":"ana","body":{"offer":3}}"#,
            "not json",
        ] {
            assert_eq!(classify_incoming(page), Incoming::Page(page.to_string()), "{page}");
        }
    }

    #[test]
    fn a_link_battle_rate_of_messages_flows_both_ways_at_once() {
        // A link battle produces about one packet a frame each way: the client must keep sending
        // while the room keeps talking to it, not one message per quiet read timeout.
        const COUNT: usize = 120;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("address").port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("a client");
            stream
                .set_read_timeout(Some(Duration::from_millis(5)))
                .expect("timeout");
            let mut ws = tungstenite::accept(stream).expect("handshake");
            let started = Instant::now();
            let mut received = 0usize;
            let mut next_send = Instant::now();
            while received < COUNT && started.elapsed() < Duration::from_secs(10) {
                if Instant::now() >= next_send {
                    next_send += Duration::from_millis(16);
                    let _ = ws.send(Message::Text(
                        r#"{"type":"from","player":"beto","body":{"battle":{"kind":"pkt","id":"b1","seq":0,"hex":"00"}}}"#.into(),
                    ));
                }
                match ws.read() {
                    Ok(Message::Text(text)) if text.contains(r#""type":"to""#) => received += 1,
                    _ => {}
                }
            }
            (received, started.elapsed())
        });
        let (relay, _inbox) = Relay::spawn_inbox(RelayConfig {
            url: format!("ws://127.0.0.1:{port}/ws"),
            room: "boundless".into(),
            player: "ana".into(),
        });
        let direct = relay.direct();
        for seq in 0..COUNT {
            direct.send_raw(to_message("beto", json!({ "battle": { "kind": "pkt", "id": "b1", "seq": seq } })));
        }
        let (received, elapsed) = server.join().expect("server");
        drop(relay);
        assert_eq!(received, COUNT, "every message reached the relay");
        assert!(elapsed < Duration::from_secs(2), "took {elapsed:?}");
    }

    #[test]
    fn a_direct_message_reaches_the_relay_beside_the_state() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("address").port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("a client");
            let mut ws = tungstenite::accept(stream).expect("handshake");
            let _hello = ws.read().expect("hello");
            let to = ws.read().expect("to").into_text().expect("text");
            assert_eq!(
                serde_json::from_str::<Value>(&to).expect("json"),
                json!({ "type": "to", "player": "beto",
                        "body": { "trade": { "kind": "offer", "id": "t1" } } })
            );
            let _ = ws.read();
        });
        let (relay, _inbox) = Relay::spawn_inbox(RelayConfig {
            url: format!("ws://127.0.0.1:{port}/ws"),
            room: "boundless".into(),
            player: "ana".into(),
        });
        relay
            .direct()
            .send_raw(to_message("beto", json!({ "trade": { "kind": "offer", "id": "t1" } })));
        drop(relay);
        let _ = server.join();
    }

    #[test]
    fn tls_provider_installs_once() {
        ensure_tls();
        ensure_tls();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[test]
    fn backoff_doubles_up_to_30_seconds() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(1), Duration::from_secs(1));
        assert_eq!(backoff(2), Duration::from_secs(2));
        assert_eq!(backoff(4), Duration::from_secs(8));
        assert_eq!(backoff(10), Duration::from_secs(30));
    }

    fn outgoing_text(msg: Outgoing) -> String {
        match msg {
            Outgoing::State(text) | Outgoing::Direct(text) => text,
        }
    }

    #[test]
    fn a_failed_write_stops_the_turn_and_leaves_the_next_message_queued() {
        let (tx, rx) = mpsc::channel::<Outgoing>();
        tx.send(Outgoing::Direct("first".into())).expect("queue");
        tx.send(Outgoing::Direct("second".into())).expect("queue");
        let mut attempted = Vec::new();
        let (ok, latest, written) = drain_writes(
            || rx.try_recv().ok(),
            |msg| {
                attempted.push(msg.to_string());
                false
            },
        );
        assert!(!ok);
        assert_eq!(attempted, vec!["first".to_string()]);
        assert_eq!(written, 1);
        assert!(latest.is_none());
        assert_eq!(
            outgoing_text(rx.try_recv().expect("the next message is still queued")),
            "second"
        );

        // A failed State write stays in `latest` for the reconnect; the Direct after it stays
        // queued for the offline drain.
        let (tx, rx) = mpsc::channel::<Outgoing>();
        tx.send(Outgoing::State("s1".into())).expect("queue");
        tx.send(Outgoing::State("s2".into())).expect("queue");
        tx.send(Outgoing::Direct("d".into())).expect("queue");
        let mut calls = 0;
        let (ok, latest, _) = drain_writes(
            || rx.try_recv().ok(),
            |_| {
                calls += 1;
                calls == 1
            },
        );
        assert!(!ok);
        assert_eq!(latest.as_deref(), Some("s2"), "the failed State stays in latest");
        assert_eq!(
            outgoing_text(rx.try_recv().expect("the Direct is still queued")),
            "d"
        );
    }

    #[test]
    fn a_sustained_backlog_writes_a_bounded_batch_per_turn() {
        let (tx, rx) = mpsc::channel::<Outgoing>();
        for index in 0..(MAX_WRITES_PER_TURN + 7) {
            tx.send(Outgoing::Direct(format!("m{index}"))).expect("queue");
        }
        let mut written = 0usize;
        let (ok, _, count) = drain_writes(
            || rx.try_recv().ok(),
            |_| {
                written += 1;
                true
            },
        );
        assert!(ok);
        assert_eq!(written, MAX_WRITES_PER_TURN);
        assert_eq!(count, MAX_WRITES_PER_TURN);
        let mut left = 0;
        while rx.try_recv().is_ok() {
            left += 1;
        }
        assert_eq!(left, 7, "the rest waits for the next turn, so reads get a turn");
    }
}
