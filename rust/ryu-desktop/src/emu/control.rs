//! A closed-loop driver: the emulator answers one command at a time on a Unix socket, so a person or
//! an agent can look at the game (a PNG) and decide the next input from what it sees, instead of
//! replaying a blind script.
//!
//! `ryu-desktop --headless <core> <rom> --sav <copy> --control <socket>` stays paused between commands and
//! answers each on its own line (`ryu-ctl <socket> <command...>` prints the JSON reply):
//!
//! ```text
//! step <frames> [buttons…]   hold the buttons for N emulated frames (`step 30 left+a`)
//! tap <button>               6 frames held, 10 released
//! shot <png path>            the game frame as a PNG (never the desktop's window)
//! state                      contract v2's `me` JSON, read now
//! ram <path>                 DS main RAM (from 0x02000000)
//! save-state <path>          retro_serialize the whole console
//! load-state <path>          retro_unserialize it back
//! frame                      the frame count
//! ghost <zone> <x> <y> <facing> <sprite>  feed a fake friend position to the shared world
//! quit                       write the battery save and stop
//! ```

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use retro_rs::Emulator;
use retro_rs::input::Input;
use retro_rs::libretro::retro_pixel_format::{
    self, RETRO_PIXEL_FORMAT_0RGB1555, RETRO_PIXEL_FORMAT_RGB565, RETRO_PIXEL_FORMAT_XRGB8888,
};
use serde_json::{Value, json};

use super::report::Reporter;
use super::{net, ram, ram_view, script, sram};
use crate::shared::pos::Pos;
use crate::shared::runtime::WorldRuntime;
use crate::input;
use crate::png;

/// Frames a `tap` holds its button, and then leaves it released.
const TAP_HOLD: u64 = 6;
const TAP_RELEASE: u64 = 10;

/// The most bytes one `peek` answers or one `poke` writes: a reply stays one short line.
const MAX_PEEK: usize = 4096;

/// One command of the driver's protocol.
#[derive(Debug, PartialEq)]
pub enum Command {
    /// Hold these joypad buttons (a mask) for this many frames.
    Step { frames: u64, buttons: u16 },
    /// One press: held for [`TAP_HOLD`] frames, released for [`TAP_RELEASE`].
    Tap { button: u32 },
    /// Write the game frame to this PNG.
    Shot(PathBuf),
    /// Read the game now and answer with contract v2's state.
    State,
    /// Write DS main RAM here.
    Ram(PathBuf),
    /// Answer `len` bytes of DS main RAM from `addr`, as hex.
    Peek { addr: u32, len: usize },
    /// Write these bytes into DS main RAM at `addr`.
    Poke { addr: u32, bytes: Vec<u8> },
    SaveState(PathBuf),
    LoadState(PathBuf),
    Frame,
    /// Feed one fake friend position to the shared world's ghost driver (testing the ghost).
    Ghost {
        zone: u32,
        x: f64,
        y: f64,
        facing: u8,
        sprite: u16,
    },
    Quit,
}

