//! The emulator thread's side of the sound, and the SDL queue the main thread opens.
//!
//! The core hands over one block of stereo samples per emulated frame; [`Aural`] collects a tick's
//! worth (all of them at 1×) and pushes them through [`super::clock`], which corrects the rate by a
//! hair for how full the playback queue is. That is what keeps the queue from starving (a hole) or
//! growing (a click) as the core's rate drifts away from the device's.
//!
//! The pure part (the controller and the resampler) is tested in `clock`; this file is the glue onto
//! one [`Pusher`], plus [`AudioPlayer`], the SDL output the main thread opens before the emulator
//! thread starts.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::clock::Clock;

/// Seconds of sound the clock aims to keep queued: half of the half-second buffer, so a late frame
/// has room above it and a burst has room below it.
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

fn open_audio(
    audio: &sdl3::AudioSubsystem,
    sample_rate: f64,
    max_queued: usize,
) -> Result<AudioOutput, String> {
    let spec = sdl3::audio::AudioSpec {
        freq: Some(sample_rate.round() as i32),
        channels: Some(2),
        format: Some(sdl3::audio::AudioFormat::s16_sys()),
    };
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let stats = Arc::new(AudioStats::default());
    // Playback starts only once the queue holds half its bound (the clock's target): the callbacks
    // before that write silence without consuming, so the first played sample is not a hole.
    stats.prime_samples.store(
        u64::try_from(max_queued / 2).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    let stream = audio
        .open_playback_stream(
            &spec,
            RingAudio {
                queue: Arc::clone(&queue),
                stats: Arc::clone(&stats),
            },
        )
        .map_err(|e| format!("audio stream: {e}"))?;
    stream.resume().map_err(|e| format!("audio resume: {e}"))?;
    Ok(AudioOutput {
        _stream: stream,
        queue,
        stats,
        max_queued,
    })
}

/// Samples produced by the emulator, drained by SDL on its own thread.
type SampleQueue = Arc<Mutex<VecDeque<i16>>>;

/// Counters that judge the sound without listening: a callback that ran out of samples
/// (a crackle), how many samples it filled with silence, how many a push threw away
/// because the queue was full, and how full the queue is right now.
#[derive(Debug, Default)]
pub struct AudioStats {
    underruns: AtomicU64,
    silent_samples: AtomicU64,
    dropped_samples: AtomicU64,
    /// Samples waiting in the queue: what the audio clock steers by.
    queued_samples: AtomicU64,
    /// Samples the queue must hold before the device plays any of them (the priming fill).
    prime_samples: AtomicU64,
    /// The device is playing: the queue reached its priming fill after the last clear.
    started: AtomicBool,
}

/// A snapshot of [`AudioStats`], for a host that reports numbers once a second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioCounters {
    /// Callbacks that had fewer samples than they asked for.
    pub underruns: u64,
    /// Samples those callbacks had to fill with silence.
    pub silent_samples: u64,
    /// Samples a push dropped because the queue was at `max_queued`.
    pub dropped_samples: u64,
    /// Samples in the queue at the moment of the snapshot.
    pub queued_samples: u64,
}

impl AudioStats {
    fn snapshot(&self) -> AudioCounters {
        AudioCounters {
            underruns: self.underruns.load(Ordering::Relaxed),
            silent_samples: self.silent_samples.load(Ordering::Relaxed),
            dropped_samples: self.dropped_samples.load(Ordering::Relaxed),
            queued_samples: self.queued_samples.load(Ordering::Relaxed),
        }
    }
}

/// Audio playback pushed into a bounded queue, so the frame loop never blocks.
pub struct AudioOutput {
    _stream: sdl3::audio::AudioStreamWithCallback<RingAudio>,
    queue: SampleQueue,
    stats: Arc<AudioStats>,
    /// The bound of the queue in samples: what tells the clock's target fill.
    max_queued: usize,
}

impl AudioOutput {
    /// The writing end, for a host that runs the emulator on another thread.
    pub fn pusher(&self) -> Pusher {
        Pusher {
            queue: Arc::clone(&self.queue),
            max_queued: self.max_queued,
            stats: Arc::clone(&self.stats),
        }
    }
}

