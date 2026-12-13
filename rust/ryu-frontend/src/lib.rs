//! Minimal libretro frontend for Boundless Black 2.
//!
//! `ryu-frontend <core.so> <rom.nds>` opens a window running the ROM with sound,
//! maps the keyboard and any SDL gamepad to the DS buttons and the mouse (on the
//! bottom screen) to the touch screen, and every ~2 seconds dumps the B2W2 party
//! block read out of the core's memory map.
//!
//! `ryu-frontend <core.so> <rom.nds> --headless <frames>` skips SDL entirely and
//! only proves the core loads and the RAM dump works.

pub mod clock;
pub mod control;
pub mod input;
pub mod net;
pub mod pad;
mod png;
mod ram;
pub mod report;
pub mod script;
mod species;
pub mod sram;

use report::Reporter;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use retro_rs::Emulator;
use retro_rs::input::{Input, Pointer};
use retro_rs::libretro::retro_pixel_format::{
    self, RETRO_PIXEL_FORMAT_0RGB1555, RETRO_PIXEL_FORMAT_RGB565, RETRO_PIXEL_FORMAT_XRGB8888,
};
use sdl3::GamepadSubsystem;
use sdl3::event::{Event, WindowEvent};
use sdl3::gamepad::{Axis, Button, Gamepad};
use sdl3::joystick::JoystickId;
use sdl3::keyboard::Keycode;
use sdl3::mouse::MouseButton;
use sdl3::pixels::PixelFormat;

/// Fallback frame count when the window cannot be created (CI, no display).
const FALLBACK_HEADLESS_FRAMES: u64 = 300;

/// Window scaling applied to the core's framebuffer.
const WINDOW_SCALE: u32 = 2;

/// Seconds of sound the audio clock aims to keep queued: half of the half-second buffer, so a late
/// frame has room above it and a burst has room below it without changing the latency much.
const AUDIO_TARGET_SECS: f64 = 0.25;

/// The window title with the playback state appended.
const TITLE: &str = "ryu — Boundless Black 2";

/// Every pad button the DS has (read once per frame, mapped by `pad::joypad_id`).
const PAD_BUTTONS: [Button; 12] = [
    Button::South,
    Button::East,
    Button::North,
    Button::West,
    Button::LeftShoulder,
    Button::RightShoulder,
    Button::Back,
    Button::Start,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
];

/// The buttons counted when judging how much a device looks like a controller
/// (`pad::score`: ten or more earn a point).
const SCORED_BUTTONS: [Button; 16] = [
    Button::South,
    Button::East,
    Button::North,
    Button::West,
    Button::Back,
    Button::Guide,
    Button::Start,
    Button::LeftStick,
    Button::RightStick,
    Button::LeftShoulder,
    Button::RightShoulder,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
    Button::Touchpad,
];

/// Stick axes, counted the same way (two or more earn a point).
const SCORED_AXES: [Axis; 4] = [Axis::LeftX, Axis::LeftY, Axis::RightX, Axis::RightY];

