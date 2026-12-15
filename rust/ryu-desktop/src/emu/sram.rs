//! Battery save (`.sav`) handling: back the file up before a session, copy it into the core's save
//! memory at start, and write it back atomically while it changes and on exit, as RetroArch does
//! with `.srm` files.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use retro_rs::Emulator;
use retro_rs::libretro as ffi;

/// How many timestamped backups of one save are kept.
pub const BACKUP_KEEP: usize = 10;

/// Seconds of emulated frames between two periodic save checks.
const SAVE_EVERY_SECS: f64 = 5.0;

/// Copy `src` into the start of `dst`; returns how many bytes were copied.
pub fn fill_from(dst: &mut [u8], src: &[u8]) -> usize {
    let n = dst.len().min(src.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

/// The core's save memory, writable. retro-rs only hands out a shared slice, so ask the core.
fn save_ram_mut(emu: &mut Emulator) -> Option<&mut [u8]> {
    type GetData = unsafe extern "C" fn(u32) -> *mut std::ffi::c_void;
    type GetSize = unsafe extern "C" fn(u32) -> usize;
    let data = emu.get_symbol::<GetData>(b"retro_get_memory_data")?;
    let size = emu.get_symbol::<GetSize>(b"retro_get_memory_size")?;
    // SAFETY: both are libretro API functions of the loaded core, called with a valid memory id;
    // the core owns the buffer for its whole lifetime and reports its length through
    // `retro_get_memory_size`. The `&mut Emulator` borrow keeps the core alive and stops any other
    // access while the slice lives.
    unsafe {
        let ptr = data(ffi::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
        let len = size(ffi::RETRO_MEMORY_SAVE_RAM);
        (!ptr.is_null() && len > 0).then(|| std::slice::from_raw_parts_mut(ptr, len))
    }
}

/// Load a `.sav` into the core. A missing file is not an error: the game starts without a save.
pub fn load(emu: &mut Emulator, path: &Path) -> Result<usize, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
    };
    let dst = save_ram_mut(emu).ok_or("the core exposes no save memory")?;
    Ok(fill_from(dst, &bytes))
}

/// Write `bytes` into the core's save memory (the same memory `load` fills and `Saver::flush`
/// reads back). Returns how many bytes were copied.
pub fn write_save_ram(emu: &mut Emulator, bytes: &[u8]) -> Result<usize, String> {
    let dst = save_ram_mut(emu).ok_or("the core exposes no save memory")?;
    Ok(fill_from(dst, bytes))
}

/// Write `bytes` to `path` atomically: a `<path>.tmp` next to it, flushed to disk, then renamed
/// over `path`, so a crash never leaves a half-written save behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = std::fs::File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(err) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {err}", path.display()));
    }
    // Best effort: make the rename itself durable.
    if let Some(dir) = path.parent() {
        let _ = std::fs::File::open(dir).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

/// Whether the core's save memory differs from the bytes last written to disk.
pub fn needs_write(last: Option<&[u8]>, current: &[u8]) -> bool {
    last != Some(current)
}

/// `YYYYmmdd-HHMMSS` in UTC for `now`; before the epoch it clamps to `19700101-000000`.
pub fn utc_stamp(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// Days since 1970-01-01 → (year, month, day) in the proleptic Gregorian calendar
/// (Howard Hinnant's `civil_from_days`, no dependency).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (year + i64::from(month <= 2), month, day)
}

/// `<stem>-<stamp>.sav`: the name of one backup of a save called `stem`.
pub fn backup_name(stem: &str, stamp: &str) -> String {
    format!("{stem}-{stamp}.sav")
}

/// Backup file names of `stem` that must go so that at most `keep` remain: the oldest ones.
/// The stamp is fixed-width, so plain name order is time order.
pub fn stale_backups(
    names: impl IntoIterator<Item = String>,
    stem: &str,
    keep: usize,
) -> Vec<String> {
    let prefix = format!("{stem}-");
    let mut own: Vec<String> = names
        .into_iter()
        .filter(|name| name.starts_with(&prefix) && name.ends_with(".sav"))
        .collect();
    own.sort();
    let excess = own.len().saturating_sub(keep);
    own.into_iter().take(excess).collect()
}

/// Copy `sav` into `dir` as a timestamped backup, then prune older backups of the same save.
/// A save that does not exist yet has nothing to back up and yields `None`.
pub fn backup(dir: &Path, sav: &Path) -> Result<Option<PathBuf>, String> {
    let bytes = match std::fs::read(sav) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("cannot read {}: {err}", sav.display())),
    };
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    let stem = sav
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "save".into());
    let dest = dir.join(backup_name(&stem, &utc_stamp(SystemTime::now())));
    write_atomic(&dest, &bytes)?;
    let names = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for stale in stale_backups(names, &stem, BACKUP_KEEP) {
        if let Err(err) = std::fs::remove_file(dir.join(&stale)) {
            eprintln!(
                "backup: cannot remove {}: {err}",
                dir.join(&stale).display()
            );
        }
    }
    Ok(Some(dest))
}

