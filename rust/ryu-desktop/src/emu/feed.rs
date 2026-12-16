//! This player's state for the page and the relay, and the room's back to the page.
//!
//! The reading is [`super::report::AsyncReporter`]'s: it runs on its own thread, because the battle
//! heap's read takes ~50 ms and the emulator thread must never wait for it. This module decides what
//! to send and when: the `me` message and the relay's `state` only when they change, and the relay's
//! `snapshot`/`presence` messages untouched.

use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use retro_rs::Emulator;
use serde_json::Value;

use super::net::{self, Direct, Relay, RelayConfig};
use super::report::{AsyncReporter, Reporter};

use crate::hub::Hub;

/// The playback switches as the emulator loop sees them right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status<'a> {
    /// No frame is being stepped.
    pub paused: bool,
    /// Emulator frames per displayed frame: 1×, 2×, 3× or 4×.
    pub speed: u8,
    /// The pad that plays, `None` for the keyboard.
    pub pad: Option<&'a str>,
}

/// The last `status` sent, so only changes go out.
#[derive(Debug, Default)]
struct LastStatus {
    sent: Option<(bool, u8, Option<String>)>,
}

impl LastStatus {
    /// The message to send, or `None` when the page already knows this status.
    fn changed(&mut self, status: Status<'_>) -> Option<String> {
        let key = (status.paused, status.speed, status.pad.map(str::to_string));
        if self.sent.as_ref() == Some(&key) {
            return None;
        }
        let message = net::status_message(status.paused, status.speed, status.pad);
        self.sent = Some(key);
        Some(message)
    }
}

/// The message to send when it differs from the last one sent, `None` when the page already has it.
fn changed(last: &mut Option<String>, message: String) -> Option<String> {
    if last.as_deref() == Some(message.as_str()) {
        return None;
    }
    *last = Some(message.clone());
    Some(message)
}

/// Hand every text the reader produced to the page, unchanged.
fn drain(out: &Receiver<String>, hub: &Hub) {
    while let Ok(text) = out.try_recv() {
        hub.publish_text(text);
    }
}

/// Route the relay texts that arrived: trade envelopes (`from`/`undelivered` carrying `{trade}`)
/// come back for the trade engine; everything else goes to the page unchanged.
fn route_relay(inbox: &Receiver<String>, hub: &Hub) -> Vec<String> {
    let mut events = Vec::new();
    while let Ok(text) = inbox.try_recv() {
        match net::classify_incoming(&text) {
            net::Incoming::Trade(_) | net::Incoming::Battle(_) | net::Incoming::Pos(_) => {
                events.push(text);
            }
            net::Incoming::Page(page) => {
                // Presence still reaches the page unchanged, and also the shared world so a
                // friend's ghost can disappear as soon as presence says they left.
                if net::presence_online(&page).is_some() {
                    events.push(page.clone());
                }
                hub.publish_text(page);
            }
        }
    }
    events
}

/// The state feed of one session: the reader thread reads the game out of a RAM copy, and the
/// emulator thread only copies main RAM when a read is due and forwards what the reader sends.
pub struct Feed {
    reader: AsyncReporter,
    /// `me` messages from the reader, already filtered to changes.
    out: Receiver<String>,
    inbox: Option<Receiver<String>>,
    status: LastStatus,
    /// The relay's direct sender for `to` messages (None in a solo session).
    relay: Option<Direct>,
    /// The latest party array the reader decoded (the entries of `me.party`).
    latest_party: Arc<Mutex<Option<Value>>>,
}

impl Feed {
    /// Read the ROM for what a state needs, connect the relay when one was configured and start the
    /// reader thread. Every `me` the page is sent is also logged, so an installed session's state
    /// can be followed in `ryubound.log` afterwards.
    pub fn new(
        rom: &Path,
        fps: f64,
        player: &str,
        relay: Option<RelayConfig>,
    ) -> Result<Feed, String> {
        let reporter = Reporter::new(rom, fps, false)?;
        let every = reporter.every();
        let (relay, inbox) = match relay {
            Some(config) => {
                eprintln!(
                    "feed: {player} sends to room {:?} at {}",
                    config.room, config.url
                );
                let (relay, inbox) = Relay::spawn_inbox(config);
                (Some(relay), Some(inbox))
            }
            None => (None, None),
        };
        let relay_direct = relay.as_ref().map(Relay::direct);
        eprintln!("feed: reading the game every {every} frames as {player}");
        let (out_tx, out) = mpsc::channel();
        let mut last_me: Option<String> = None;
        let mut relay = relay;
        let latest_party = Arc::new(Mutex::new(None::<Value>));
        let reader_party = Arc::clone(&latest_party);
        let reader = AsyncReporter::spawn(reporter, move |state| {
            if let Ok(mut latest) = reader_party.lock() {
                *latest = Some(state.party.clone());
            }
            if let Some(message) = changed(&mut last_me, net::me_message(state)) {
                eprintln!("feed: {message}");
                let _ = out_tx.send(message);
            }
            if let Some(relay) = relay.as_mut() {
                // The relay client drops an identical consecutive state itself.
                relay.send(net::state_message(state));
            }
        })?;
        Ok(Feed {
            reader,
            out,
            inbox,
            status: LastStatus::default(),
            relay: relay_direct,
            latest_party,
        })
    }