/// Run the emulator with these options until the window closes (or the headless frames run out).
pub fn run(args: Args) -> Result<(), String> {
    let mut emu = Emulator::create(&args.core, &args.rom);
    // The save goes in before the first frame, as RetroArch loads `.srm` files.
    if let (Some(sav), Some(dir)) = (&args.sav, &args.backup_dir) {
        match sram::backup(dir, sav) {
            Ok(Some(copy)) => eprintln!("backup: {}", copy.display()),
            Ok(None) => eprintln!(
                "backup: {} does not exist yet; nothing to copy",
                sav.display()
            ),
            Err(err) => eprintln!("backup failed ({err}); continuing without a copy"),
        }
    }
    if let Some(sav) = &args.sav {
        let n = sram::load(&mut emu, sav)?;
        eprintln!("battery save: loaded {n} bytes from {}", sav.display());
    }
    // One frame so the core publishes its framebuffer size, pixel format and fps.
    emu.run(&[]);

    let fps = sane_fps(emu.get_video_fps());
    // Seeded with what was loaded, so a session that never saves writes nothing.
    let mut saver = args
        .sav
        .as_ref()
        .map(|sav| sram::Saver::new(sav, fps).seeded(emu.save_ram()));
    let sample_rate = emu.get_audio_sample_rate();
    let (fb_w, fb_h) = emu.framebuffer_size();
    let format = emu.pixel_format();
    eprintln!(
        "core loaded: {fb_w}x{fb_h} px, {fps:.3} fps, {sample_rate:.0} Hz, format {format:?}, {} memory regions",
        emu.memory_regions().len()
    );
    for (i, region) in emu.memory_regions().iter().enumerate() {
        eprintln!(
            "  region {i}: name={:?} start=0x{:08X} len=0x{:X} select=0x{:X}",
            region.name, region.start, region.len, region.select
        );
    }

    let steps = match &args.script {
        Some(path) => script::parse(
            &std::fs::read_to_string(path)
                .map_err(|err| format!("cannot read {}: {err}", path.display()))?,
        )?,
        None => Vec::new(),
    };
    if let Some(socket) = args.control.as_deref() {
        // The closed-loop driver: paused between commands, one JSON line back per command.
        let reporter = Reporter::new(&args.rom, fps, args.hex)?;
        return control::serve(&mut emu, socket, reporter, saver);
    }
    let dump = Reporter::new(&args.rom, fps, args.hex)?;
    // The game is read on its own thread, as ryu-desktop does: the battle heap read takes ~50 ms,
    // which on this thread would be a visible hitch every two seconds of a fight. The states go to
    // the relay from the reader; the read's own `[team]`/`[fight]` lines still print.
    let mut relay = args.relay.clone().map(net::Relay::spawn);
    let mut reader = report::AsyncReporter::spawn(dump, move |state| {
        if let Some(relay) = relay.as_mut() {
            relay.send(net::state_message(state));
        }
    })?;

    if let Some(frames) = args.headless {
        run_headless(
            &mut emu,
            frames,
            &mut reader,
            args.tap,
            &steps,
            saver.as_mut(),
        );
    } else if let Err(err) = run_windowed(
        &mut emu,
        fps,
        sample_rate,
        fb_w,
        fb_h,
        format,
        &mut reader,
        saver.as_mut(),
    ) {
        eprintln!(
            "window unavailable ({err}); falling back to {FALLBACK_HEADLESS_FRAMES} headless frames"
        );
        run_headless(
            &mut emu,
            FALLBACK_HEADLESS_FRAMES,
            &mut reader,
            args.tap,
            &steps,
            saver.as_mut(),
        );
    }

    if let Some(shot) = &args.shot {
        let pitch = emu.framebuffer_pitch();
        let (w, h) = emu.framebuffer_size();
        let mut pixels = Vec::new();
        emu.peek_framebuffer(|fb| convert(fb, pitch, w, h, format, &mut pixels))
            .map_err(|err| format!("no frame to save: {err:?}"))?;
        std::fs::write(shot, ppm(&pixels, w, h))
            .map_err(|err| format!("cannot write {}: {err}", shot.display()))?;
        eprintln!("screenshot: {}", shot.display());
    }

    if let Some(path) = &args.dump_ram {
        let view = ram_view(&emu);
        let bytes = view
            .bytes_at(
                ram::DS_RAM_START,
                (ram::DS_RAM_END - ram::DS_RAM_START) as usize,
            )
            .unwrap_or_default();
        std::fs::write(path, bytes)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        eprintln!("ram dump: {} bytes to {}", bytes.len(), path.display());
    }

    if let Some(mut saver) = saver
        && !saver.flush(&emu)?
    {
        eprintln!(
            "battery save: unchanged since the last write; {} left as is",
            saver.path().display()
        );
    }
    Ok(())
}

/// Arguments of the binary.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub core: PathBuf,
    pub rom: PathBuf,
    pub headless: Option<u64>,
    /// Battery save loaded at start and written back as it changes and on exit.
    pub sav: Option<PathBuf>,
    /// Where the timestamped backup of `sav` goes (`None` disables backups).
    pub backup_dir: Option<PathBuf>,
    /// Headless only: tap this joypad button every N frames (to get past menus).
    pub tap: Option<Tap>,
    /// Write the last frame to this file as a binary PPM.
    pub shot: Option<PathBuf>,
    /// Write the DS main RAM (from 0x02000000) to this file at the end.
    pub dump_ram: Option<PathBuf>,
    /// Send the team to this relay (`--relay`, `--room`, `--player`).
    pub relay: Option<net::RelayConfig>,
    /// Also print the raw party slots in hex.
    pub hex: bool,
    /// Headless only: input script (see `script.rs`).
    pub script: Option<PathBuf>,
    /// Answer commands on this Unix socket, one per line, instead of running free (see `control.rs`).
    pub control: Option<PathBuf>,
}

/// A zone id the ROM knows, with its place name. Without the ROM's table the id passes as is; with
/// it, ids the table does not name (boot-time noise, zones with no sign) are dropped.
fn checked_zone(
    zone: Option<u16>,
    places: Option<&ryu_core::places::Places>,
) -> (Option<u16>, Option<&str>) {
    match (zone, places) {
        (Some(z), Some(places)) => match places.name(z) {
            Some(name) => (Some(z), Some(name)),
            None => (None, None),
        },
        (zone, _) => (zone, None),
    }
}