/// Parse one command line; the error names what the line should have been.
pub fn parse(line: &str) -> Result<Command, String> {
    let mut words = line.split_whitespace();
    let Some(name) = words.next() else {
        return Err("empty command".to_string());
    };
    let mut path = |what: &str| -> Result<PathBuf, String> {
        let value = words
            .next()
            .ok_or_else(|| format!("{name} needs a path: {name} <{what}>"))?;
        if words.next().is_some() {
            return Err(format!("{name} takes one path"));
        }
        Ok(PathBuf::from(value))
    };
    match name {
        "step" => {
            let frames = words
                .next()
                .ok_or("step needs a frame count: step <frames> [buttons…]")?
                .parse::<u64>()
                .ok()
                .filter(|frames| *frames > 0)
                .ok_or("step: the frame count must be a positive number")?;
            let mut buttons = 0u16;
            for spec in words {
                for one in spec.split('+') {
                    let id = script::button_id(one)
                        .ok_or_else(|| format!("step: unknown button {one:?}"))?;
                    buttons |= 1 << id;
                }
            }
            Ok(Command::Step { frames, buttons })
        }
        "tap" => {
            let one = words.next().ok_or("tap needs a button: tap <button>")?;
            if words.next().is_some() {
                return Err("tap takes one button".to_string());
            }
            let id = script::button_id(one)
                .ok_or_else(|| format!("tap: unknown button {one:?}"))?;
            Ok(Command::Tap { button: id })
        }
        "shot" => Ok(Command::Shot(path("png path")?)),
        "state" => no_more(words).map(|()| Command::State),
        "ram" => Ok(Command::Ram(path("path")?)),
        "peek" => {
            let addr = address(name, words.next())?;
            let len = words
                .next()
                .ok_or("peek needs a length: peek <addr> <len>")?
                .parse::<usize>()
                .ok()
                .filter(|len| (1..=MAX_PEEK).contains(len))
                .ok_or(format!("peek: the length must be 1 to {MAX_PEEK}"))?;
            no_more(words)?;
            in_main_ram(name, addr, len)?;
            Ok(Command::Peek { addr, len })
        }
        "poke" => {
            let addr = address(name, words.next())?;
            let hex = words.next().ok_or("poke needs bytes: poke <addr> <hex>")?;
            no_more(words)?;
            let bytes = hex_bytes(hex).ok_or("poke: the bytes must be an even number of hex digits")?;
            if bytes.len() > MAX_PEEK {
                return Err(format!("poke: at most {MAX_PEEK} bytes"));
            }
            in_main_ram(name, addr, bytes.len())?;
            Ok(Command::Poke { addr, bytes })
        }
        "save-state" => Ok(Command::SaveState(path("path")?)),
        "load-state" => Ok(Command::LoadState(path("path")?)),
        "frame" => no_more(words).map(|()| Command::Frame),
        "ghost" => {
            let zone_word = words
                .next()
                .ok_or("ghost needs five numbers: ghost <zone> <x> <y> <facing> <sprite>")?;
            let zone = zone_word
                .parse::<u32>()
                .map_err(|_| format!("ghost: {zone_word:?} is not a zone number"))?;
            let number = |words: &mut std::str::SplitWhitespace<'_>, what: &str| -> Result<f64, String> {
                let word = words
                    .next()
                    .ok_or_else(|| format!("ghost needs five numbers: ghost <zone> <x> <y> <facing> <sprite> (missing {what})"))?;
                let value = word
                    .parse::<f64>()
                    .map_err(|_| format!("ghost: {word:?} is not a {what}"))?;
                if !value.is_finite() {
                    return Err(format!("ghost: the {what} must be finite"));
                }
                Ok(value)
            };
            let x = number(&mut words, "x")?;
            let y = number(&mut words, "y")?;
            let facing = number(&mut words, "facing")?;
            if !(0.0..=3.0).contains(&facing) || facing.fract() != 0.0 {
                return Err("ghost: facing must be 0, 1, 2 or 3".to_string());
            }
            let sprite = number(&mut words, "sprite")?;
            let sprite = match sprite {
                s if s == f64::from(crate::shared::pos::SPRITE_MALE) => crate::shared::pos::SPRITE_MALE,
                s if s == f64::from(crate::shared::pos::SPRITE_FEMALE) => crate::shared::pos::SPRITE_FEMALE,
                _ => return Err("ghost: sprite must be 239 or 240".to_string()),
            };
            no_more(words)?;
            Ok(Command::Ghost {
                zone,
                x,
                y,
                facing: facing as u8,
                sprite,
            })
        }
        "quit" => no_more(words).map(|()| Command::Quit),
        other => Err(format!(
            "unknown command {other:?}: step, tap, shot, state, ram, peek, poke, save-state, load-state, frame, ghost, quit"
        )),
    }
}

/// A DS address in hex, with or without `0x`.
fn address(command: &str, word: Option<&str>) -> Result<u32, String> {
    let word = word.ok_or_else(|| format!("{command} needs an address: {command} <addr> ..."))?;
    let digits = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
    u32::from_str_radix(digits, 16).map_err(|_| format!("{command}: {word:?} is not a hex address"))
}

/// `len` bytes from `addr` lie inside DS main RAM.
fn in_main_ram(command: &str, addr: u32, len: usize) -> Result<(), String> {
    let end = u64::from(addr) + len as u64;
    if addr < ram::DS_RAM_START || end > u64::from(ram::DS_RAM_END) {
        return Err(format!(
            "{command}: 0x{addr:08X}+{len} is outside DS main RAM (0x{:08X}..0x{:08X})",
            ram::DS_RAM_START,
            ram::DS_RAM_END
        ));
    }
    Ok(())
}