/// Emulated frames per periodic save check: ~5 s at `fps`, never zero.
pub fn frames_between_saves(fps: f64) -> u64 {
    let fps = if fps.is_finite() { fps.max(1.0) } else { 60.0 };
    ((fps * SAVE_EVERY_SECS).round() as u64).max(1)
}

/// Periodic and final saving of the core's save memory to one `.sav`, skipping writes that would
/// change nothing.
pub struct Saver {
    path: PathBuf,
    /// Emulated frames between two checks.
    every: u64,
    /// What the file on disk holds now; `None` until the first write.
    last: Option<Vec<u8>>,
}

impl Saver {
    /// Save to `path` every ~5 s of emulated frames at `fps`.
    pub fn new(path: &Path, fps: f64) -> Saver {
        Saver {
            path: path.to_path_buf(),
            every: frames_between_saves(fps),
            last: None,
        }
    }

    /// Start from what was loaded: the file already holds these bytes, so an unchanged session
    /// writes nothing.
    pub fn seeded(mut self, loaded: &[u8]) -> Saver {
        self.last = Some(loaded.to_vec());
        self
    }

    /// The save file this writer owns.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Periodic hook of the frame loops: write only when the save changed; `true` when it wrote.
    pub fn tick(&mut self, emu: &Emulator, frame: u64) -> Result<bool, String> {
        if frame.is_multiple_of(self.every) {
            return self.flush(emu);
        }
        Ok(false)
    }

