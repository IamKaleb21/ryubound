//! This player's state for the page and the relay, and the room's back to the page.
//!
//! The reading is [`ryu_frontend::report::Reporter`]'s (the window's own loop reads the game exactly
//! the same way); this module decides what to send and when: the `me` message and the `status`
//! message only when they change, and the relay's `snapshot`/`presence` messages untouched.

use std::path::Path;
use std::sync::mpsc::Receiver;

use retro_rs::Emulator;
use ryu_frontend::net::{self, Relay, RelayConfig};
use ryu_frontend::report::Reporter;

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

/// Hand every relay text that arrived to the page, unchanged.
fn drain(inbox: &Receiver<String>, hub: &Hub) {
    while let Ok(text) = inbox.try_recv() {
        hub.publish_text(text);
    }
}

/// The state feed of one session: the reader, the relay client and what the page was last told.
pub struct Feed {
    reporter: Reporter,
    relay: Option<Relay>,
    inbox: Option<Receiver<String>>,
    /// The last `me` message sent to the page.
    me: Option<String>,
    status: LastStatus,
}

impl Feed {
    /// Read the ROM for what a state needs, and connect the relay when one was configured.
    pub fn new(
        rom: &Path,
        fps: f64,
        player: &str,
        relay: Option<RelayConfig>,
    ) -> Result<Feed, String> {
        let reporter = Reporter::new(rom, fps, false)?;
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
        eprintln!(
            "feed: reading the game every {} frames as {player}",
            reporter.every()
        );
        Ok(Feed {
            reporter,
            relay,
            inbox,
            me: None,
            status: LastStatus::default(),
        })
    }

    /// One tick of the loop: this player's state out when it changed, and to the relay when one is
    /// joined. Called only when a frame was stepped, so a paused loop never re-reads the game.
    pub fn read(&mut self, emu: &Emulator, frame: u64, hub: &Hub) {
        if let Some(state) = self.reporter.poll(emu, frame) {
            let me = net::me_message(&state);
            if let Some(message) = changed(&mut self.me, me) {
                hub.publish_text(message);
            }
            if let Some(relay) = self.relay.as_mut() {
                // The relay client drops an identical consecutive state itself.
                relay.send(net::state_message(&state));
            }
        }
    }

    /// Every tick: relay messages to the page, and the playback switches when they change.
    pub fn pump(&mut self, hub: &Hub, status: Status<'_>) {
        if let Some(inbox) = &self.inbox {
            drain(inbox, hub);
        }
        if let Some(message) = self.status.changed(status) {
            hub.publish_text(message);
        }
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
