//! The thread that owns the core.
//!
//! `retro-rs` keeps the loaded core in a thread-local, so the emulator is created, run and saved on
//! this one thread for its whole life. It paces itself to the core's own fps (`59.826` for this DS
//! core) and never looks at the webview: the page's refresh only decides how often it reads the
//! mailbox.
//!
//! The emulator-host modules hang off this one: [`audio`] wraps the core's sound in the queue-fill
//! clock, [`feed`] reads this player's state for the page and the relay, [`report`] and [`ram`]
//! read the game out of memory, [`sram`] owns the battery save, [`script`] holds the input script,
//! [`net`] is the relay client, [`control`] is the closed-loop driver and [`headless`] runs the
//! emulator without a window. The keyboard and gamepad mappings live in the crate's `input` and
//! `pad` modules.

pub mod audio;
pub mod clock;
#[cfg(unix)]
pub mod control;
pub mod feed;
pub mod headless;
pub mod net;
pub(crate) mod ram;
pub mod report;
pub mod script;
mod species;
pub mod sram;
pub mod trade;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use retro_rs::Emulator;
use retro_rs::input::{Input, Pointer};

use self::audio::Pusher;
use crate::frame::{self, FORMAT_XRGB8888, Frame, Header};
use crate::hub::{Controls, Hub};
use crate::pad::{self, Hotkey};

/// What the emulator thread needs to start.
pub struct Config {
    pub core: PathBuf,
    pub rom: PathBuf,
    /// Battery save read at start and written back as it changes (a scratch copy, never the original).
    pub sav: Option<PathBuf>,
    /// Hold this joypad button for a few frames every `every` frames (the bench's way past the title).
    pub tap: Option<(u32, u64)>,
    /// A scripted session's input (`script`): the same lines `--headless --script` holds, so a walk
    /// into the grass can be replayed in the window.
    pub script: Vec<script::Step>,
    /// The speed the session starts at: 1×, or 2–4× (souldew's turbo) without pressing the pad.
    pub speed: u8,
    /// A savestate to jump to once the core is loaded (a driver's `battle-start.state`), so a check can
    /// start in a battle instead of walking there.
    pub load_state: Option<PathBuf>,
    /// Where timestamped backups of `sav` go before the session (None: no backup).
    pub backup_dir: Option<PathBuf>,
    /// This player's name on the relay and in the page's panel.
    pub player: String,
    /// Relay to send this player's state to and receive the room's from (None: play alone).
    pub relay: Option<net::RelayConfig>,
    /// Page trade actions for the windowed session (`Session::start` fills this).
    pub trade: Option<crate::trade::Inbox>,
    /// Page battle actions for the windowed session (`Session::start` fills this).
    pub battle: Option<crate::battle::Inbox>,
    /// Whether the shared world starts on (the page's switch can still flip it in the window).
    pub shared_world: bool,
}

/// Frames a tapped button stays held, as the old frontend's tap did.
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
        .spawn(move || run(config, &hub, &controls, audio.as_ref(), &running))
        .expect("spawn the emulator thread")
}

/// How the session plays: paused, and how many emulator frames a displayed frame is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Playback {
    paused: bool,
    /// Emulator frames per displayed frame: 1×, 2×, 3× or 4× (souldew's turbo).
    speed: u8,
}

impl Default for Playback {
    fn default() -> Self {
        Playback {
            paused: false,
            speed: 1,
        }
    }
}

impl Playback {
    /// Pause toggles stepping, turbo steps the speed: souldew's two actions.
    fn apply(&mut self, hotkey: Hotkey) {
        match hotkey {
            Hotkey::Pause => {
                self.paused = !self.paused;
                eprintln!("pause: {}", if self.paused { "paused" } else { "running" });
            }
            Hotkey::Turbo => {
                self.speed = pad::turbo_after_step(self.speed);
                eprintln!("turbo: {}x", self.speed);
            }
        }
    }

    /// Emulator frames to run per displayed frame: none while paused.
    fn frames_per_tick(&self) -> u64 {
        if self.paused {
            0
        } else {
            u64::from(self.speed)
        }
    }

    /// Sound stays off while paused and while fast-forwarding (the core's samples would play at the
    /// turbo speed, as RetroArch's fast-forward is silent too).
    fn silent(&self) -> bool {
        self.paused || self.speed > 1
    }
}