/// One line per read: `#1 BULBA Lv11 33/33, ...`, with `(dead)` on the fallen.
fn team_summary(team: &[ryu_core::party::Mon]) -> String {
    team.iter()
        .map(|m| {
            let name = if m.nickname.is_empty() {
                String::new()
            } else {
                format!(" {}", m.nickname)
            };
            let dead = if m.dead { " (dead)" } else { "" };
            format!(
                "#{}{name} Lv{} {}/{}{dead}",
                m.species, m.level, m.hp, m.max_hp
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A button tapped periodically in headless runs.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Tap {
    pub button: u32,
    pub every: u64,
}

/// Frames a tapped button stays held.
const TAP_HOLD: u64 = 6;

impl Args {
    /// Play `rom` on the `core` in a window, with everything else off.
    pub fn new(core: impl Into<PathBuf>, rom: impl Into<PathBuf>) -> Args {
        Args {
            core: core.into(),
            rom: rom.into(),
            headless: None,
            sav: None,
            backup_dir: None,
            tap: None,
            shot: None,
            dump_ram: None,
            relay: None,
            hex: false,
            script: None,
            control: None,
        }
    }
}

impl Tap {
    /// `"a:60"` → tap A every 60 frames.
    fn parse(spec: &str) -> Result<Tap, String> {
        let (name, every) = spec
            .split_once(':')
            .ok_or_else(|| format!("--tap {spec:?}: expected <button>:<frames>"))?;
        let button = script::button_id(name)
            .ok_or_else(|| format!("--tap: unknown button {:?}", name.to_ascii_lowercase()))?;
        let every = every
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("--tap {spec:?}: frames must be a positive number"))?;
        Ok(Tap { button, every })
    }

    fn pressed(self, frame: u64) -> bool {
        frame >= self.every && frame % self.every < TAP_HOLD
    }
}

pub fn parse_args(mut argv: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional: Vec<String> = Vec::new();
    let mut headless = None;
    let mut sav = None;
    let mut backup_dir = None;
    let mut tap = None;
    let mut shot = None;
    let mut dump_ram = None;
    let mut relay_url = None;
    let mut room = None;
    let mut player = None;
    let mut hex = false;
    let mut script = None;
    let mut control = None;
    while let Some(arg) = argv.next() {
        match arg.as_str() {
            "--sav" => {
                sav = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--sav needs a path".to_string())?,
                ));
            }
            "--backup-dir" => {
                backup_dir = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--backup-dir needs a path".to_string())?,
                ));
            }
            "--hex" => hex = true,
            "--script" => {
                script = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--script needs a path".to_string())?,
                ));
            }
            "--control" => {
                control = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--control needs a socket path".to_string())?,
                ));
            }
            "--relay" | "--room" | "--player" => {
                let value = argv.next().ok_or_else(|| format!("{arg} needs a value"))?;
                match arg.as_str() {
                    "--relay" => relay_url = Some(value),
                    "--room" => room = Some(value),
                    _ => player = Some(value),
                }
            }
            "--dump-ram" => {
                dump_ram = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--dump-ram needs a path".to_string())?,
                ));
            }
            "--shot" => {
                shot = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--shot needs a path".to_string())?,
                ));
            }
            "--tap" => {
                let spec = argv
                    .next()
                    .ok_or_else(|| "--tap needs <button>:<frames>".to_string())?;
                tap = Some(Tap::parse(&spec)?);
            }
            "--headless" => {
                let count = argv
                    .next()
                    .ok_or_else(|| "--headless needs a frame count".to_string())?;
                let frames = count
                    .parse::<u64>()
                    .map_err(|_| format!("invalid frame count {count:?}"))?;
                headless = Some(frames);
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown option {other:?}"));
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return Err(format!(
            "usage: ryu-frontend <core.so> <rom.nds> [--sav <file>] [--backup-dir <dir>] [--headless <frames>] [--tap <button>:<frames>] (got {} paths)",
            positional.len()
        ));
    }
    Ok(Args {
        core: PathBuf::from(&positional[0]),
        rom: PathBuf::from(&positional[1]),
        headless,
        sav,
        backup_dir,
        tap,
        shot,
        dump_ram,
        relay: relay_url.map(|url| net::RelayConfig {
            url,
            room: room.unwrap_or_else(|| "boundless".into()),
            player: player
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "player".into()),
        }),
        hex,
        script,
        control,
    })
}

fn sane_fps(fps: f64) -> f64 {
    if fps.is_finite() && fps > 1.0 {
        fps
    } else {
        60.0
    }
}

