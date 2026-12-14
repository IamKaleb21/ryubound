//! The audio clock: a resampler driven by how full the playback queue is.
//!
//! The core does not produce exactly the rate the device consumes (it is off by a few parts in ten
//! thousand, and the emulator loop's own pacing adds a little more), so a queue of core samples
//! either drains until a callback starves (a hole) or grows until a push drops the oldest samples
//! (a click). Neither shows up in the first seconds; both do after a while.
//!
//! The fix is the one every emulator frontend uses: keep the queue's fill at a target and correct
//! the sample rate by a hair in the direction that pushes the fill back. The correction is bounded to
//! ±0.5% (inaudible, and far more than the drift that needs it), applied gently, and carried out by
//! a linear-interpolation resampler that keeps a fractional position across blocks so the stream
//! stays continuous.
//!
//! Everything here is arithmetic on slices, so the whole loop is tested without an audio device:
//! [`tests`] simulates a core that runs slow and shows that the queue keeps its fill and never
//! starves, where the same simulation without the clock does both wrong.

/// Most the clock may speed the stream up or slow it down: a half percent.
pub const MAX_STRETCH: f64 = 0.005;

/// Share of the fill error turned into a rate correction per block. Low enough that the correction
/// moves over many blocks (no audible wobble), high enough to recover a target-sized error in a few
/// seconds.
const GAIN: f64 = 0.4;

/// Share of the way the current correction moves toward the wanted one per block: the slew that
/// keeps a correction from jumping when one block lands late.
const SLEW: f64 = 0.2;

/// Linear-interpolation resampler over a stream of stereo `i16` frames.
#[derive(Debug, Clone)]
pub struct Resampler {
    /// Output frames per input frame: 1.0 leaves the stream alone, > 1 stretches it (more samples
    /// out than in), < 1 compresses it.
    ratio: f64,
    /// Where the next output frame sits in the next input block, in input frames. Negative means it
    /// sits before the block's first frame, between the previous block's last frame and this one.
    pos: f64,
    /// The previous block's last frame, for an output that lands across the block boundary.
    prev: [i16; 2],
}

impl Default for Resampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Resampler {
    /// A resampler that passes the stream through unchanged.
    #[must_use]
    pub fn new() -> Resampler {
        Resampler {
            ratio: 1.0,
            pos: 0.0,
            prev: [0, 0],
        }
    }

    /// Set how many output frames one input frame becomes. Any positive ratio is allowed (the
    /// clock only ever asks for ±[`MAX_STRETCH`]); others are ignored as nonsense.
    pub fn set_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() && ratio > 0.0 {
            self.ratio = ratio;
        }
    }

    /// Output frames per input frame as it stands.
    #[cfg(test)]
    #[must_use]
    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    /// Resample one block of interleaved stereo samples into `out`, which is cleared first.
    ///
    /// The last interval of a block is left for the next call: the frame after it is not known yet,
    /// and holding it keeps the stream continuous instead of repeating a sample at every boundary.
    pub fn process(&mut self, input: &[i16], out: &mut Vec<i16>) {
        out.clear();
        let frames = input.len() / 2;
        if frames == 0 {
            return;
        }
        let frame = |index: usize| -> [i16; 2] { [input[2 * index], input[2 * index + 1]] };
        // Never interpolate past the block's last frame: that interval waits for the next block.
        let limit = frames as f64 - 1.0;
        let step = 1.0 / self.ratio;
        let mut pos = self.pos;
        while pos < limit {
            let sample = if pos < 0.0 {
                // Between the previous block's last frame and this one's first.
                lerp(self.prev, frame(0), 1.0 + pos)
            } else {
                let index = pos.floor();
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let index = index as usize;
                lerp(frame(index), frame(index + 1), pos - index as f64)
            };
            out.push(sample[0]);
            out.push(sample[1]);
            pos += step;
        }
        self.pos = pos - frames as f64;
        self.prev = frame(frames - 1);
    }
}