/// The spike has no command-line switch for where backups go or which relay to join — the app's
/// launcher fills those in [`Config`] from the player's config file. A diagnostic run can name them
/// in the environment instead, which is what lets `--bench` exercise the same paths.
fn backup_dir_from_env() -> Option<PathBuf> {
    std::env::var_os("RYU_BACKUP_DIR").map(PathBuf::from)
}

fn relay_from_env(player: &str) -> Option<net::RelayConfig> {
    let url = std::env::var("RYU_RELAY")
        .ok()
        .filter(|url| !url.is_empty())?;
    Some(net::RelayConfig {
        url,
        room: std::env::var("RYU_ROOM")
            .unwrap_or_else(|_| crate::launcher::room::DEFAULT.into()),
        player: std::env::var("RYU_PLAYER").unwrap_or_else(|_| player.to_string()),
    })
}

fn run(
    mut config: Config,
    hub: &Hub,
    controls: &Controls,
    audio: Option<&Pusher>,
    running: &AtomicBool,
) {
    let source_rom = config.rom.clone();
    let (core_rom, world_available) = crate::shared::runtime::patched_rom(&source_rom);
    let mut emu = Emulator::create(&config.core, &core_rom);
    // A timestamped copy of the save before the session touches it, as the window's frontend does.
    let backup_dir = config.backup_dir.clone().or_else(backup_dir_from_env);
    let mut cleaning = crate::shared::saveclean::SaveCleaning::ALLOWED;
    if let Some(sav) = &config.sav {
        let start = crate::shared::saveclean::start_save(sav, backup_dir.as_deref());
        cleaning = start.cleaning;
        if backup_dir.is_some() {
            match start.backup {
                Ok(Some(copy)) => eprintln!("backup: {}", copy.display()),
                Ok(None) => eprintln!(
                    "backup: {} does not exist yet; nothing to copy",
                    sav.display()
                ),
                Err(err) => eprintln!("backup failed ({err}); continuing without a copy"),
            }
        }
        match start.clean {
            crate::shared::saveclean::StartClean::Cleaned { removed } => {
                eprintln!("save cleaning: removed {removed} ghost record(s) before loading {}", sav.display());
            }
            crate::shared::saveclean::StartClean::Clean => {}
            crate::shared::saveclean::StartClean::Refused(err) => {
                eprintln!("save cleaning: {err}; starting without cleaning the save");
            }
        }
        match sram::load(&mut emu, sav) {
            Ok(0) => eprintln!(
                "battery save: {} not found; starting without one",
                sav.display()
            ),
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
    if let Some(state) = &config.load_state {
        match std::fs::read(state) {
            Ok(bytes) if emu.load(&bytes) => eprintln!("state: loaded {}", state.display()),
            Ok(bytes) => eprintln!(
                "state: the core refused {} ({} bytes); starting from the save",
                state.display(),
                bytes.len()
            ),
            Err(err) => eprintln!("state: cannot read {}: {err}", state.display()),
        }
    }
    let mut saver = config
        .sav
        .as_ref()
        .map(|sav| sram::Saver::new(sav, fps).seeded(emu.save_ram()));

    let relay = config.relay.clone().or_else(|| {
        let from_env = relay_from_env(&config.player);
        if let Some(config) = &from_env {
            eprintln!("relay: RYU_RELAY names {}", config.url);
        }
        from_env
    });
    // The hello name is the relay's player when RYU_PLAYER overrides it: ignore that same name.
    let world_player = relay
        .as_ref()
        .map_or_else(|| config.player.clone(), |relay| relay.player.clone());
    // The page's panel and the relay both get this state; a session without them keeps running.
    let mut feed = match feed::Feed::new(&config.rom, fps, &config.player, relay) {
        Ok(feed) => Some(feed),
        Err(err) => {
            eprintln!("feed: {err}; the page will show no stats");
            None
        }
    };
    let relay_sender = feed.as_ref().and_then(feed::Feed::relay_sender);
    let save_path = config.sav.clone();
    let mut world = crate::shared::runtime::WorldRuntime::new(
        &source_rom,
        &world_player,
        relay_sender.clone(),
        world_available,
    );
    world.set_cleaning(cleaning);
    let mut trade = config.trade.take().map(|inbox| {
        trade::TradeRuntime::new(
            &source_rom,
            Some(inbox),
            relay_sender.clone(),
            crate::trade::journal::Journal::new(crate::launcher::config::trades_file()),
            save_path,
        )
    });
    let mut battle = config.battle.take().map(|inbox| {
        crate::battle::runtime::BattleRuntime::new(
            &source_rom,
            &world_player,
            Some(inbox),
            relay_sender.clone(),
        )
    });

    let mut gamepads = pad::Gamepads::open();
    let mut aural = audio::Aural::new(audio.cloned(), sample_rate);
    let mut playback = Playback {
        paused: false,
        speed: config.speed.clamp(1, 4),
    };
    let frame_time = Duration::from_secs_f64(1.0 / fps);
    let mut pixels: Vec<u8> = Vec::with_capacity(width * height * 4);
    let mut next_frame = Instant::now();
    let mut frames: u64 = 0;
    let mut a_prev = false;
    let mut last_clock_log = Instant::now();

    while running.load(Ordering::Relaxed) {
        // The pad and the page's keys flip the same switches; both act on the press.
        let device = gamepads.poll();
        for hotkey in controls.take_switches().into_iter().chain(device.hotkeys) {
            playback.apply(hotkey);
        }
        let mask = controls.mask()
            | device.mask
            | tap_mask(frames + 1, config.tap)
            | script::mask_at(&config.script, frames + 1);
        let pointer = controls.touch().map(|point| Pointer(vec![point]));
        let inputs = [Input {
            joypad: Some(crate::input::buttons_from_mask(mask)),
            pointer,
            ..Input::default()
        }];
        // None while paused; N frames per displayed one at N× (souldew's turbo steps 2/3/4).
        let steps = playback.frames_per_tick();

        for _ in 0..steps {
            let next_frame = frames + 1;
            let a_now = mask & (1u16 << crate::input::libretro_id::A) != 0;
            let a_pressed = a_now && !a_prev;
            a_prev = a_now;
            // No ghost talk while a battle event is being prepared or the link runs.
            let talk_enabled = controls.shared_world()
                && !battle.as_ref().is_some_and(|battle| battle.blocks_trigger());
            let trigger = world.pre_frame(&mut emu, next_frame, a_pressed, talk_enabled);
            if let Some(event) = trigger {
                if let Some(trade) = trade.as_mut() {
                    trade.on_trigger(event.clone(), next_frame);
                }
                if let Some(battle) = battle.as_mut() {
                    battle.on_trigger(event, next_frame);
                }
            }
            emu.run(&inputs);
            frames += 1;
            // Drained every frame either way, so the core's buffer never grows.
            let samples = emu.peek_audio_sample(<[i16]>::to_vec);
            if !playback.silent() {
                aural.collect(&samples);
            }
            if let Some(saver) = saver.as_mut() {
                match saver.tick(&emu, frames) {
                    Ok(true) => {
                        world.on_battery_save(frames);
                        if let Some(trade) = trade.as_mut() {
                            trade.on_battery_save(&emu, frames);
                        }
                    }
                    Ok(false) => {}
                    Err(err) => eprintln!("battery save: {err}"),
                }
            }
        }

        // Paused shows the frame that stopped; a running tick shows the last one it stepped.
        if steps > 0 {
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
        }
        if playback.silent() {
            aural.silence();
        } else {
            aural.play();
        }

        let mut relay_trades = Vec::new();
        if let Some(feed) = feed.as_mut() {
            if steps > 0 {
                feed.read(&emu, frames, hub);
            }
            relay_trades = feed.pump(
                hub,
                feed::Status {
                    paused: playback.paused,
                    speed: playback.speed,
                    pad: gamepads.name(),
                },
            );
        }
        let mut refresh = false;
        // The shared world cleans the settled save before the trade check reads the flushed file.
        world.pump(
            &mut emu,
            frames,
            controls.shared_world(),
            &mut saver,
            Some(hub),
            &relay_trades,
        );
        if let Some(trade) = trade.as_mut() {
            refresh = trade.pump(
                &mut emu,
                &mut feed,
                hub,
                &relay_trades,
                frames,
                &|name| world.friend_present(name),
            );
        }
        if let Some(battle) = battle.as_mut() {
            battle.pump(
                &mut emu,
                hub,
                &relay_trades,
                frames,
                &|name| world.friend_present(name),
            );
        }
        if refresh && let Some(feed) = feed.as_mut() {
            feed.read(&emu, frames, hub);
        }
        if last_clock_log.elapsed() >= audio::REPORT_EVERY {
            last_clock_log = Instant::now();
            let (fill, stretch) = aural.state();
            eprintln!(
                "audio clock: fill {fill:.2} s, correction {:+.2}%",
                stretch * 100.0
            );
        }

        next_frame += frame_time;
        let now = Instant::now();
        if next_frame > now {
            std::thread::sleep(next_frame - now);
        } else {
            next_frame = now;
        }
    }

    if saver.is_some() {
        world.before_final_flush(&mut emu, "session exit");
    }
    if let Some(saver) = saver.as_mut() {
        match saver.flush(&emu) {
            Ok(true) => {
                eprintln!("battery save: written on exit");
                if let Some(trade) = trade.as_mut() {
                    trade.on_battery_save(&emu, frames);
                }
            }
            Ok(false) => eprintln!("battery save: unchanged; nothing written"),
            Err(err) => eprintln!("battery save: {err}"),
        }
    }
    // Leave no sound queued for the next session: its clock starts from an empty queue.
    aural.silence();
    hub.stop();
    eprintln!("emulator: stopped after {frames} frames");
}

/// The joypad mask of the bench's periodic tap: `<button>:<every>`.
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
pub(crate) fn sane_fps(fps: f64) -> f64 {
    if fps.is_finite() && fps > 1.0 {
        fps
    } else {
        60.0
    }
}

/// DS main RAM seen through the core's memory map, or its system RAM as fallback.
pub(crate) fn ram_view(emu: &Emulator) -> ram::RamView<'_> {
    match emu.memory_ref(ram::DS_RAM_START as usize) {
        Ok(data) if !data.is_empty() => ram::RamView::new(data, ram::RamSource::MemoryMap),
        _ => ram::RamView::new(emu.system_ram_ref(), ram::RamSource::SystemRam),
    }
}

/// Write `bytes` into DS main RAM at `addr`, through the same memory the reads see (the core's
/// memory map, or its system RAM as fallback, as [`ram_view`] chooses).
// Only the Unix control driver writes until the trade executor does.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn write_ram(emu: &mut Emulator, addr: u32, bytes: &[u8]) -> Result<(), String> {
    let end = u64::from(addr) + bytes.len() as u64;
    if addr < ram::DS_RAM_START || end > u64::from(ram::DS_RAM_END) {
        return Err(format!("0x{addr:08X}+{} is outside DS main RAM", bytes.len()));
    }
    let at = addr as usize;
    let region = emu.memory_regions().into_iter().find(|mr| {
        (mr.select == 0 || at & mr.select != 0) && at >= mr.start && at < mr.start + mr.len
    });
    let memory: &mut [u8] = match region {
        Some(region) => emu
            .memory_ref_mut(&region, at)
            .map_err(|err| format!("0x{addr:08X} is not writable: {err:?}"))?,
        None => emu
            .system_ram_mut()
            .get_mut((addr - ram::DS_RAM_START) as usize..)
            .ok_or_else(|| format!("0x{addr:08X} is past the core's system RAM"))?,
    };
    memory
        .get_mut(..bytes.len())
        .ok_or_else(|| format!("0x{addr:08X}+{} runs past the mapped RAM", bytes.len()))?
        .copy_from_slice(bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u32 = crate::input::libretro_id::A;

    #[test]
    fn the_tap_holds_a_few_frames_each_period() {
        assert_eq!(tap_mask(89, Some((A, 90))), 0, "the period has not come");
        assert_eq!(
            tap_mask(90, Some((A, 90))),
            1 << A,
            "first frame of the period"
        );
        assert_eq!(
            tap_mask(95, Some((A, 90))),
            1 << A,
            "still held after five frames"
        );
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

    #[test]
    fn pause_toggles_and_silences_the_sound() {
        let mut playback = Playback::default();
        assert_eq!((playback.frames_per_tick(), playback.silent()), (1, false));
        playback.apply(Hotkey::Pause);
        assert!(playback.paused);
        assert_eq!(playback.frames_per_tick(), 0, "no frame is stepped");
        assert!(playback.silent());
        playback.apply(Hotkey::Pause);
        assert!(!playback.paused);
        assert_eq!(playback.frames_per_tick(), 1);
    }

    #[test]
    fn turbo_steps_the_frames_per_tick_to_four_and_back() {
        let mut playback = Playback::default();
        for (expected, silent) in [(2, true), (3, true), (4, true), (1, false)] {
            playback.apply(Hotkey::Turbo);
            assert_eq!(playback.speed, expected);
            assert_eq!(playback.frames_per_tick(), u64::from(expected));
            assert_eq!(playback.silent(), silent, "fast-forward is silent");
        }
    }
}