#[allow(clippy::too_many_arguments)]
fn run_windowed(
    emu: &mut Emulator,
    fps: f64,
    sample_rate: f64,
    fb_w: usize,
    fb_h: usize,
    format: retro_pixel_format,
    reader: &mut report::AsyncReporter,
    mut saver: Option<&mut sram::Saver>,
) -> Result<(), String> {
    let sdl = sdl3::init().map_err(|e| format!("SDL init: {e}"))?;
    let video = sdl.video().map_err(|e| format!("SDL video: {e}"))?;
    let window = video
        .window(
            TITLE,
            fb_w as u32 * WINDOW_SCALE,
            fb_h as u32 * WINDOW_SCALE,
        )
        .position_centered()
        .build()
        .map_err(|e| format!("SDL window: {e}"))?;
    let mut canvas =
        sdl3::render::create_renderer(window, None).map_err(|e| format!("SDL renderer: {e:?}"))?;
    let texture_creator = canvas.texture_creator();
    let mut texture = texture_creator
        .create_texture_streaming(Some(PixelFormat::ARGB8888), fb_w as u32, fb_h as u32)
        .map_err(|e| format!("SDL texture: {e}"))?;

    // Half a second of stereo samples; enough to absorb jitter, small enough to stay in sync.
    let max_queued = (sample_rate * 2.0 * 0.5) as usize;
    let audio = sdl.audio().ok();
    let audio_output = audio
        .as_ref()
        .and_then(|audio| match open_audio(audio, sample_rate, max_queued) {
            Ok(output) => Some(output),
            Err(err) => {
                eprintln!("audio disabled: {err}");
                None
            }
        });
    // The audio clock steers the queue's fill toward half of that buffer, correcting the rate by a
    // hair so the queue neither starves nor grows as the core's own rate drifts.
    let mut clock = clock::Clock::new(sample_rate, AUDIO_TARGET_SECS);
    let mut resampled: Vec<i16> = Vec::new();

    let mut event_pump = sdl.event_pump().map_err(|e| format!("SDL events: {e}"))?;
    let mut pads = Pads::new(&sdl);
    let mut held: HashSet<Keycode> = HashSet::new();
    let mut mouse = (0.0f32, 0.0f32);
    let mut mouse_down = false;
    let mut pixels: Vec<u32> = Vec::with_capacity(fb_w * fb_h);
    let frame_time = Duration::from_secs_f64(1.0 / fps);
    let mut next_frame = Instant::now();
    let mut frame: u64 = 0;
    let mut title = String::new();

    loop {
        for event in event_pump.poll_iter() {
            match event {
                Event::Quit { .. } => return Ok(()),
                Event::KeyDown {
                    keycode: Some(Keycode::Escape),
                    repeat: false,
                    ..
                } => return Ok(()),
                // The two hotkeys, as souldew's `turbo` and `pause` actions (see README).
                Event::KeyDown {
                    keycode: Some(Keycode::T),
                    repeat: false,
                    ..
                } => pads.apply(pad::Hotkey::Turbo),
                Event::KeyDown {
                    keycode: Some(Keycode::P),
                    repeat: false,
                    ..
                } => pads.apply(pad::Hotkey::Pause),
                Event::KeyDown {
                    keycode: Some(code),
                    repeat: false,
                    ..
                } => {
                    held.insert(code);
                }
                Event::KeyUp {
                    keycode: Some(code),
                    ..
                } => {
                    held.remove(&code);
                }
                Event::MouseMotion { x, y, .. } => mouse = (x, y),
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    ..
                } => mouse_down = true,
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                } => mouse_down = false,
                // Hot-plug: the best connected device plays, as `pad::pick` decides.
                Event::GamepadAdded { .. } | Event::GamepadRemoved { .. } => pads.refresh(),
                Event::Window {
                    win_event: WindowEvent::FocusLost,
                    ..
                } => {
                    held.clear();
                    mouse_down = false;
                }
                _ => {}
            }
        }
        for hotkey in pads.hotkeys() {
            pads.apply(hotkey);
        }
        let wanted = pads.title(TITLE);
        if wanted != title {
            let _ = canvas.window_mut().set_title(&wanted);
            title = wanted;
        }

        let buttons =
            input::buttons_from_mask(input::button_mask(held.iter().copied()) | pads.mask());
        let pointer = if mouse_down {
            let (win_w, win_h) = canvas.window().size();
            let scale_x = fb_w as f32 / win_w as f32;
            let scale_y = fb_h as f32 / win_h as f32;
            let (_, bottom) = input::Rect::new(0, 0, fb_w as i32, fb_h as i32).split_vertical();
            input::touch_point(mouse.0 * scale_x, mouse.1 * scale_y, bottom)
                .map(|(x, y)| Pointer(vec![(x, y)]))
        } else {
            None
        };
        let inputs = [Input {
            joypad: Some(buttons),
            pointer,
            ..Input::default()
        }];
        // Paused: no frame runs, but the window keeps drawing and answering. At N× the
        // emulator runs N frames per displayed one (souldew's turbo steps 2/3/4).
        for _ in 0..pads.frames_per_tick() {
            emu.run(&inputs);
            frame += 1;
            reader.read(emu, frame);
            if let Some(saver) = saver.as_mut() {
                saver.tick(emu, frame)?;
            }
        }

        let converted = emu.peek_framebuffer(|src| {
            convert(
                src,
                emu.framebuffer_pitch(),
                fb_w,
                fb_h,
                format,
                &mut pixels,
            );
        });
        if converted.is_ok() {
            let _ = texture.update(None::<sdl3::rect::Rect>, as_bytes(&pixels), fb_w * 4);
            let _ = canvas.copy(&texture, None::<sdl3::render::FRect>, None);
            canvas.present();
        }

        // Drained either way (the core's buffer must not grow), played only at 1×.
        let samples = emu.peek_audio_sample(<[i16]>::to_vec);
        if let Some(audio) = audio_output.as_ref() {
            if pads.silent() {
                audio.clear();
            } else {
                // The queue's fill (in stereo frames) sets the correction; the block is resampled
                // by that hair and pushed under the same bound as before.
                #[allow(clippy::cast_precision_loss)]
                let queued = audio.queued() as f64 / 2.0;
                clock.process(queued, &samples, &mut resampled);
                audio.push(&resampled, max_queued);
            }
        }

        next_frame += frame_time;
        let now = Instant::now();
        if next_frame > now {
            std::thread::sleep(next_frame - now);
        } else {
            next_frame = now;
        }
    }
}