/// Bytes from an even-length hex string; `None` on anything else.
fn hex_bytes(hex: &str) -> Option<Vec<u8>> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// `command` takes no more words.
fn no_more<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<(), String> {
    words.next().map_or(Ok(()), |extra| {
        Err(format!("unexpected {extra:?} after the command"))
    })
}

/// Why a command could not run, in the words the reply carries.
type Failure = String;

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

/// Everything one control session owns.
pub struct Session {
    pub frame: u64,
    pub reporter: Reporter,
    /// The shared world for this headless session (ghost writes and settled save cleaning).
    pub world: WorldRuntime,
    /// True once a `quit` arrived: the socket loop stops after answering it.
    pub done: bool,
}

impl Session {
    /// Run one command and answer its JSON reply (one line, `ok` always present).
    pub fn run(
        &mut self,
        command: Command,
        emu: &mut Emulator,
        saver: &mut Option<sram::Saver>,
    ) -> Value {
        let result = match command {
            Command::Step { frames, buttons } => self.step(emu, saver, frames, buttons),
            Command::Tap { button } => {
                let held = self.step(emu, saver, TAP_HOLD, 1 << button);
                held.and_then(|_| {
                    self.step(emu, saver, TAP_RELEASE, 0)
                        .map(|_| json!({ "ok": true, "frame": self.frame }))
                })
            }
            Command::Shot(path) => self.shot(emu, &path),
            Command::State => self.state(emu),
            Command::Ram(path) => self.ram(emu, &path),
            Command::Peek { addr, len } => {
                let view = ram_view(emu);
                view.bytes_at(addr, len)
                    .map(|bytes| {
                        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                        json!({ "ok": true, "addr": format!("0x{addr:08X}"), "hex": hex })
                    })
                    .ok_or_else(|| format!("0x{addr:08X}+{len} is not readable"))
            }
            Command::Poke { addr, bytes } => super::write_ram(emu, addr, &bytes).map(|()| {
                json!({ "ok": true, "addr": format!("0x{addr:08X}"), "bytes": bytes.len() })
            }),
            Command::SaveState(path) => self.save_state(emu, &path),
            Command::LoadState(path) => self.load_state(emu, &path),
            Command::Frame => Ok(json!({ "ok": true, "frame": self.frame })),
            Command::Ghost {
                zone,
                x,
                y,
                facing,
                sprite,
            } => {
                self.world.feed_pos(
                    "ghost",
                    Pos {
                        zone,
                        x,
                        y,
                        facing,
                        sprite,
                        moving: false,
                    },
                    self.frame,
                );
                Ok(json!({
                    "ok": true,
                    "zone": zone,
                    "x": x,
                    "y": y,
                    "facing": facing,
                    "sprite": sprite,
                    "frame": self.frame,
                }))
            }
            Command::Quit => {
                self.done = true;
                crate::shared::saveclean::clean_before_final_flush(emu, "quit");
                if let Some(saver) = saver.as_mut() {
                    let _ = saver.flush(emu);
                }
                Ok(json!({ "ok": true, "frame": self.frame, "saved": true }))
            }
        };
        match result {
            Ok(mut value) => {
                if let Some(map) = value.as_object_mut() {
                    map.insert("ok".to_string(), Value::Bool(true));
                }
                value
            }
            Err(error) => json!({ "ok": false, "error": error }),
        }
    }

    fn step(
        &mut self,
        emu: &mut Emulator,
        saver: &mut Option<sram::Saver>,
        frames: u64,
        buttons: u16,
    ) -> Result<Value, Failure> {
        let inputs = [Input {
            joypad: Some(input::buttons_from_mask(buttons)),
            ..Input::default()
        }];
        for _ in 0..frames {
            if buttons == 0 {
                emu.run(&[]);
            } else {
                emu.run(&inputs);
            }
            self.frame += 1;
            let wrote = if let Some(saver) = saver.as_mut() {
                match saver.tick(emu, self.frame) {
                    Ok(true) => true,
                    Ok(false) => false,
                    Err(err) => {
                        eprintln!("battery save: {err}");
                        false
                    }
                }
            } else {
                false
            };
            if wrote {
                self.world.on_battery_save(self.frame);
            }
            self.world.pump(emu, self.frame, true, saver, None, &[]);
        }
        Ok(json!({ "ok": true, "frame": self.frame }))
    }