/// Queue one frame of samples, keeping the queue under `max_queued` and counting what it drops.
fn push_into(queue: &SampleQueue, stats: &AudioStats, samples: &[i16], max_queued: usize) {
    let Ok(mut queue) = queue.lock() else {
        return;
    };
    queue.extend(samples.iter().copied());
    let excess = queue.len().saturating_sub(max_queued.max(1));
    if excess > 0 {
        queue.drain(..excess);
        stats
            .dropped_samples
            .fetch_add(u64::try_from(excess).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
    stats.queued_samples.store(
        u64::try_from(queue.len()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

/// The writing end of one [`AudioOutput`]: cloning it hands the queue to another thread.
#[derive(Clone)]
pub struct Pusher {
    queue: SampleQueue,
    max_queued: usize,
    stats: Arc<AudioStats>,
}

impl Pusher {
    /// Queue one frame of samples, dropping the oldest when the queue backs up.
    pub fn push(&self, samples: &[i16]) {
        push_into(&self.queue, &self.stats, samples, self.max_queued);
    }

    /// Samples waiting in the queue: how full the playback side is right now.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.queue.lock().map_or(0, |queue| queue.len())
    }

    /// Drop what is queued (a pause or a fast-forward falls silent at once); playback re-primes.
    pub fn clear(&self) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.clear();
        }
        self.stats.queued_samples.store(0, Ordering::Relaxed);
        self.stats.started.store(false, Ordering::Relaxed);
    }

    /// The underruns and drops seen so far.
    #[must_use]
    pub fn counters(&self) -> AudioCounters {
        self.stats.snapshot()
    }
}

/// SDL audio opened here and outliving the caller: SDL wants its main thread, so an embedding
/// host opens this in `main` and hands a [`Pusher`] to the thread that runs the emulator.
pub struct AudioPlayer {
    // Dropped last: SDL's audio subsystem needs the library alive.
    _audio: sdl3::AudioSubsystem,
    _sdl: sdl3::Sdl,
    output: AudioOutput,
}

impl AudioPlayer {
    /// Open the default output device at `sample_rate` (stereo, signed 16-bit).
    pub fn open(sample_rate: f64, max_queued: usize) -> Result<AudioPlayer, String> {
        // SDL would turn SIGTERM/SIGINT into a quit event in its own queue, which an audio-only
        // user never reads: the signal would be lost. The host program handles signals itself.
        sdl3::hint::set("SDL_NO_SIGNAL_HANDLERS", "1");
        let sdl = sdl3::init().map_err(|e| format!("SDL init: {e}"))?;
        let audio = sdl.audio().map_err(|e| format!("SDL audio: {e}"))?;
        let output = open_audio(&audio, sample_rate, max_queued)?;
        Ok(AudioPlayer {
            _audio: audio,
            _sdl: sdl,
            output,
        })
    }

    /// A queue writer for another thread, bounded to the queue's own size.
    #[must_use]
    pub fn pusher(&self) -> Pusher {
        self.output.pusher()
    }
}

struct RingAudio {
    queue: SampleQueue,
    stats: Arc<AudioStats>,
}

impl sdl3::audio::AudioCallback<i16> for RingAudio {
    fn callback(&mut self, stream: &mut sdl3::audio::AudioStream, requested: i32) {
        let wanted = usize::try_from(requested).unwrap_or(0);
        let out = match self.queue.lock() {
            Ok(mut queue) => callback_samples(&mut queue, &self.stats, wanted),
            Err(_) => {
                self.stats.underruns.fetch_add(1, Ordering::Relaxed);
                None
            }
        };
        // While the queue is still filling to its target, the device plays silence and keeps every
        // sample: the first played sample then finds a full queue, so the boot cannot underrun.
        let out = out.unwrap_or_else(|| vec![0; wanted]);
        let _ = stream.put_data_i16(&out);
    }
}

/// What one callback plays: `None` while the queue is still filling to its priming target (the
/// callback's caller writes silence and the queue keeps its samples), else exactly `wanted`
/// samples, with an underrun counted when the queue runs short.
fn callback_samples(queue: &mut VecDeque<i16>, stats: &AudioStats, wanted: usize) -> Option<Vec<i16>> {
    if !stats.started.load(Ordering::Relaxed) {
        let prime = usize::try_from(stats.prime_samples.load(Ordering::Relaxed)).unwrap_or(0);
        if queue.len() < prime.max(1) {
            return None;
        }
        stats.started.store(true, Ordering::Relaxed);
    }
    let mut out = Vec::with_capacity(wanted);
    while let Some(sample) = queue.pop_front() {
        if out.len() == wanted {
            queue.push_front(sample);
            break;
        }
        out.push(sample);
    }
    stats.queued_samples.store(
        u64::try_from(queue.len()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    if out.len() < wanted {
        let missing = wanted - out.len();
        stats.underruns.fetch_add(1, Ordering::Relaxed);
        stats.silent_samples.fetch_add(
            u64::try_from(missing).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        out.resize(wanted, 0);
    }
    Some(out)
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

    #[test]
    fn playback_waits_for_the_queue_to_reach_its_target_fill() {
        let stats = AudioStats::default();
        stats.prime_samples.store(8, Ordering::Relaxed);
        let mut queue: VecDeque<i16> = (0..6).collect();
        assert_eq!(
            callback_samples(&mut queue, &stats, 4),
            None,
            "under the target fill the device plays silence and keeps the samples"
        );
        assert_eq!(queue.len(), 6, "nothing was consumed while priming");
        queue.extend(6..8);
        assert_eq!(
            callback_samples(&mut queue, &stats, 4),
            Some(vec![0, 1, 2, 3]),
            "the target fill starts playback"
        );
        assert_eq!(stats.snapshot().underruns, 0, "priming is not an underrun");
        // Once started, a short queue is a real hole and is counted.
        assert_eq!(callback_samples(&mut queue, &stats, 6), Some(vec![4, 5, 6, 7, 0, 0]));
        let counters = stats.snapshot();
        assert_eq!((counters.underruns, counters.silent_samples), (1, 2));
        // A clear (pause, turbo) empties the queue and primes again.
        queue.clear();
        stats.started.store(false, Ordering::Relaxed);
        assert_eq!(callback_samples(&mut queue, &stats, 2), None);
    }

    #[test]
    fn a_push_keeps_the_queue_under_its_bound_and_counts_what_it_drops() {
        let queue: SampleQueue = Arc::new(Mutex::new(VecDeque::new()));
        let stats = Arc::new(AudioStats::default());
        push_into(&queue, &stats, &[1, 2, 3, 4], 4);
        assert_eq!(stats.snapshot().queued_samples, 4);
        assert_eq!(stats.snapshot().dropped_samples, 0);
        // The queue was full: the oldest samples go, the newest stay, and the drop is counted.
        push_into(&queue, &stats, &[5, 6, 7, 8], 4);
        let kept: Vec<i16> = queue.lock().expect("queue").iter().copied().collect();
        assert_eq!(kept, vec![5, 6, 7, 8]);
        assert_eq!(stats.snapshot().dropped_samples, 4);
        assert_eq!(
            stats.snapshot().queued_samples,
            4,
            "the fill follows the queue"
        );
    }

    #[test]
    fn push_keeps_the_newest_samples_and_counts_the_drops() {
        let queue: SampleQueue = Arc::new(Mutex::new(VecDeque::new()));
        let stats = AudioStats::default();
        push_into(&queue, &stats, &[1, 2, 3], 4);
        assert_eq!(samples(&queue), vec![1, 2, 3]);
        assert_eq!(stats.snapshot().dropped_samples, 0, "nothing to drop yet");
        push_into(&queue, &stats, &[4, 5, 6], 4);
        assert_eq!(samples(&queue), vec![3, 4, 5, 6], "the oldest two go");
        assert_eq!(stats.snapshot().dropped_samples, 2);
    }

    #[test]
    fn a_push_larger_than_the_queue_keeps_only_its_tail() {
        let queue: SampleQueue = Arc::new(Mutex::new(VecDeque::new()));
        let stats = AudioStats::default();
        push_into(&queue, &stats, &[1, 2, 3], 4);
        push_into(&queue, &stats, &[7; 6], 4);
        assert_eq!(samples(&queue), vec![7; 4]);
        assert_eq!(stats.snapshot().dropped_samples, 5, "three old and two new");
        let counters = stats.snapshot();
        assert_eq!(counters.underruns, 0, "nothing asked for samples yet");
    }

    fn samples(queue: &SampleQueue) -> Vec<i16> {
        queue.lock().expect("queue").iter().copied().collect()
    }
}