/// The pad that plays, plus the frontend-wide switches its hotkeys flip.
///
/// The mapping, the stick deadzone, the hotkeys and the choice of device live in
/// [`pad`] (unit-tested without hardware); this only opens SDL gamepads, polls them
/// and keeps the last state for press edges.
struct Pads {
    subsystem: Option<GamepadSubsystem>,
    current: Option<(JoystickId, Gamepad)>,
    /// Emulator frames per displayed frame: 1×, 2×, 3× or 4×.
    turbo: u8,
    paused: bool,
    /// Last poll's hotkey state, to act on the press only.
    prev_guide: bool,
    prev_left_trigger: bool,
    prev_right_trigger: bool,
}

impl Pads {
    fn new(sdl: &sdl3::Sdl) -> Pads {
        let subsystem = match sdl.gamepad() {
            Ok(subsystem) => Some(subsystem),
            Err(err) => {
                eprintln!("gamepads disabled: {err}");
                None
            }
        };
        let mut pads = Pads {
            subsystem,
            current: None,
            turbo: 1,
            paused: false,
            prev_guide: false,
            prev_left_trigger: false,
            prev_right_trigger: false,
        };
        pads.refresh();
        pads
    }

    /// Pick the pad that plays — the most controller-like connected device, the first
    /// of equals ([`pad::pick`]) — and drop the others. Runs at start and on hot-plug.
    fn refresh(&mut self) {
        self.current = None;
        self.prev_guide = false;
        self.prev_left_trigger = false;
        self.prev_right_trigger = false;
        let Some(subsystem) = &self.subsystem else {
            return;
        };
        let Ok(ids) = subsystem.gamepads() else {
            return;
        };
        let mut opened: Vec<(JoystickId, Gamepad)> = Vec::new();
        for id in ids {
            match subsystem.open(id) {
                Ok(gamepad) => opened.push((id, gamepad)),
                Err(err) => eprintln!("gamepad {id:?}: cannot open ({err})"),
            }
        }
        let names: Vec<String> = opened
            .iter()
            .map(|(_, gamepad)| gamepad.name().unwrap_or_default())
            .collect();
        let candidates: Vec<pad::Candidate<'_>> = opened
            .iter()
            .zip(&names)
            .map(|((id, gamepad), name)| pad::Candidate {
                name,
                vendor: gamepad.vendor_id(),
                standard: subsystem.mapping_for_id(*id).is_some(),
                buttons: SCORED_BUTTONS
                    .iter()
                    .filter(|button| gamepad.has_button(**button))
                    .count(),
                axes: SCORED_AXES
                    .iter()
                    .filter(|axis| gamepad.has_axis(**axis))
                    .count(),
            })
            .collect();
        let Some(index) = pad::pick(&candidates) else {
            if !opened.is_empty() {
                eprintln!(
                    "gamepad: {} device(s) connected but none looks like a controller",
                    opened.len()
                );
            }
            return;
        };
        let name = names[index].clone();
        let (buttons, axes) = (candidates[index].buttons, candidates[index].axes);
        let (id, gamepad) = opened.swap_remove(index);
        eprintln!(
            "gamepad: {name} connected ({buttons} buttons, {axes} axes; buttons by position, A on the right)"
        );
        self.current = Some((id, gamepad));
    }

    /// The buttons held right now, as a libretro joypad mask (d-pad included).
    fn mask(&self) -> u16 {
        let Some((_, gamepad)) = &self.current else {
            return 0;
        };
        let mut mask = 0u16;
        for button in PAD_BUTTONS {
            if gamepad.button(button)
                && let Some(id) = pad::joypad_id(button)
            {
                mask |= 1 << id;
            }
        }
        mask | pad::stick_mask(gamepad.axis(Axis::LeftX), gamepad.axis(Axis::LeftY))
    }

    /// Hotkeys pressed since the last poll (a press, not a hold).
    fn hotkeys(&mut self) -> Vec<pad::Hotkey> {
        let (guide, left_trigger, right_trigger) = match &self.current {
            Some((_, gamepad)) => (
                gamepad.button(Button::Guide),
                gamepad.axis(Axis::TriggerLeft),
                gamepad.axis(Axis::TriggerRight),
            ),
            None => (false, 0, 0),
        };
        let left = pad::axis_hotkey(Axis::TriggerLeft, left_trigger);
        let right = pad::axis_hotkey(Axis::TriggerRight, right_trigger);
        let mut pressed = Vec::new();
        if guide
            && !self.prev_guide
            && let Some(hotkey) = pad::button_hotkey(Button::Guide)
        {
            pressed.push(hotkey);
        }
        if left.is_some()
            && !self.prev_left_trigger
            && let Some(hotkey) = left
        {
            pressed.push(hotkey);
        }
        if right.is_some()
            && !self.prev_right_trigger
            && let Some(hotkey) = right
        {
            pressed.push(hotkey);
        }
        self.prev_guide = guide;
        self.prev_left_trigger = left.is_some();
        self.prev_right_trigger = right.is_some();
        pressed
    }