    /// The relay's direct sender for `to` trade messages, if a relay is configured.
    #[must_use]
    pub fn relay_sender(&self) -> Option<Direct> {
        self.relay.clone()
    }

    /// The latest party entries the reader decoded, as `me.party` builds them.
    #[must_use]
    pub fn latest_party(&self) -> Option<Value> {
        self.latest_party
            .lock()
            .ok()
            .and_then(|party| party.clone())
    }

    /// Tell the reader to forget its kept team and read the game as soon as possible.
    pub fn forget(&mut self) {
        self.reader.forget();
    }

    /// One tick of the loop: when a read is due, copy main RAM for the reader. Called only when a
    /// frame was stepped, so a paused loop never re-reads the game.
    pub fn read(&mut self, emu: &Emulator, frame: u64, _hub: &Hub) {
        self.reader.read(emu, frame);
    }

    /// Every tick: the reader's and the relay's messages to the page, the playback switches when
    /// they change, and the relay trade texts back to the trade engine.
    pub fn pump(&mut self, hub: &Hub, status: Status<'_>) -> Vec<String> {
        drain(&self.out, hub);
        let trades = self
            .inbox
            .as_ref()
            .map_or_else(Vec::new, |inbox| route_relay(inbox, hub));
        if let Some(message) = self.status.changed(status) {
            hub.publish_text(message);
        }
        trades
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_status_goes_out_on_the_first_tick_and_then_only_on_change() {
        let mut last = LastStatus::default();
        let running = Status {
            paused: false,
            speed: 1,
            pad: None,
        };
        assert_eq!(
            last.changed(running).as_deref(),
            Some(r#"{"type":"status","paused":false,"speed":1,"pad":null}"#),
            "the page learns the status at start"
        );
        assert_eq!(last.changed(running), None, "nothing changed");
        let paused = Status {
            paused: true,
            ..running
        };
        assert_eq!(
            last.changed(paused).as_deref(),
            Some(r#"{"type":"status","paused":true,"speed":1,"pad":null}"#)
        );
        let turbo = Status {
            paused: false,
            speed: 3,
            ..running
        };
        assert_eq!(
            last.changed(turbo).as_deref(),
            Some(r#"{"type":"status","paused":false,"speed":3,"pad":null}"#)
        );
        let pad = Status {
            pad: Some("Pro Controller"),
            ..turbo
        };
        assert_eq!(
            last.changed(pad).as_deref(),
            Some(r#"{"type":"status","paused":false,"speed":3,"pad":"Pro Controller"}"#)
        );
        assert_eq!(last.changed(pad), None);
    }

    #[test]
    fn the_same_me_message_is_not_sent_twice() {
        let mut last = None;
        assert_eq!(
            changed(&mut last, r#"{"type":"me","party":[]}"#.into()).as_deref(),
            Some(r#"{"type":"me","party":[]}"#),
            "the first message goes out"
        );
        assert_eq!(
            changed(&mut last, r#"{"type":"me","party":[]}"#.into()),
            None,
            "unchanged"
        );
        assert_eq!(
            changed(&mut last, r#"{"type":"me","party":[1]}"#.into()).as_deref(),
            Some(r#"{"type":"me","party":[1]}"#),
            "a new team"
        );
        assert_eq!(last.as_deref(), Some(r#"{"type":"me","party":[1]}"#));
    }

    #[test]
    fn a_trade_envelope_goes_to_the_trade_engine_not_the_page() {
        let hub = Hub::new();
        let (tx, rx) = mpsc::channel();
        tx.send(r#"{"type":"from","player":"ana","body":{"trade":{"kind":"offer","id":"t1"}}}"#.into())
            .expect("send");
        tx.send(r#"{"type":"presence","room":"r","online":["ana"]}"#.into())
            .expect("send");
        let events = route_relay(&rx, &hub);
        assert_eq!(events.len(), 2, "trade and presence reach the emulator side");
        assert!(events.iter().any(|e| e.contains(r#""kind":"offer""#)));
        assert!(events.iter().any(|e| e.contains(r#""type":"presence""#)));
        match hub.next_event(Duration::from_millis(10)) {
            Some(crate::hub::Event::Text(text)) => {
                assert_eq!(text, r#"{"type":"presence","room":"r","online":["ana"]}"#)
            }
            other => panic!("expected the presence for the page, got {other:?}"),
        }
        assert!(hub.next_event(Duration::from_millis(10)).is_none());
        drop(tx);
    }

    #[test]
    fn relay_text_reaches_the_page_unchanged() {
        let hub = Hub::new();
        let (tx, rx) = mpsc::channel();
        tx.send(r#"{"type":"presence","room":"r","online":["ana"]}"#.into())
            .expect("send");
        tx.send(r#"{"type":"snapshot","room":"r","players":{}}"#.into())
            .expect("send");
        drain(&rx, &hub);
        for expected in [
            r#"{"type":"presence","room":"r","online":["ana"]}"#,
            r#"{"type":"snapshot","room":"r","players":{}}"#,
        ] {
            match hub.next_event(Duration::from_millis(10)) {
                Some(crate::hub::Event::Text(text)) => assert_eq!(text, expected),
                other => panic!("expected {expected}, got {other:?}"),
            }
        }
        drop(tx);
    }
}
