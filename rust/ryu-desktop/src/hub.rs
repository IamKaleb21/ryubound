//! The one-frame mailbox between the emulator thread and the page's socket.
//!
//! The emulator never waits for the page: it replaces the mailbox and counts a frame nobody took as
//! dropped, so a drop always means "the backend was ahead of the page", never "a queue grew".

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::frame::Frame;

/// Counters about the frame pipe, read by the reporter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Frames the emulator produced.
    pub produced: u64,
    /// Frames replaced before a transport took them.
    pub dropped: u64,
    /// Frames a transport took.
    pub taken: u64,
}

#[derive(Default)]
struct State {
    latest: Option<Arc<Frame>>,
    /// JSON texts for the page, waiting to be taken in order (a few, so a burst is not lost).
    texts: std::collections::VecDeque<String>,
    produced: u64,
    dropped: u64,
    taken: u64,
    stopped: bool,
    /// How many pages have connected to this session's socket.
    pages: u64,
}

/// How many page messages may wait for the socket before the oldest is dropped. A status change and
/// a team change are seconds apart; a room's presence and snapshot arrive together and both matter.
const TEXT_QUEUE: usize = 32;

/// One thing a transport can take: a frame for the canvas, or a JSON text message for the page.
///
/// The frame path is what it always was (one frame deep, counted); text rides beside it so the page
/// can be told about the team, the room and the playback switches on the same socket.
#[derive(Debug, Clone)]
pub enum Event {
    Frame(Arc<Frame>),
    Text(String),
}

/// The latest frame, with a condition variable for whoever is waiting for the next one.
pub struct Hub {
    state: Mutex<State>,
    ready: Condvar,
}

impl Hub {
    #[must_use]
    pub fn new() -> Arc<Hub> {
        Arc::new(Hub {
            state: Mutex::new(State::default()),
            ready: Condvar::new(),
        })
    }

    /// Publish one frame, replacing (and counting) one nobody took.
    pub fn publish(&self, frame: Frame) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.latest.is_some() {
            state.dropped += 1;
        }
        state.latest = Some(Arc::new(frame));
        state.produced += 1;
        self.ready.notify_all();
    }

    /// Hand the page one JSON text message; the socket takes them in order.
    pub fn publish_text(&self, text: String) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.texts.push_back(text);
        while state.texts.len() > TEXT_QUEUE {
            state.texts.pop_front();
        }
        self.ready.notify_all();
    }

    /// The newest text or frame, text first; `None` on timeout or shutdown.
    ///
    /// Text does not count against the frame mailbox: taking a message leaves `latest` alone (and
    /// `taken`/`dropped` untouched), so the frame numbers count frames only.
    pub fn next_event(&self, timeout: Duration) -> Option<Event> {
        let Ok(state) = self.state.lock() else {
            return None;
        };
        let (mut state, _) = self
            .ready
            .wait_timeout_while(state, timeout, |state| {
                state.latest.is_none() && state.texts.is_empty() && !state.stopped
            })
            .ok()?;
        if let Some(text) = state.texts.pop_front() {
            return Some(Event::Text(text));
        }
        let frame = state.latest.take()?;
        state.taken += 1;
        Some(Event::Frame(frame))
    }

    /// The page connected: the emulator publishes the current trades once for the new page.
    pub fn page_connected(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.pages += 1;
        }
    }

    /// How many pages have connected so far.
    #[must_use]
    pub fn page_count(&self) -> u64 {
        self.state.lock().map_or(0, |state| state.pages)
    }

    /// No more frames are coming: every waiter returns `None`.
    pub fn stop(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.stopped = true;
        }
        self.ready.notify_all();
    }

    /// The counters as they stand.
    #[must_use]
    pub fn counters(&self) -> Counters {
        match self.state.lock() {
            Ok(state) => Counters {
                produced: state.produced,
                dropped: state.dropped,
                taken: state.taken,
            },
            Err(_) => Counters::default(),
        }
    }
}

/// What the page presses: the held keys of [`crate::input`] and the touch point on the bottom screen.
///
/// The page sends key transitions and pointer moves; the emulator thread reads one `u16` and one
/// point per frame, so the two sides never block each other for long.
pub struct Controls {
    /// Codes the page pressed and has not released.
    keys: Mutex<HashSet<String>>,
    /// Their joypad mask, recomputed when the set changes.
    mask: AtomicU16,
    /// Touch point in libretro coordinates, `None` when the page is not pressing the screen.
    touch: Mutex<Option<(i16, i16)>>,
    /// The core's frame size as `width << 16 | height` (the page speaks in those pixels).
    frame: AtomicU32,
    /// Hotkey presses to act on once (T and P are switches, not buttons).
    switches: Mutex<Vec<crate::pad::Hotkey>>,
    /// The shared world switch for this session (on unless the form or the page turned it off).
    shared_world: AtomicBool,
}