    /// Pause toggles stepping, turbo steps the speed: souldew's `pause` (a toggle) and
    /// `turbo` (1× → 2× → 3× → 4× → 1×, `play.mjs`).
    fn apply(&mut self, hotkey: pad::Hotkey) {
        match hotkey {
            pad::Hotkey::Pause => {
                self.paused = !self.paused;
                eprintln!("pause: {}", if self.paused { "paused" } else { "running" });
            }
            pad::Hotkey::Turbo => {
                self.turbo = pad::turbo_after_step(self.turbo);
                eprintln!("turbo: {}x", self.turbo);
            }
        }
    }

    /// Emulator frames to run per displayed frame: none while paused.
    fn frames_per_tick(&self) -> u64 {
        if self.paused {
            0
        } else {
            u64::from(self.turbo)
        }
    }

    /// Audio stays silent while paused and while fast-forwarding (the core's samples
    /// would run at the turbo speed, as RetroArch's fast-forward mutes too).
    fn silent(&self) -> bool {
        self.paused || self.turbo > 1
    }

    /// The window title with the playback state, so pause and turbo are visible.
    fn title(&self, base: &str) -> String {
        match (self.paused, self.turbo) {
            (true, _) => format!("{base} — paused"),
            (false, 1) => base.to_string(),
            (false, turbo) => format!("{base} — ▶▶ {turbo}×"),
        }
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
    /// Queue one frame of samples, dropping the oldest when the queue backs up.
    fn push(&self, samples: &[i16], max_queued: usize) {
        push_into(&self.queue, &self.stats, samples, max_queued);
    }

    /// How many samples wait to be played.
    fn queued(&self) -> usize {
        self.queue.lock().map_or(0, |queue| queue.len())
    }

    /// Drop what is queued, so pause and fast-forward fall silent at once. Playback re-primes: the
    /// device plays nothing until the queue holds its target fill again.
    fn clear(&self) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.clear();
        }
        self.stats.queued_samples.store(0, Ordering::Relaxed);
        self.stats.started.store(false, Ordering::Relaxed);
    }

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

fn run_headless(
    emu: &mut Emulator,
    frames: u64,
    reader: &mut report::AsyncReporter,
    tap: Option<Tap>,
    steps: &[script::Step],
    mut saver: Option<&mut sram::Saver>,
) {
    eprintln!("headless: running {frames} frames");
    for frame in 1..=frames {
        let tapped = tap
            .filter(|t| t.pressed(frame))
            .map_or(0, |t| 1 << t.button);
        let mask = tapped | script::mask_at(steps, frame);
        if mask == 0 {
            emu.run(&[]);
        } else {
            emu.run(&[Input {
                joypad: Some(input::buttons_from_mask(mask)),
                ..Input::default()
            }]);
        }
        reader.read(emu, frame);
        if let Some(saver) = saver.as_mut()
            && let Err(err) = saver.tick(emu, frame)
        {
            eprintln!("battery save: {err}");
        }
    }
}

/// DS main RAM seen through the core's memory map, or its system RAM as fallback.
fn ram_view(emu: &Emulator) -> ram::RamView<'_> {
    match emu.memory_ref(ram::DS_RAM_START as usize) {
        Ok(data) if !data.is_empty() => ram::RamView::new(data, ram::RamSource::MemoryMap),
        _ => ram::RamView::new(emu.system_ram_ref(), ram::RamSource::SystemRam),
    }
}

/// Convert the core framebuffer into ARGB8888 pixels.
fn convert(
    src: &[u8],
    pitch: usize,
    width: usize,
    height: usize,
    format: retro_pixel_format,
    out: &mut Vec<u32>,
) {
    out.clear();
    let bytes_per_pixel = if format == RETRO_PIXEL_FORMAT_XRGB8888 {
        4
    } else {
        2
    };
    for y in 0..height {
        let start = y * pitch;
        let Some(row) = src.get(start..start + width * bytes_per_pixel) else {
            break;
        };
        if bytes_per_pixel == 4 {
            let (pixels4, _) = row.as_chunks::<4>();
            for px in pixels4 {
                let value = u32::from_le_bytes(*px);
                out.push(0xFF00_0000 | (value & 0x00FF_FFFF));
            }
        } else {
            let (pixels2, _) = row.as_chunks::<2>();
            for px in pixels2 {
                let value = u16::from_le_bytes(*px);
                out.push(match format {
                    RETRO_PIXEL_FORMAT_RGB565 => argb8888(
                        u32::from((value >> 11) & 0x1F),
                        u32::from((value >> 5) & 0x3F),
                        u32::from(value & 0x1F),
                    ),
                    RETRO_PIXEL_FORMAT_0RGB1555 => argb8888(
                        u32::from((value >> 10) & 0x1F),
                        u32::from((value >> 5) & 0x1F),
                        u32::from(value & 0x1F),
                    ),
                    _ => 0xFF00_0000,
                });
            }
        }
    }
}

