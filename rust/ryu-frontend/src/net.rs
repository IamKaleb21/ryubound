//! Relay client: sends this player's state to `ryu-relay` over a WebSocket.
//!
//! The emulator loop never waits on the network: it hands each new state to a background thread
//! through a channel. The thread connects, says `hello`, sends the latest state, and reconnects
//! with a growing delay when the relay goes away.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// Where and as whom to connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayConfig {
    /// `ws://host:port/ws`.
    pub url: String,
    pub room: String,
    pub player: String,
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
}

/// One `state` message.
pub fn state_message(state: &State<'_>) -> String {
    json!({
        "type": "state",
        "party": state.party,
        "zone": state.zone,
        "place": state.place,
        "badges": state.badges,
        "battle": state.battle,
    })
    .to_string()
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

/// Handle to the background sender.
pub struct Relay {
    tx: Sender<String>,
    last: Option<String>,
}

impl Relay {
    /// Start the background thread. It keeps trying to connect for the life of the program.
    pub fn spawn(cfg: RelayConfig) -> Relay {
        ensure_tls();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("ryu-relay-client".into())
            .spawn(move || run(cfg, rx))
            .expect("spawn the relay client thread");
        Relay { tx, last: None }
    }

    /// Queue a state message; identical consecutive states are not sent again.
    pub fn send(&mut self, msg: String) {
        if self.last.as_deref() == Some(msg.as_str()) {
            return;
        }
        self.last = Some(msg.clone());
        let _ = self.tx.send(msg);
    }
}

fn run(cfg: RelayConfig, rx: Receiver<String>) {
    let mut latest: Option<String> = None;
    let mut failures = 0u32;
    loop {
        match tungstenite::connect(cfg.url.as_str()) {
            Ok((mut ws, _)) => {
                eprintln!(
                    "relay: connected to {} as {} in room {}",
                    cfg.url, cfg.player, cfg.room
                );
                failures = 0;
                let mut ok = ws.send(hello(&cfg).into()).is_ok();
                if let (true, Some(msg)) = (ok, &latest) {
                    ok = ws.send(msg.clone().into()).is_ok();
                }
                while ok {
                    match rx.recv_timeout(Duration::from_secs(15)) {
                        Ok(msg) => {
                            ok = ws.send(msg.clone().into()).is_ok();
                            latest = Some(msg);
                        }
                        // Keep the connection alive while the team does not change.
                        Err(RecvTimeoutError::Timeout) => {
                            ok = ws
                                .send(tungstenite::Message::Ping(Vec::new().into()))
                                .is_ok()
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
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
        // Keep only the newest state while offline.
        while let Ok(msg) = rx.try_recv() {
            latest = Some(msg);
        }
        thread::sleep(backoff(failures));
    }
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
    fn hello_names_room_and_player() {
        let v: Value = serde_json::from_str(&hello(&cfg())).expect("json");
        assert_eq!(
            v,
            json!({ "type": "hello", "room": "boundless", "player": "ImKaleb" })
        );
    }

    #[test]
    fn state_carries_party_zone_place_badges_and_battle() {
        let msg = state_message(&State {
            party: json!([{ "species": 1 }]),
            zone: Some(443),
            place: Some("Pueblo Ocre"),
            badges: None,
            battle: Some(true),
        });
        let v: Value = serde_json::from_str(&msg).expect("json");
        assert_eq!(
            v,
            json!({ "type": "state", "party": [{ "species": 1 }], "zone": 443, "place": "Pueblo Ocre",
                    "badges": null, "battle": true })
        );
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
}
