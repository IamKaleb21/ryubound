//! The emulator without a window: the closed-loop control driver and scripted headless runs.
//!
//! `--headless` keeps the old command-line frontend's shape (`<core.so> <rom.nds> [--sav <file>]`
//! and its options) without opening SDL, the webview or an audio device. With `--control <socket>`
//! the session stays paused between commands (see [`super::control`]); with `--script <file>` it
//! runs the scripted presses to the script's last frame; with neither it runs a short smoke loop.

use std::path::{Path, PathBuf};

use retro_rs::Emulator;
use retro_rs::input::Input;

use super::{report, sane_fps, script, sram};
use crate::input;

/// Frames the headless loop runs when no `--control` socket and no `--script` frame range says how
/// long to run: the old frontend's no-display fallback.
const DEFAULT_HEADLESS_FRAMES: u64 = 300;

/// Arguments of a headless run.
pub struct Config {
    pub core: PathBuf,
    pub rom: PathBuf,
    /// Battery save loaded at start and written back as it changes and on exit.
    pub sav: Option<PathBuf>,
    /// Where the timestamped backup of `sav` goes (`None` disables backups).
    pub backup_dir: Option<PathBuf>,
    /// A savestate to jump to once the core is loaded.
    pub load_state: Option<PathBuf>,
    /// A scripted run's input (see [`script`]).
    pub script: Vec<script::Step>,
    /// Answer commands on this Unix socket instead of running free (see [`super::control`]).
    pub control: Option<PathBuf>,
}

/// Run the emulator headless with these options.
pub fn run(config: &Config) -> Result<(), String> {
    let (core_rom, world_available) = crate::shared::runtime::patched_rom(&config.rom);
    let mut emu = Emulator::create(&config.core, &core_rom);
    // The save goes in before the first frame, as RetroArch loads `.srm` files.
    let mut cleaning = crate::shared::saveclean::SaveCleaning::ALLOWED;
    if let Some(sav) = &config.sav {
        let start = crate::shared::saveclean::start_save(sav, config.backup_dir.as_deref());
        cleaning = start.cleaning;
        if config.backup_dir.is_some() {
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
            crate::shared::saveclean::StartClean::Cleaned { removed } => eprintln!(
                "save cleaning: removed {removed} ghost record(s) before loading {}",
                sav.display()
            ),
            crate::shared::saveclean::StartClean::Clean => {}
            crate::shared::saveclean::StartClean::Refused(err) => {
                eprintln!("save cleaning: {err}; starting without cleaning the save")
            }
        }
        let n = sram::load(&mut emu, sav)?;
        eprintln!("battery save: loaded {n} bytes from {}", sav.display());
    }
    // One frame so the core publishes its framebuffer size, pixel format and fps.
    emu.run(&[]);

    let fps = sane_fps(emu.get_video_fps());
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
    // Seeded with what was loaded, so a session that never saves writes nothing.
    let mut saver = config
        .sav
        .as_ref()
        .map(|sav| sram::Saver::new(sav, fps).seeded(emu.save_ram()));

    let mut world = crate::shared::runtime::WorldRuntime::new(
        &config.rom,
        "player",
        None,
        world_available,
    );
    world.set_cleaning(cleaning);

    if let Some(socket) = &config.control {
        // The closed-loop driver: paused between commands, one JSON line back per command.
        let reporter = report::Reporter::new(&config.rom, fps, false)?;
        return serve_control(&mut emu, socket, reporter, saver, world);
    }

    let reporter = report::Reporter::new(&config.rom, fps, false)?;
    let mut reader = report::AsyncReporter::spawn(reporter, |_state| {})?;
    let frames = config
        .script
        .iter()
        .map(|step| step.to)
        .max()
        .unwrap_or(DEFAULT_HEADLESS_FRAMES);
    eprintln!("headless: running {frames} frames");
    for frame in 1..=frames {
        let mask = script::mask_at(&config.script, frame);
        if mask == 0 {
            emu.run(&[]);
        } else {
            emu.run(&[Input {
                joypad: Some(input::buttons_from_mask(mask)),
                ..Input::default()
            }]);
        }
        reader.read(&emu, frame);
        if let Some(saver) = saver.as_mut() {
            match saver.tick(&emu, frame) {
                Ok(true) => world.on_battery_save(frame),
                Ok(false) => {}
                Err(err) => eprintln!("battery save: {err}"),
            }
        }
        world.pump(&mut emu, frame, true, &mut saver, None, &[]);
    }
    if saver.is_some() {
        world.before_final_flush(&mut emu, "headless exit");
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

#[cfg(unix)]
fn serve_control(
    emu: &mut Emulator,
    socket: &Path,
    reporter: report::Reporter,
    saver: Option<sram::Saver>,
    world: crate::shared::runtime::WorldRuntime,
) -> Result<(), String> {
    super::control::serve(emu, socket, reporter, saver, world)
}

#[cfg(not(unix))]
fn serve_control(
    _emu: &mut Emulator,
    _socket: &Path,
    _reporter: report::Reporter,
    _saver: Option<sram::Saver>,
    _world: crate::shared::runtime::WorldRuntime,
) -> Result<(), String> {
    Err("--control needs a Unix socket, which this platform does not have".to_string())
}

#[cfg(test)]
mod verifier_failed_backup_exit {
    use super::*;

    #[test]
    #[ignore = "real copied ROM, ghost save and melonDS"]
    fn verifier_failed_backup_prevents_exit_cleanup_rewrite() {
        let env = |s| PathBuf::from(std::env::var_os(s).unwrap());
        let dir = crate::launcher::scratch::TempDir::new("failed-backup-exit");
        let sav = dir.file("game.sav");
        let backup = dir.file("backup");
        let before = std::fs::read(env("RYU_GHOST_SAVE")).unwrap();
        std::fs::write(&sav, &before).unwrap();
        std::fs::write(&backup, b"not a directory").unwrap();
        run(&Config {
            core: env("RYU_CORE"), rom: env("RYU_ROM"), sav: Some(sav.clone()),
            backup_dir: Some(backup), load_state: None, script: Vec::new(), control: None,
        }).unwrap();
        let after = std::fs::read(&sav).unwrap();
        let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 0, "save changed despite failed backup and no game save");
    }
}