    fn shot(&self, emu: &Emulator, path: &Path) -> Result<Value, Failure> {
        let (width, height) = emu.framebuffer_size();
        let pitch = emu.framebuffer_pitch();
        let format = emu.pixel_format();
        let mut pixels = Vec::with_capacity(width * height);
        emu.peek_framebuffer(|src| convert(src, pitch, width, height, format, &mut pixels))
            .map_err(|err| format!("no frame to save: {err:?}"))?;
        let bytes = png::encode(&pixels, width, height);
        std::fs::write(path, &bytes)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        Ok(json!({
            "ok": true,
            "path": path.display().to_string(),
            "width": width,
            "height": height,
            "bytes": bytes.len(),
            "frame": self.frame,
        }))
    }

    fn state(&mut self, emu: &Emulator) -> Result<Value, Failure> {
        let Some(state) = self.reporter.read_now(emu, self.frame) else {
            return Ok(json!({ "ok": true, "frame": self.frame, "state": Value::Null }));
        };
        let text = net::me_message(&state);
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|err| format!("cannot parse the state: {err}"))?;
        Ok(json!({ "ok": true, "frame": self.frame, "state": parsed }))
    }

    fn ram(&self, emu: &Emulator, path: &Path) -> Result<Value, Failure> {
        let view = ram_view(emu);
        let bytes = view
            .bytes_at(
                ram::DS_RAM_START,
                (ram::DS_RAM_END - ram::DS_RAM_START) as usize,
            )
            .unwrap_or_default()
            .to_vec();
        std::fs::write(path, &bytes)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        Ok(json!({ "ok": true, "bytes": bytes.len(), "path": path.display().to_string() }))
    }

    fn save_state(&self, emu: &Emulator, path: &Path) -> Result<Value, Failure> {
        let size = emu.save_size();
        let mut bytes = vec![0u8; size];
        if !emu.save(&mut bytes) {
            return Err(format!("the core refused to serialize ({size} bytes)"));
        }
        std::fs::write(path, &bytes)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        Ok(json!({ "ok": true, "bytes": bytes.len(), "path": path.display().to_string() }))
    }

    fn load_state(&mut self, emu: &mut Emulator, path: &Path) -> Result<Value, Failure> {
        let bytes =
            std::fs::read(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        if !emu.load(&bytes) {
            return Err(format!("the core refused {} ({})", path.display(), bytes.len()));
        }
        // The game jumped: the team kept for torn reads and the battle it saw no longer apply.
        self.reporter.forget();
        Ok(json!({ "ok": true, "path": path.display().to_string(), "frame": self.frame }))
    }
}

/// Serve the control socket until `quit` (or every client goes away without it).
pub fn serve(
    emu: &mut Emulator,
    socket: &Path,
    reporter: Reporter,
    mut saver: Option<sram::Saver>,
    world: WorldRuntime,
) -> Result<(), String> {
    // A stale socket file from a killed session would refuse the bind.
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)
        .map_err(|err| format!("cannot listen on {}: {err}", socket.display()))?;
    eprintln!("control: listening on {}", socket.display());
    let mut session = Session {
        frame: 0,
        reporter,
        world,
        done: false,
    };
    for stream in listener.incoming() {
        let stream = stream.map_err(|err| format!("control: {err}"))?;
        if let Err(err) = talk(&stream, &mut session, emu, &mut saver) {
            eprintln!("control: {err}");
        }
        if session.done {
            break;
        }
    }
    if saver.is_some() {
        crate::shared::saveclean::clean_before_final_flush(emu, "control exit");
    }
    if let Some(saver) = saver.as_mut() {
        let _ = saver.flush(emu);
    }
    Ok(())
}

