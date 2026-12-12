//! The emulator thread's side of the sound.
//!
//! The core hands over one block of stereo samples per emulated frame; this collects a tick's worth
//! (all of them at 1×) and pushes them through [`ryu_frontend::clock`], which corrects the rate by a
//! hair for how full the playback queue is. That is what keeps the queue from starving (a hole) or
//! growing (a click) as the core's rate drifts away from the device's.
//!
//! The pure part (the controller and the resampler) is tested in `ryu_frontend`; this file is the
//! glue onto one [`Pusher`], which needs an open audio device to exist at all.

use ryu_frontend::Pusher;
use ryu_frontend::clock::Clock;

/// Seconds of sound the clock aims to keep queued: half of the frontend's half-second buffer, so a
/// late frame has room above it and a burst has room below it.
const TARGET_SECS: f64 = 0.25;

/// How often the fill and the correction are logged.
pub const REPORT_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// The queue writer with the audio clock in front of it.
pub struct Aural {
    pusher: Option<Pusher>,
    clock: Clock,
    /// The samples produced since the last [`Aural::play`].
    pending: Vec<i16>,
    /// The resampled block handed to the queue.
    resampled: Vec<i16>,
}

impl Aural {
    /// Wrap the audio queue the main thread opened (or nothing, when sound is off).
    #[must_use]
    pub fn new(pusher: Option<Pusher>, sample_rate: f64) -> Aural {
        Aural {
            pusher,
            clock: Clock::new(sample_rate, TARGET_SECS),
            pending: Vec::new(),
            resampled: Vec::new(),
        }
    }

    /// Keep one frame's samples for the next [`Aural::play`].
    pub fn collect(&mut self, samples: &[i16]) {
        if self.pusher.is_some() {
            self.pending.extend_from_slice(samples);
        }
    }

    /// Resample everything collected for the queue's current fill and queue it.
    pub fn play(&mut self) {
        let Some(pusher) = &self.pusher else {
            self.pending.clear();
            return;
        };
        #[allow(clippy::cast_precision_loss)]
        let queued_frames = pusher.queued() as f64 / 2.0;
        self.clock
            .process(queued_frames, &self.pending, &mut self.resampled);
        pusher.push(&self.resampled);
        self.pending.clear();
    }

    /// Fall silent at once (a pause, or a fast-forward the core would play at the wrong speed).
    pub fn silence(&mut self) {
        self.pending.clear();
        if let Some(pusher) = &self.pusher {
            pusher.clear();
        }
    }

    /// Seconds of sound queued now, and the correction in use (`0.001` is 0.1% more samples out).
    #[must_use]
    pub fn state(&self) -> (f64, f64) {
        let queued = self.pusher.as_ref().map_or(0, Pusher::queued);
        #[allow(clippy::cast_precision_loss)]
        let queued = queued as f64 / 2.0;
        (
            queued / self.clock.target_frames() * TARGET_SECS,
            self.clock.stretch(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_pusher_samples_are_dropped_instead_of_piling_up() {
        // No audio device (or sound turning itself off): collecting still must not grow a buffer.
        let mut aural = Aural::new(None, 32_728.0);
        for _ in 0..10 {
            aural.collect(&[1, 2, 3, 4]);
        }
        aural.play();
        assert!(aural.pending.is_empty(), "nothing is kept without a queue");
        assert_eq!(aural.state(), (0.0, 0.0), "no queue, nothing to report");
        aural.silence();
    }
}