    /// Write the save now if it differs from what was last written.
    pub fn flush(&mut self, emu: &Emulator) -> Result<bool, String> {
        let data = emu.save_ram();
        if data.is_empty() {
            return Err("the core exposes no save memory".into());
        }
        if !needs_write(self.last.as_deref(), data) {
            return Ok(false);
        }
        write_atomic(&self.path, data)?;
        self.last = Some(data.to_vec());
        eprintln!(
            "battery save: wrote {} bytes to {}",
            data.len(),
            self.path.display()
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, UNIX_EPOCH};

    /// A temp dir removed when the test ends (the guard lives in the test's scope).
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("ryu-save-{name}-{}-{unique}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch dir");
            Scratch(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn utc_stamp_is_fixed_width_civil_time() {
        assert_eq!(utc_stamp(UNIX_EPOCH), "19700101-000000");
        assert_eq!(
            utc_stamp(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            "20231114-221320"
        );
        assert_eq!(
            utc_stamp(UNIX_EPOCH + Duration::from_secs(946_684_800)),
            "20000101-000000"
        );
        // 2024-02-29T23:59:59Z: the leap day survives.
        assert_eq!(
            utc_stamp(UNIX_EPOCH + Duration::from_secs(1_709_251_199)),
            "20240229-235959"
        );
        // Before the epoch the stamp clamps to the epoch instead of panicking.
        assert_eq!(
            utc_stamp(UNIX_EPOCH - Duration::from_secs(60)),
            "19700101-000000"
        );
    }

    #[test]
    fn backup_name_is_stem_timestamp_sav() {
        assert_eq!(
            backup_name("ImKaleb - Boundless Black 2", "20261212-101112"),
            "ImKaleb - Boundless Black 2-20261212-101112.sav"
        );
    }

    #[test]
    fn stale_backups_keeps_the_newest_per_stem() {
        let names = |prefix: &str| -> Vec<String> {
            (0..12)
                .map(|i| format!("{prefix}-20200101-0000{i:02}.sav"))
                .collect()
        };
        let mut all = names("game");
        all.extend(names("other"));
        let stale = stale_backups(all.clone(), "game", 10);
        assert_eq!(
            stale,
            vec![
                "game-20200101-000000.sav".to_string(),
                "game-20200101-000001.sav".to_string()
            ]
        );
        assert_eq!(
            stale_backups(names("game"), "game", 0).len(),
            12,
            "keep none"
        );
        assert!(
            stale_backups(all, "missing", 1).is_empty(),
            "other stems untouched"
        );
    }

    #[test]
    fn backup_copies_and_rotates_only_its_own_stem() {
        let scratch = Scratch::new("backup");
        let dir = scratch.path();
        let sav = dir.join("Boundless.sav");
        std::fs::write(&sav, b"first").expect("save");
        let backups = dir.join("backups");
        for i in 0..12 {
            std::fs::write(
                backups.join(format!("Boundless-20200101-0000{i:02}.sav")),
                b"old",
            )
            .or_else(|_| {
                std::fs::create_dir_all(&backups)?;
                std::fs::write(
                    backups.join(format!("Boundless-20200101-0000{i:02}.sav")),
                    b"old",
                )
            })
            .expect("old backup");
        }
        std::fs::write(backups.join("Other-20200101-000000.sav"), b"keep").expect("other stem");

        let made = backup(&backups, &sav).expect("backup").expect("a copy");
        assert_eq!(
            made.parent(),
            Some(backups.as_path()),
            "the copy lands in the backup dir"
        );
        let name = made
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap()
            .to_string();
        assert!(
            name.starts_with("Boundless-") && name.ends_with(".sav"),
            "{name}"
        );
        assert!(name.len() == "Boundless-".len() + "YYYYmmdd-HHMMSS.sav".len());
        assert_eq!(std::fs::read(&made).expect("copy"), b"first");
        let left: Vec<String> = std::fs::read_dir(&backups)
            .expect("dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        let own = left.iter().filter(|n| n.starts_with("Boundless-")).count();
        assert_eq!(own, BACKUP_KEEP, "newest {BACKUP_KEEP} kept: {left:?}");
        assert!(left.iter().any(|n| n == "Other-20200101-000000.sav"));
        assert!(
            !left.contains(&"Boundless-20200101-000000.sav".to_string()),
            "oldest pruned"
        );
        assert!(!sav.with_extension("sav.tmp").exists());
    }

    #[test]
    fn backup_of_a_missing_save_is_skipped() {
        let scratch = Scratch::new("missing");
        let sav = scratch.path().join("nope.sav");
        assert_eq!(
            backup(&scratch.path().join("backups"), &sav).expect("no error"),
            None
        );
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_tmp() {
        let scratch = Scratch::new("atomic");
        let sram = scratch.path().join("game.sav");
        std::fs::write(&sram, b"old").expect("old");
        write_atomic(&sram, b"new contents").expect("write");
        assert_eq!(std::fs::read(&sram).expect("read"), b"new contents");
        assert!(!scratch.path().join("game.sav.tmp").exists(), "tmp removed");
        // A file that did not exist yet is created too.
        let fresh = scratch.path().join("fresh.sav");
        write_atomic(&fresh, b"x").expect("create");
        assert_eq!(std::fs::read(&fresh).expect("read"), b"x");
    }

    #[test]
    fn needs_write_only_when_the_bytes_differ() {
        assert!(needs_write(None, b"new"));
        assert!(!needs_write(Some(b"same"), b"same"));
        assert!(needs_write(Some(b"old"), b"new"));
        assert!(needs_write(Some(b"short"), b"longer"));
    }

    #[test]
    fn frames_between_saves_is_five_seconds() {
        assert_eq!(frames_between_saves(60.0), 300);
        assert_eq!(frames_between_saves(59.826), 299);
        assert_eq!(frames_between_saves(0.0), 5, "garbage fps still checks");
        assert_eq!(frames_between_saves(f64::NAN), 300);
    }

    #[test]
    fn copies_a_shorter_file_and_keeps_the_rest() {
        let mut dst = [0xffu8; 6];
        assert_eq!(fill_from(&mut dst, &[1, 2, 3]), 3);
        assert_eq!(dst, [1, 2, 3, 0xff, 0xff, 0xff]);
    }

    #[test]
    fn truncates_a_longer_file() {
        let mut dst = [0u8; 2];
        assert_eq!(fill_from(&mut dst, &[7, 8, 9]), 2);
        assert_eq!(dst, [7, 8]);
    }
}