/// One stereo frame between two others, `t` from 0 (the first) to 1 (the second).
fn lerp(from: [i16; 2], to: [i16; 2], t: f64) -> [i16; 2] {
    let at = |a: i16, b: i16| -> i16 {
        let value = f64::from(a) + (f64::from(b) - f64::from(a)) * t;
        // Rounded to the nearest step and clamped: the result is between the two inputs.
        #[allow(clippy::cast_possible_truncation)]
        let value = value
            .round()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        value
    };
    [at(from[0], to[0]), at(from[1], to[1])]
}

/// The queue-fill controller and the resampler it drives.
///
/// `queued_frames` is what the playback queue holds right now (stereo frames, not samples). Under the
/// target the stream is stretched a hair, over it compressed, so the fill returns to the target
/// instead of drifting away from it.
#[derive(Debug, Clone)]
pub struct Clock {
    /// The fill the controller aims for, in stereo frames.
    target_frames: f64,
    /// The correction in use, in [-MAX_STRETCH, MAX_STRETCH].
    stretch: f64,
    resampler: Resampler,
}

impl Clock {
    /// A clock aiming at `target_secs` of queued sound at `sample_rate` frames per second.
    #[must_use]
    pub fn new(sample_rate: f64, target_secs: f64) -> Clock {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            32_728.0
        };
        let target_secs = if target_secs.is_finite() && target_secs > 0.0 {
            target_secs
        } else {
            0.25
        };
        Clock {
            target_frames: sample_rate * target_secs,
            stretch: 0.0,
            resampler: Resampler::new(),
        }
    }

    /// The fill the controller aims for, in stereo frames.
    #[must_use]
    pub fn target_frames(&self) -> f64 {
        self.target_frames
    }

    /// The correction in use: +0.001 is 0.1% more samples out than in.
    #[must_use]
    pub fn stretch(&self) -> f64 {
        self.stretch
    }

    /// Correct the rate for the current fill and resample one block into `out`.
    pub fn process(&mut self, queued_frames: f64, input: &[i16], out: &mut Vec<i16>) {
        let error = if self.target_frames > 0.0 && queued_frames.is_finite() {
            (self.target_frames - queued_frames) / self.target_frames
        } else {
            0.0
        };
        let wanted = (error * GAIN).clamp(-MAX_STRETCH, MAX_STRETCH);
        self.stretch =
            (self.stretch + (wanted - self.stretch) * SLEW).clamp(-MAX_STRETCH, MAX_STRETCH);
        self.resampler.set_ratio(1.0 + self.stretch);
        self.resampler.process(input, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block of `frames` stereo frames, both channels equal to the frame's index.
    fn block(values: &[i16]) -> Vec<i16> {
        values.iter().flat_map(|v| [*v, *v]).collect()
    }

    /// The left channel of an interleaved stereo buffer.
    fn left(samples: &[i16]) -> Vec<i16> {
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| pair[0])
            .collect()
    }

    #[test]
    fn an_equal_ratio_passes_the_stream_through() {
        let mut resampler = Resampler::new();
        assert_eq!(resampler.ratio(), 1.0);
        let mut out = Vec::new();
        resampler.process(&block(&[1, 2, 3]), &mut out);
        assert_eq!(
            left(&out),
            vec![1, 2],
            "the last frame waits for the next block"
        );
        resampler.process(&block(&[4, 5, 6]), &mut out);
        assert_eq!(
            left(&out),
            vec![3, 4, 5],
            "the held frame comes first, then the block"
        );
    }

    #[test]
    fn a_ratio_above_one_stretches_with_interpolation() {
        let mut resampler = Resampler::new();
        resampler.set_ratio(2.0);
        let mut out = Vec::new();
        resampler.process(&block(&[0, 10, 20, 30]), &mut out);
        assert_eq!(left(&out), vec![0, 5, 10, 15, 20, 25]);
        assert_eq!(out.len() / 2, 6, "two outputs per input frame");
    }

    #[test]
    fn a_ratio_below_one_compresses() {
        let mut resampler = Resampler::new();
        resampler.set_ratio(0.5);
        let mut out = Vec::new();
        resampler.process(&block(&[0, 10, 20, 30]), &mut out);
        assert_eq!(left(&out), vec![0, 20], "one output every two input frames");
    }

    #[test]
    fn the_clock_bounds_its_correction() {
        let mut clock = Clock::new(32_728.0, 0.25);
        for _ in 0..200 {
            clock.process(0.0, &block(&[0, 0, 0, 0]), &mut Vec::new());
        }
        assert!(
            (clock.stretch() - MAX_STRETCH).abs() < 1e-9,
            "an empty queue stretches, up to the cap"
        );
        let mut resampler = Resampler::new();
        resampler.set_ratio(f64::NAN);
        assert_eq!(resampler.ratio(), 1.0, "a nonsense ratio is ignored");
        resampler.set_ratio(-2.0);
        assert_eq!(resampler.ratio(), 1.0);
    }

    #[test]
    fn the_clock_stretches_under_the_target_and_compresses_over_it() {
        let mut clock = Clock::new(32_728.0, 0.25);
        let target = clock.target_frames();
        assert!(target > 8_000.0, "a quarter second of this core's frames");
        clock.process(0.0, &block(&[0, 0, 0, 0]), &mut Vec::new());
        assert!(clock.stretch() > 0.0, "an empty queue stretches");
        for _ in 0..200 {
            clock.process(target * 10.0, &block(&[0, 0, 0, 0]), &mut Vec::new());
        }
        assert!(
            (clock.stretch() + MAX_STRETCH).abs() < 1e-9,
            "a full queue compresses to the other cap"
        );
    }

    /// One video tick's worth of the core's samples, as the emulator loop drains them.
    fn tick_block(fps: f64, sample_rate: f64, produced_ratio: f64) -> Vec<i16> {
        let frames = (sample_rate * produced_ratio / fps).round() as usize;
        vec![0i16; frames * 2]
    }

    /// The device's side: it takes this many stereo frames per video tick whatever is queued.
    fn tick_frames(fps: f64, sample_rate: f64) -> f64 {
        sample_rate / fps
    }

    /// Two minutes of a core that runs `produced_ratio` of the device's rate, starting from the
    /// target fill. Returns how many callbacks starved, and the fill at the end, in seconds.
    fn simulate(clocked: bool, produced_ratio: f64) -> (u64, f64) {
        const FPS: f64 = 59.826;
        const RATE: f64 = 32_728.0;
        let target = RATE * 0.25;
        let max = RATE * 0.5;
        let mut clock = Clock::new(RATE, 0.25);
        let mut fill = target;
        let mut starved = 0u64;
        let mut out = Vec::new();
        for _ in 0..7_200 {
            fill -= tick_frames(FPS, RATE);
            if fill < 0.0 {
                // A callback found the queue short: it plays silence and the fill carries on from
                // the samples that arrived meanwhile.
                starved += 1;
                fill = 0.0;
            }
            let input = tick_block(FPS, RATE, produced_ratio);
            if clocked {
                clock.process(fill, &input, &mut out);
                let produced = f64::from(u32::try_from(out.len() / 2).unwrap_or(0));
                fill = (fill + produced).min(max);
            } else {
                let produced = f64::from(u32::try_from(input.len() / 2).unwrap_or(0));
                fill = (fill + produced).min(max);
            }
        }
        (starved, fill / RATE)
    }

    #[test]
    fn a_slow_core_keeps_the_queue_full_where_it_would_starve_without_the_clock() {
        let (starved_without, fill_without) = simulate(false, 0.997);
        assert!(
            starved_without > 0,
            "the simulation must actually starve: {starved_without}"
        );
        assert!(
            fill_without < 0.02,
            "the queue drains without the clock: {fill_without:.3} s"
        );
        let (starved_with, fill_with) = simulate(true, 0.997);
        assert_eq!(starved_with, 0, "the clock keeps a callback from starving");
        assert!(
            (fill_with - 0.25).abs() < 0.05,
            "the fill is held near the target: {fill_with:.3} s"
        );
    }

    #[test]
    fn a_fast_core_is_compressed_back_to_the_target() {
        let (starved, fill) = simulate(true, 1.003);
        assert_eq!(starved, 0);
        assert!(
            (fill - 0.25).abs() < 0.05,
            "the queue does not grow past the target: {fill:.3} s"
        );
    }
}
