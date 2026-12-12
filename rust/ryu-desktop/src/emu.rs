//! The thread that owns the core.
//!
//! `retro-rs` keeps the loaded core in a thread-local, so the emulator is created, run and saved on
//! this one thread for its whole life. It paces itself to the core's own fps (`59.826` for this DS
//! core) and never looks at the webview: the page's refresh only decides how often it reads the
//! mailbox.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use retro_rs::Emulator;
use retro_rs::input::{Input, Pointer};
use ryu_frontend::Pusher;

use crate::frame::{self, FORMAT_XRGB8888, Frame, Header};
use crate::hub::{Controls, Hub};

/// What the emulator thread needs to start.
pub struct Config {
    pub core: PathBuf,
    pub rom: PathBuf,
    /// Battery save read at start and written back as it changes (a scratch copy, never the original).
    pub sav: Option<PathBuf>,
    /// Hold this joypad button for a few frames every `every` frames (the bench's way past the title).
    pub tap: Option<(u32, u64)>,
    /// Where timestamped backups of `sav` go before the session (None: no backup).
    pub backup_dir: Option<PathBuf>,
    /// This player's name on the relay and in the page's panel.
    pub player: String,
    /// Relay to send this player's state to and receive the room's from (None: play alone).
    pub relay: Option<ryu_frontend::net::RelayConfig>,
}

/// Frames a tapped button stays held, as `ryu-frontend --tap` does.
const TAP_HOLD: u64 = 6;

/// Start the emulator thread; it stops when `running` goes false.
pub fn spawn(
    config: Config,
    hub: Arc<Hub>,
    controls: Arc<Controls>,
    audio: Option<Pusher>,
    running: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("ryu-emu".into())
        .spawn(move || run(&config, &hub, &controls, audio.as_ref(), &running))
        .expect("spawn the emulator thread")
}

fn run(
    config: &Config,
    hub: &Hub,
    controls: &Controls,
    audio: Option<&Pusher>,
    running: &AtomicBool,
) {
    let mut emu = Emulator::create(&config.core, &config.rom);
    if let Some(sav) = &config.sav {
        match ryu_frontend::sram::load(&mut emu, sav) {
            Ok(0) => eprintln!("battery save: {} not found; starting without one", sav.display()),
            Ok(n) => eprintln!("battery save: loaded {n} bytes from {}", sav.display()),
            Err(err) => eprintln!("battery save: {err}"),
        }
    }
    // One frame so the core publishes its framebuffer size, pixel format, fps and sample rate.
    emu.run(&[]);
    let fps = sane_fps(emu.get_video_fps());
    let (width, height) = emu.framebuffer_size();
    let format = emu.pixel_format();
    let sample_rate = emu.get_audio_sample_rate();
    // The page speaks in these pixels; the touch split between the two screens follows them.
    controls.set_frame_size(
        u16::try_from(width).unwrap_or(256),
        u16::try_from(height).unwrap_or(384),
    );
    eprintln!(
        "core loaded: {width}x{height} px, {fps:.3} fps, {sample_rate:.0} Hz, format {format:?}"
    );
    if format != retro_rs::libretro::retro_pixel_format::RETRO_PIXEL_FORMAT_XRGB8888 {
        eprintln!("video: core is not XRGB8888; the page will show the bytes as they are");
    }
    let mut saver = config.sav.as_ref().map(|sav| {
        ryu_frontend::sram::Saver::new(sav, fps).seeded(emu.save_ram())
    });

    let frame_time = Duration::from_secs_f64(1.0 / fps);
    let mut pixels: Vec<u8> = Vec::with_capacity(width * height * 4);
    let mut next_frame = Instant::now();
    let mut frames: u64 = 0;

    while running.load(Ordering::Relaxed) {
        let mask = controls.mask() | tap_mask(frames + 1, config.tap);
        let pointer = controls.touch().map(|point| Pointer(vec![point]));
        emu.run(&[Input {
            joypad: Some(ryu_frontend::input::buttons_from_mask(mask)),
            pointer,
            ..Input::default()
        }]);
        frames += 1;

        let pitch = emu.framebuffer_pitch();
        let published = emu.peek_framebuffer(|src| {
            frame::pack(src, pitch, width, height, &mut pixels);
        });
        if published.is_ok() {
            #[allow(clippy::cast_possible_truncation)]
            let header = Header {
                index: frames,
                unix_ns: unix_ns(SystemTime::now()),
                width: width as u16,
                height: height as u16,
                format: FORMAT_XRGB8888,
            };
            hub.publish(Frame {
                header,
                pixels: std::mem::take(&mut pixels),
            });
        }

        // Drained every frame either way, so the core's buffer never grows.
        let samples = emu.peek_audio_sample(<[i16]>::to_vec);
        if let Some(audio) = audio {
            audio.push(&samples);
        }
        if let Some(saver) = saver.as_mut()
            && let Err(err) = saver.tick(&emu, frames)
        {
            eprintln!("battery save: {err}");
        }

        next_frame += frame_time;
        let now = Instant::now();
        if next_frame > now {
            std::thread::sleep(next_frame - now);
        } else {
            next_frame = now;
        }
    }

    if let Some(saver) = saver.as_mut() {
        match saver.flush(&emu) {
            Ok(true) => eprintln!("battery save: written on exit"),
            Ok(false) => eprintln!("battery save: unchanged; nothing written"),
            Err(err) => eprintln!("battery save: {err}"),
        }
    }
    hub.stop();
    eprintln!("emulator: stopped after {frames} frames");
}

/// The joypad mask of the bench's periodic tap: `ryu-frontend --tap <button>:<every>`.
#[must_use]
fn tap_mask(frame: u64, tap: Option<(u32, u64)>) -> u16 {
    match tap {
        Some((button, every)) if every > 0 && frame >= every && frame % every < TAP_HOLD => {
            u16::try_from(1u32 << button).unwrap_or(0)
        }
        _ => 0,
    }
}

/// Nanoseconds since the Unix epoch: the timestamp the page subtracts from its own clock.
fn unix_ns(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The core's fps when it reports something usable, 60 otherwise.
fn sane_fps(fps: f64) -> f64 {
    if fps.is_finite() && fps > 1.0 { fps } else { 60.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u32 = ryu_frontend::input::libretro_id::A;

    #[test]
    fn the_tap_holds_a_few_frames_each_period() {
        assert_eq!(tap_mask(89, Some((A, 90))), 0, "the period has not come");
        assert_eq!(tap_mask(90, Some((A, 90))), 1 << A, "first frame of the period");
        assert_eq!(tap_mask(95, Some((A, 90))), 1 << A, "still held after five frames");
        assert_eq!(tap_mask(96, Some((A, 90))), 0, "released after six");
        assert_eq!(tap_mask(180, Some((A, 90))), 1 << A, "the next period");
    }

    #[test]
    fn no_tap_and_a_zero_period_press_nothing() {
        assert_eq!(tap_mask(90, None), 0);
        assert_eq!(tap_mask(90, Some((A, 0))), 0);
    }

    #[test]
    fn unix_ns_counts_from_the_epoch() {
        assert_eq!(unix_ns(UNIX_EPOCH), 0);
        assert_eq!(unix_ns(UNIX_EPOCH + Duration::from_secs(2)), 2_000_000_000);
    }

    #[test]
    fn sane_fps_falls_back_on_garbage() {
        assert_eq!(sane_fps(59.826), 59.826);
        assert_eq!(sane_fps(0.0), 60.0);
        assert_eq!(sane_fps(f64::NAN), 60.0);
    }
}
