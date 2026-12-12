//! The one-frame mailbox between the emulator thread and whichever transport is playing.
//!
//! The emulator never waits for the page: it replaces the mailbox and counts a frame nobody took as
//! dropped. Both transports read the same mailbox (only one of them is attached per run), which is
//! what makes their numbers comparable: a drop is always "the backend was ahead", never "the other
//! transport queued more".

use std::collections::HashSet;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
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
    produced: u64,
    dropped: u64,
    taken: u64,
    stopped: bool,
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

    /// The newest frame, waiting up to `timeout` for one to arrive; `None` on timeout or shutdown.
    pub fn next(&self, timeout: Duration) -> Option<Arc<Frame>> {
        let Ok(state) = self.state.lock() else {
            return None;
        };
        let (state, _) = self
            .ready
            .wait_timeout_while(state, timeout, |state| state.latest.is_none() && !state.stopped)
            .ok()?;
        let mut state = state;
        let frame = state.latest.take()?;
        state.taken += 1;
        Some(frame)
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
#[derive(Default)]
pub struct Controls {
    /// Codes the page pressed and has not released.
    keys: Mutex<HashSet<String>>,
    /// Their joypad mask, recomputed when the set changes.
    mask: AtomicU16,
    /// Touch point in libretro coordinates, `None` when the page is not pressing the screen.
    touch: Mutex<Option<(i16, i16)>>,
    /// The core's frame size as `width << 16 | height` (the page speaks in those pixels).
    frame: AtomicU32,
}

impl Controls {
    /// Press or release one `KeyboardEvent.code`.
    pub fn set_key(&self, code: &str, down: bool) {
        let Ok(mut keys) = self.keys.lock() else {
            return;
        };
        if down {
            keys.insert(code.to_string());
        } else {
            keys.remove(code);
        }
        let mask = crate::input::mask_of(keys.iter().map(String::as_str));
        self.mask.store(mask, Ordering::Relaxed);
    }

    /// The joypad mask of the keys held right now.
    #[must_use]
    pub fn mask(&self) -> u16 {
        self.mask.load(Ordering::Relaxed)
    }

    /// The core's frame size, published by the emulator thread once the core reports it.
    pub fn set_frame_size(&self, width: u16, height: u16) {
        self.frame
            .store(u32::from(width) << 16 | u32::from(height), Ordering::Relaxed);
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

    #[test]
    fn next_waits_for_a_frame_and_counts_it_as_taken() {
        let hub = Hub::new();
        assert!(hub.next(Duration::from_millis(10)).is_none(), "nothing yet");
        hub.publish(frame(1));
        let taken = hub.next(Duration::from_millis(10)).expect("a frame");
        assert_eq!(taken.header.index, 1);
        let counters = hub.counters();
        assert_eq!((counters.produced, counters.taken, counters.dropped), (1, 1, 0));
    }

    #[test]
    fn a_frame_nobody_took_is_counted_as_dropped_and_replaced() {
        let hub = Hub::new();
        hub.publish(frame(1));
        hub.publish(frame(2));
        let counters = hub.counters();
        assert_eq!(counters.dropped, 1, "frame 1 was replaced");
        assert_eq!(hub.next(Duration::from_millis(10)).expect("frame").header.index, 2);
    }

    #[test]
    fn stop_wakes_a_waiter_with_nothing() {
        let hub = Hub::new();
        let waiter = {
            let hub = Arc::clone(&hub);
            std::thread::spawn(move || hub.next(Duration::from_secs(5)))
        };
        std::thread::sleep(Duration::from_millis(20));
        let started = Instant::now();
        hub.stop();
        assert!(waiter.join().expect("thread").is_none());
        assert!(started.elapsed() < Duration::from_secs(1), "woken by the stop");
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
        assert_eq!(controls.touch(), Some((0, 0)), "the split follows the core's frame");
    }
}