impl Default for Controls {
    fn default() -> Self {
        Controls {
            keys: Mutex::new(HashSet::new()),
            mask: AtomicU16::new(0),
            touch: Mutex::new(None),
            frame: AtomicU32::new(0),
            switches: Mutex::new(Vec::new()),
            shared_world: AtomicBool::new(true),
        }
    }
}

/// The switch a page key carries, as the keyboard map does: `T` turbo, `P` pause.
#[must_use]
fn switch_of(code: &str) -> Option<crate::pad::Hotkey> {
    match code {
        "KeyT" => Some(crate::pad::Hotkey::Turbo),
        "KeyP" => Some(crate::pad::Hotkey::Pause),
        _ => None,
    }
}

impl Controls {
    /// Press or release one `KeyboardEvent.code`.
    pub fn set_key(&self, code: &str, down: bool) {
        let Ok(mut keys) = self.keys.lock() else {
            return;
        };
        let pressed = if down {
            keys.insert(code.to_string())
        } else {
            keys.remove(code);
            false
        };
        let mask = crate::input::mask_of(keys.iter().map(String::as_str));
        self.mask.store(mask, Ordering::Relaxed);
        // A switch acts on the press (not the hold, and not the browser's key repeat).
        if pressed
            && let Some(hotkey) = switch_of(code)
            && let Ok(mut switches) = self.switches.lock()
        {
            switches.push(hotkey);
        }
    }

    /// The hotkeys pressed since the last call, in press order.
    #[must_use]
    pub fn take_switches(&self) -> Vec<crate::pad::Hotkey> {
        self.switches
            .lock()
            .map(|mut switches| std::mem::take(&mut *switches))
            .unwrap_or_default()
    }

    /// The joypad mask of the keys held right now.
    #[must_use]
    pub fn mask(&self) -> u16 {
        self.mask.load(Ordering::Relaxed)
    }

    /// The core's frame size, published by the emulator thread once the core reports it.
    pub fn set_frame_size(&self, width: u16, height: u16) {
        self.frame.store(
            u32::from(width) << 16 | u32::from(height),
            Ordering::Relaxed,
        );
    }

    /// The core's frame size, 256x384 (this DS core) until it says otherwise.
    #[must_use]
    pub fn frame_size(&self) -> (u16, u16) {
        let packed = self.frame.load(Ordering::Relaxed);
        let (w, h) = ((packed >> 16) as u16, packed as u16);
        if w == 0 || h == 0 { (256, 384) } else { (w, h) }
    }

    /// Press at a position in core-frame pixels (the bottom screen only), or release with `None`.
    pub fn set_touch(&self, point: Option<(f32, f32)>) {
        let (width, height) = self.frame_size();
        let point = point.and_then(|(x, y)| crate::input::touch(x, y, width, height));
        if let Ok(mut touch) = self.touch.lock() {
            *touch = point;
        }
    }

    #[must_use]
    pub fn touch(&self) -> Option<(i16, i16)> {
        self.touch.lock().ok().and_then(|touch| *touch)
    }

    /// Turn the shared world on or off for this session.
    pub fn set_shared_world(&self, on: bool) {
        self.shared_world.store(on, Ordering::Relaxed);
    }

    /// Whether the shared world is on for this session.
    #[must_use]
    pub fn shared_world(&self) -> bool {
        self.shared_world.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FORMAT_XRGB8888, Header};
    use std::time::Instant;

    fn frame(index: u64) -> Frame {
        Frame {
            header: Header {
                index,
                unix_ns: 0,
                width: 1,
                height: 1,
                format: FORMAT_XRGB8888,
            },
            pixels: vec![0; 4],
        }
    }

    /// The next frame the socket would send, through the same `next_event` it reads.
    fn next_frame(hub: &Hub, timeout: Duration) -> Option<Arc<Frame>> {
        match hub.next_event(timeout)? {
            Event::Frame(frame) => Some(frame),
            Event::Text(text) => panic!("expected a frame, got the text {text:?}"),
        }
    }

    #[test]
    fn next_waits_for_a_frame_and_counts_it_as_taken() {
        let hub = Hub::new();
        assert!(next_frame(&hub, Duration::from_millis(10)).is_none(), "nothing yet");
        hub.publish(frame(1));
        let taken = next_frame(&hub, Duration::from_millis(10)).expect("a frame");
        assert_eq!(taken.header.index, 1);
        let counters = hub.counters();
        assert_eq!(
            (counters.produced, counters.taken, counters.dropped),
            (1, 1, 0)
        );
    }

    #[test]
    fn a_frame_nobody_took_is_counted_as_dropped_and_replaced() {
        let hub = Hub::new();
        hub.publish(frame(1));
        hub.publish(frame(2));
        let counters = hub.counters();
        assert_eq!(counters.dropped, 1, "frame 1 was replaced");
        assert_eq!(
            next_frame(&hub, Duration::from_millis(10))
                .expect("frame")
                .header
                .index,
            2
        );
    }