/// Answer one client's commands until it closes.
fn talk(
    stream: &UnixStream,
    session: &mut Session,
    emu: &mut Emulator,
    saver: &mut Option<sram::Saver>,
) -> Result<(), String> {
    let mut writer = stream.try_clone().map_err(|err| format!("control: {err}"))?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line.map_err(|err| format!("control: {err}"))?;
        let reply = match parse(&line) {
            Ok(command) => {
                let reply = session.run(command, emu, saver);
                eprintln!(
                    "control: {line} -> {}",
                    if reply["ok"].as_bool() == Some(true) {
                        "ok"
                    } else {
                        "error"
                    }
                );
                reply
            }
            Err(error) => json!({ "ok": false, "error": error }),
        };
        writeln!(writer, "{reply}").map_err(|err| format!("control: {err}"))?;
        writer.flush().map_err(|err| format!("control: {err}"))?;
        if session.done {
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_holds_every_button_it_names() {
        assert_eq!(
            parse("step 30 left+a").expect("a step"),
            Command::Step {
                frames: 30,
                buttons: (1 << crate::input::libretro_id::LEFT) | (1 << crate::input::libretro_id::A)
            }
        );
        assert_eq!(
            parse("step 1 down"),
            Ok(Command::Step {
                frames: 1,
                buttons: 1 << crate::input::libretro_id::DOWN
            })
        );
        // No button is a plain run: that is how the game's idle frames are stepped.
        assert_eq!(parse("step 6"), Ok(Command::Step { frames: 6, buttons: 0 }));
    }

    #[test]
    fn a_tap_is_one_button() {
        assert_eq!(
            parse("tap a"),
            Ok(Command::Tap {
                button: crate::input::libretro_id::A
            })
        );
    }

    #[test]
    fn paths_and_plain_commands_keep_their_arguments() {
        assert_eq!(parse("shot /tmp/a.png"), Ok(Command::Shot("/tmp/a.png".into())));
        assert_eq!(parse("state"), Ok(Command::State));
        assert_eq!(parse("ram /tmp/ram.bin"), Ok(Command::Ram("/tmp/ram.bin".into())));
        assert_eq!(
            parse("save-state /tmp/b.state"),
            Ok(Command::SaveState("/tmp/b.state".into()))
        );
        assert_eq!(
            parse("load-state /tmp/b.state"),
            Ok(Command::LoadState("/tmp/b.state".into()))
        );
        assert_eq!(parse("frame"), Ok(Command::Frame));
        assert_eq!(parse("quit"), Ok(Command::Quit));
    }

    #[test]
    fn ghost_takes_zone_position_facing_and_sprite() {
        assert_eq!(
            parse("ghost 443 7.5 14.5 1 240"),
            Ok(Command::Ghost {
                zone: 443,
                x: 7.5,
                y: 14.5,
                facing: 1,
                sprite: 240,
            })
        );
        assert_eq!(
            parse("ghost 439 10 20 0 239"),
            Ok(Command::Ghost {
                zone: 439,
                x: 10.0,
                y: 20.0,
                facing: 0,
                sprite: 239,
            })
        );
        for bad in [
            "ghost",
            "ghost 443 7.5 14.5 1",
            "ghost x 7.5 14.5 1 240",
            "ghost 443 7.5",
            "ghost 443 7.5 14.5 4 240",
            "ghost 443 7.5 14.5 1 77",
            "ghost 443 7.5 14.5 1 240 extra",
            "ghost 443 nan 14.5 1 240",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn peek_and_poke_take_an_address_and_bytes() {
        assert_eq!(
            parse("peek 0x0221a5f0 16"),
            Ok(Command::Peek { addr: 0x0221_A5F0, len: 16 })
        );
        assert_eq!(
            parse("peek 221A5F0 4"),
            Ok(Command::Peek { addr: 0x0221_A5F0, len: 4 }),
            "the 0x is optional"
        );
        assert_eq!(
            parse("poke 0x02000010 0aFF"),
            Ok(Command::Poke { addr: 0x0200_0010, bytes: vec![0x0A, 0xFF] })
        );
    }

    #[test]
    fn peek_and_poke_stay_inside_ds_main_ram() {
        assert!(parse("peek").is_err(), "no address");
        assert!(parse("peek 0x02000000").is_err(), "no length");
        assert!(parse("peek zz 4").is_err(), "not hex");
        assert!(parse("peek 0x02000000 0").is_err(), "nothing to read");
        assert!(parse("peek 0x02000000 4097").is_err(), "over the 4 KiB a reply carries");
        assert!(parse("peek 0x01FFFFFF 1").is_err(), "below main RAM");
        assert!(parse("peek 0x023FFFFF 2").is_err(), "past the end of main RAM");
        assert!(parse("poke 0x02000000").is_err(), "no bytes");
        assert!(parse("poke 0x02000000 abc").is_err(), "odd hex");
        assert!(parse("poke 0x02000000 zz").is_err(), "not hex");
        assert!(parse("poke 0x023FFFFF 0000").is_err(), "past the end of main RAM");
        assert!(parse("poke 0x02000000 00 11").is_err(), "one hex string");
    }

    #[test]
    fn a_bad_command_says_what_it_wanted() {
        assert!(parse("").is_err());
        assert!(parse("step").is_err(), "no frame count");
        assert!(parse("step 0").is_err(), "frames start at 1");
        assert!(parse("step 4 z").is_err(), "unknown button");
        assert!(parse("tap").is_err());
        assert!(parse("tap a b").is_err(), "one button");
        assert!(parse("shot").is_err(), "no path");
        assert!(parse("state now").is_err(), "no argument");
        assert!(parse("nope").is_err());
    }

    #[test]
    fn every_line_of_a_session_parses_on_its_own() {
        let replies: Vec<Result<Command, String>> =
            ["step 6 a", "shot /tmp/a.png", "state", "quit"]
                .iter()
                .map(|line| parse(line))
                .collect();
        assert!(replies.iter().all(Result::is_ok), "{replies:?}");
    }

    #[test]
    fn rgb565_converts_to_opaque_argb() {
        use retro_rs::libretro::retro_pixel_format::RETRO_PIXEL_FORMAT_RGB565;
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
        use retro_rs::libretro::retro_pixel_format::RETRO_PIXEL_FORMAT_RGB565;
        // One row of two pixels padded to a 8-byte pitch.
        let src = [0x00u8, 0xF8, 0xFF, 0xFF, 0xAA, 0xBB, 0xCC, 0xDD];
        let mut out = Vec::new();
        convert(&src, 8, 2, 1, RETRO_PIXEL_FORMAT_RGB565, &mut out);
        assert_eq!(out, vec![0xFFFF_0000, 0xFFFF_FFFF]);
    }

    #[test]
    fn xrgb8888_converts_to_argb() {
        use retro_rs::libretro::retro_pixel_format::RETRO_PIXEL_FORMAT_XRGB8888;
        // XRGB8888 little-endian bytes are B, G, R, X.
        let src = [0x11u8, 0x22, 0x33, 0x00];
        let mut out = Vec::new();
        convert(&src, 4, 1, 1, RETRO_PIXEL_FORMAT_XRGB8888, &mut out);
        assert_eq!(out, vec![0xFF33_2211]);
    }
}

#[cfg(test)]
mod verifier_quit {
    use super::*;

    #[test]
    #[ignore = "needs the copied Boundless ROM, original and sealed ghost save fixtures, and melonDS"]
    fn verifier_quit_before_settle_persists_no_ghosts() {
        let path = |name| std::path::PathBuf::from(std::env::var_os(name).unwrap());
        let rom = path("RYU_ROM");
        let clean = std::fs::read(path("RYU_SAV")).unwrap();
        let dirty = std::fs::read(path("RYU_GHOST_SAVE")).unwrap();
        let mut want = dirty.clone();
        assert!(ryu_core::world::save::clean_ghosts(&mut want).unwrap().removed > 0);
        let dir = crate::launcher::scratch::TempDir::new("quit-before-settle");
        let save = dir.file("game.sav");
        std::fs::write(&save, &clean).unwrap();
        let mut emu = Emulator::create(&path("RYU_CORE"), &rom);
        sram::load(&mut emu, &save).unwrap();
        emu.run(&[]);
        let mut saver = Some(sram::Saver::new(&save, 60.0).seeded(&clean));
        let mut session = Session {
            frame: 1000,
            reporter: Reporter::new(&rom, 60.0, false).unwrap(),
            world: WorldRuntime::new(&rom, "player", None, true),
            done: false,
        };
        assert_eq!(sram::write_save_ram(&mut emu, &dirty).unwrap(), dirty.len());
        assert!(saver.as_mut().unwrap().flush(&emu).unwrap());
        session.world.on_battery_save(1000);
        let reply = session.run(Command::Quit, &mut emu, &mut saver);
        assert_eq!(reply["ok"], true);
        let mut persisted = std::fs::read(save).unwrap();
        assert_eq!(ryu_core::world::save::clean_ghosts(&mut persisted).unwrap().removed, 0);
    }
}