/// Binary PPM (P6) of ARGB8888 pixels.
fn ppm(pixels: &[u32], width: usize, height: usize) -> Vec<u8> {
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    for px in pixels {
        out.extend_from_slice(&px.to_be_bytes()[1..]);
    }
    out
}

/// Expand 5- and 6-bit channels to 8 bits and pack an opaque ARGB8888 pixel.
fn argb8888(r: u32, g: u32, b: u32) -> u32 {
    fn expand5(value: u32) -> u32 {
        (value << 3) | (value >> 2)
    }
    fn expand6(value: u32) -> u32 {
        (value << 2) | (value >> 4)
    }
    0xFF00_0000 | (expand5(r) << 16) | (expand6(g) << 8) | expand5(b)
}

/// Reinterpret pixels as a byte slice for `Texture::update`.
fn as_bytes(pixels: &[u32]) -> &[u8] {
    // SAFETY: `u32` is four aligned bytes and the slice length is multiplied by
    // `size_of::<u32>()`, so the result covers exactly the same memory.
    unsafe {
        std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), std::mem::size_of_val(pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(list.iter().map(|s| (*s).to_string()))
    }

    #[test]
    fn ppm_header_and_rgb_bytes() {
        let out = ppm(&[0xFF11_2233, 0xFF44_5566], 2, 1);
        assert_eq!(out, b"P6\n2 1\n255\n\x11\x22\x33\x44\x55\x66".to_vec());
        assert!(args(&["c.so", "r.nds", "--shot"]).is_err(), "missing path");
        assert!(
            args(&["c.so", "r.nds", "--dump-ram"]).is_err(),
            "missing dump path"
        );
        let parsed = args(&["c.so", "r.nds", "--dump-ram", "ram.bin"]).expect("args");
        assert_eq!(parsed.dump_ram, Some(PathBuf::from("ram.bin")));
    }

    #[test]
    fn the_control_socket_is_a_path() {
        let parsed = args(&["c.so", "r.nds", "--control", "/tmp/s.sock"]).expect("args");
        assert_eq!(parsed.control, Some(PathBuf::from("/tmp/s.sock")));
        assert!(args(&["c.so", "r.nds", "--control"]).is_err(), "missing path");
        assert_eq!(args(&["c.so", "r.nds"]).expect("args").control, None);
    }

    #[test]
    fn new_args_equal_the_parsed_defaults() {
        assert_eq!(
            Args::new("c.so", "r.nds"),
            args(&["c.so", "r.nds"]).expect("args")
        );
    }

    #[test]
    fn parses_the_relay_options() {
        let parsed = args(&[
            "c.so",
            "r.nds",
            "--relay",
            "ws://h:7878/ws",
            "--room",
            "r1",
            "--player",
            "ana",
        ])
        .expect("args");
        assert_eq!(
            parsed.relay,
            Some(net::RelayConfig {
                url: "ws://h:7878/ws".into(),
                room: "r1".into(),
                player: "ana".into()
            })
        );
        let default_room = args(&["c.so", "r.nds", "--relay", "ws://h/ws"]).expect("args");
        assert_eq!(default_room.relay.expect("relay").room, "boundless");
        assert_eq!(args(&["c.so", "r.nds"]).expect("args").relay, None);
        assert!(args(&["c.so", "r.nds", "--room"]).is_err(), "missing value");
        assert!(args(&["c.so", "r.nds", "--hex"]).expect("args").hex);
        assert_eq!(
            args(&["c.so", "r.nds", "--script", "s.txt"])
                .expect("args")
                .script,
            Some(PathBuf::from("s.txt"))
        );
        assert!(
            args(&["c.so", "r.nds", "--script"]).is_err(),
            "missing script path"
        );
    }

    #[test]
    fn checked_zone_passes_ids_without_a_table() {
        assert_eq!(checked_zone(Some(443), None), (Some(443), None));
        assert_eq!(checked_zone(None, None), (None, None));
    }

    #[test]
    #[ignore = "needs the ROM: RYU_ROM=<Boundless Black 2.nds>"]
    fn checked_zone_drops_ids_the_rom_does_not_name() {
        let rom = std::env::var("RYU_ROM").expect("RYU_ROM");
        let places =
            ryu_core::places::Places::from_file(std::path::Path::new(&rom)).expect("places");
        assert_eq!(
            checked_zone(Some(443), Some(&places)),
            (Some(443), Some("Pueblo Ocre"))
        );
        assert_eq!(
            checked_zone(Some(37980), Some(&places)),
            (None, None),
            "boot-time noise"
        );
    }

    #[test]
    fn team_summary_marks_the_dead() {
        let mon = |species, nickname: &str, hp, dead| ryu_core::party::Mon {
            key: String::new(),
            species,
            nickname: nickname.into(),
            level: 7,
            hp,
            max_hp: 22,
            is_egg: false,
            item: None,
            dead,
            ..Default::default()
        };
        assert_eq!(
            team_summary(&[mon(1, "BULBA", 22, false), mon(887, "", 0, true)]),
            "#1 BULBA Lv7 22/22, #887 Lv7 0/22 (dead)"
        );
    }

    #[test]
    fn parses_sav_and_tap() {
        let parsed = args(&["c.so", "r.nds", "--sav", "r.sav", "--tap", "a:60"]).expect("args");
        assert_eq!(parsed.sav, Some(PathBuf::from("r.sav")));
        assert_eq!(
            parsed.tap,
            Some(Tap {
                button: input::libretro_id::A,
                every: 60
            })
        );
        assert_eq!(args(&["c.so", "r.nds"]).expect("args").sav, None);
    }

    #[test]
    fn parses_the_backup_dir() {
        let parsed = args(&["c.so", "r.nds", "--sav", "r.sav", "--backup-dir", "b"]).expect("args");
        assert_eq!(parsed.backup_dir, Some(PathBuf::from("b")));
        assert_eq!(parsed.sav, Some(PathBuf::from("r.sav")));
        assert_eq!(args(&["c.so", "r.nds"]).expect("args").backup_dir, None);
        assert!(
            args(&["c.so", "r.nds", "--backup-dir"]).is_err(),
            "missing dir"
        );
    }

    #[test]
    fn rejects_bad_taps() {
        assert!(args(&["c.so", "r.nds", "--tap", "a"]).is_err(), "no period");
        assert!(
            args(&["c.so", "r.nds", "--tap", "z:60"]).is_err(),
            "unknown button"
        );
        assert!(
            args(&["c.so", "r.nds", "--tap", "a:0"]).is_err(),
            "zero period"
        );
        assert!(args(&["c.so", "r.nds", "--sav"]).is_err(), "missing path");
    }

    #[test]
    fn tap_holds_a_few_frames_each_period() {
        let tap = Tap {
            button: input::libretro_id::START,
            every: 60,
        };
        assert!(tap.pressed(60) && tap.pressed(65));
        assert!(!tap.pressed(66) && !tap.pressed(59));
        assert!(Tap::parse("start:30").is_ok_and(|t| t.button == input::libretro_id::START));
    }

    #[test]
    fn parses_two_positional_paths() {
        let parsed = args(&["core.so", "rom.nds"]).expect("args");
        assert_eq!(parsed.core, PathBuf::from("core.so"));
        assert_eq!(parsed.rom, PathBuf::from("rom.nds"));
        assert_eq!(parsed.headless, None);
    }

    #[test]
    fn parses_headless_frame_count() {
        let parsed = args(&["core.so", "rom.nds", "--headless", "120"]).expect("args");
        assert_eq!(parsed.headless, Some(120));
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(args(&["core.so"]).is_err(), "missing rom");
        assert!(args(&["a", "b", "--headless"]).is_err(), "missing count");
        assert!(args(&["a", "b", "--headless", "x"]).is_err(), "bad count");
        assert!(args(&["a", "b", "--nope"]).is_err(), "unknown option");
    }

    #[test]
    fn rgb565_converts_to_opaque_argb() {
        // 0xF800 = pure red, 0x07E0 = pure green, 0x001F = pure blue.
        let src: Vec<u8> = [0xF800u16, 0x07E0, 0x001F, 0xFFFF]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut out = Vec::new();
        convert(&src, 8, 4, 1, RETRO_PIXEL_FORMAT_RGB565, &mut out);
        assert_eq!(
            out,
            vec![0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF, 0xFFFF_FFFF]
        );
    }

    #[test]
    fn rgb565_honours_row_pitch() {
        // One row of two pixels padded to a 8-byte pitch.
        let src = [0x00u8, 0xF8, 0xFF, 0xFF, 0xAA, 0xBB, 0xCC, 0xDD];
        let mut out = Vec::new();
        convert(&src, 8, 2, 1, RETRO_PIXEL_FORMAT_RGB565, &mut out);
        assert_eq!(out, vec![0xFFFF_0000, 0xFFFF_FFFF]);
    }

    #[test]
    fn xrgb8888_converts_to_argb() {
        // XRGB8888 little-endian bytes are B, G, R, X.
        let src = [0x11u8, 0x22, 0x33, 0x00];
        let mut out = Vec::new();
        convert(&src, 4, 1, 1, RETRO_PIXEL_FORMAT_XRGB8888, &mut out);
        assert_eq!(out, vec![0xFF33_2211]);
    }

    #[test]
    fn sane_fps_falls_back_on_garbage() {
        assert_eq!(sane_fps(59.826), 59.826);
        assert_eq!(sane_fps(0.0), 60.0);
        assert_eq!(sane_fps(f64::NAN), 60.0);
    }

    #[test]
    fn as_bytes_matches_pixel_count() {
        let pixels = [0x1122_3344u32; 3];
        assert_eq!(as_bytes(&pixels).len(), 12);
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