    #[test]
    fn stop_wakes_a_waiter_with_nothing() {
        let hub = Hub::new();
        let waiter = {
            let hub = Arc::clone(&hub);
            std::thread::spawn(move || next_frame(&hub, Duration::from_secs(5)))
        };
        std::thread::sleep(Duration::from_millis(20));
        let started = Instant::now();
        hub.stop();
        assert!(waiter.join().expect("thread").is_none());
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "woken by the stop"
        );
    }

    #[test]
    fn keys_make_the_same_mask_the_frontend_makes() {
        let controls = Controls::default();
        controls.set_key("KeyX", true);
        controls.set_key("ArrowLeft", true);
        assert_eq!(controls.mask(), (1 << 8) | (1 << 6));
        controls.set_key("KeyX", false);
        assert_eq!(controls.mask(), 1 << 6);
        controls.set_key("Escape", true);
        assert_eq!(controls.mask(), 1 << 6, "an unmapped key presses nothing");
    }

    #[test]
    fn t_and_p_are_the_pause_and_turbo_switches_once_per_press() {
        let controls = Controls::default();
        assert!(controls.take_switches().is_empty());
        controls.set_key("KeyT", true);
        assert_eq!(
            controls.take_switches(),
            vec![crate::pad::Hotkey::Turbo]
        );
        assert!(
            controls.take_switches().is_empty(),
            "a held key is one press"
        );
        controls.set_key("KeyT", true);
        assert!(
            controls.take_switches().is_empty(),
            "key repeat is not a press"
        );
        controls.set_key("KeyT", false);
        controls.set_key("KeyP", true);
        assert_eq!(
            controls.take_switches(),
            vec![crate::pad::Hotkey::Pause]
        );
        assert_eq!(controls.mask(), 0, "the switches are not game buttons");
    }

    #[test]
    fn a_text_message_does_not_disturb_the_frame_mailbox() {
        let hub = Hub::new();
        hub.publish_text("{\"type\":\"me\"}".into());
        match hub.next_event(Duration::from_millis(10)) {
            Some(Event::Text(text)) => assert_eq!(text, "{\"type\":\"me\"}"),
            other => panic!("expected the text first, got {other:?}"),
        }
        hub.publish(frame(1));
        match hub.next_event(Duration::from_millis(10)) {
            Some(Event::Frame(taken)) => assert_eq!(taken.header.index, 1),
            other => panic!("expected the frame, got {other:?}"),
        }
        let counters = hub.counters();
        assert_eq!(
            (counters.produced, counters.taken, counters.dropped),
            (1, 1, 0)
        );
    }

    #[test]
    fn texts_wait_in_order_and_the_oldest_go_is_dropped_past_the_bound() {
        let hub = Hub::new();
        hub.publish_text("first".into());
        hub.publish_text("second".into());
        for expected in ["first", "second"] {
            match hub.next_event(Duration::from_millis(10)) {
                Some(Event::Text(text)) => assert_eq!(text, expected),
                other => panic!("expected {expected}, got {other:?}"),
            }
        }
        assert!(
            hub.next_event(Duration::from_millis(10)).is_none(),
            "nothing left"
        );
        for index in 0..TEXT_QUEUE + 1 {
            hub.publish_text(format!("text {index}"));
        }
        match hub.next_event(Duration::from_millis(10)) {
            Some(Event::Text(text)) => {
                assert_eq!(text, "text 1", "the oldest overflowed text is gone")
            }
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn page_connections_are_counted_without_touching_the_mailbox() {
        let hub = Hub::new();
        assert_eq!(hub.page_count(), 0);
        hub.page_connected();
        hub.page_connected();
        assert_eq!(hub.page_count(), 2);
        assert!(hub.next_event(Duration::from_millis(10)).is_none());
    }

    #[test]
    fn a_text_wakes_a_waiter() {
        let hub = Hub::new();
        let waiter = {
            let hub = Arc::clone(&hub);
            std::thread::spawn(move || hub.next_event(Duration::from_secs(5)).is_some())
        };
        std::thread::sleep(Duration::from_millis(20));
        hub.publish_text("hello".into());
        assert!(
            waiter.join().expect("thread"),
            "the publish woke the waiter"
        );
    }

    #[test]
    fn the_shared_world_switch_starts_on_and_flips() {
        let controls = Controls::default();
        assert!(controls.shared_world());
        controls.set_shared_world(false);
        assert!(!controls.shared_world());
        controls.set_shared_world(true);
        assert!(controls.shared_world());
    }

    #[test]
    fn touch_is_only_kept_on_the_bottom_screen() {
        let controls = Controls::default();
        controls.set_touch(Some((127.5, 287.5)));
        assert_eq!(controls.touch(), Some((0, 0)));
        controls.set_touch(Some((127.5, 50.0)));
        assert_eq!(controls.touch(), None, "the top screen has no touch");
        controls.set_touch(Some((127.5, 287.5)));
        controls.set_touch(None);
        assert_eq!(controls.touch(), None, "released");
        controls.set_frame_size(512, 768);
        controls.set_touch(Some((255.5, 575.5)));
        assert_eq!(
            controls.touch(),
            Some((0, 0)),
            "the split follows the core's frame"
        );
    }
}
