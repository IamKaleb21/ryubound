//! Save cleaning hooks: before a session loads the save and after an in-game save settles.
//!
//! The pure decision is "clean a copy with the core's `clean_ghosts`; only a validated result that
//! removed something replaces the original". At session start the session backup is taken before
//! this, and an invalid save is never touched (play still starts). During play the save-settle
//! gate is the trade code's [`SaveGate`](crate::trade::enforce::SaveGate): cleaning runs once the
//! flushed battery save has settled, writes the cleaned copy into the core's save RAM and flushes
//! the `.sav` through the existing [`sram::Saver`](crate::emu::sram::Saver).

use std::path::{Path, PathBuf};

use retro_rs::Emulator;

use crate::emu::sram::write_save_ram;
use crate::trade::enforce::SaveGate;

/// Length of a whole Boundless Black 2 save image.
pub const SAVE_LEN: usize = ryu_core::world::save::SAVE_LEN;

/// What cleaning one save image decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanOutcome {
    /// Ghost records were removed and the result validated; `bytes` is the cleaned image.
    Cleaned { bytes: Vec<u8>, removed: usize },
    /// There were no ghost records: leave the image untouched.
    Unchanged,
    /// The save did not validate or cleaning failed: leave it untouched.
    Invalid(String),
}

fn decide_clean(
    original: &[u8],
    clean: impl FnOnce(&mut [u8]) -> Result<usize, String>,
    validate: impl FnOnce(&[u8]) -> Result<(), String>,
) -> CleanOutcome {
    let mut copy = original.to_vec();
    let removed = match clean(&mut copy) {
        Ok(removed) => removed,
        Err(err) => return CleanOutcome::Invalid(err),
    };
    if removed == 0 {
        return CleanOutcome::Unchanged;
    }
    if let Err(err) = validate(&copy) {
        return CleanOutcome::Invalid(err);
    }
    CleanOutcome::Cleaned {
        bytes: copy,
        removed,
    }
}

/// Clean a copy of `ram` (a core save RAM image or a `.sav` file): the result is written only when
/// ghost records were removed and the cleaned image validates.
#[must_use]
pub fn plan_clean(ram: &[u8]) -> CleanOutcome {
    if ram.len() != SAVE_LEN {
        return CleanOutcome::Invalid(format!(
            "save image is {} bytes, expected exactly {SAVE_LEN}",
            ram.len()
        ));
    }
    decide_clean(
        ram,
        |copy| {
            ryu_core::world::save::clean_ghosts(copy)
                .map(|report| report.removed)
                .map_err(|err| err.to_string())
        },
        |copy| {
            ryu_core::world::save::validate(copy).map_err(|err| err.to_string())
        },
    )
}

/// What cleaning did to the `.sav` file before the session loaded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartClean {
    /// The cleaned save replaced the file (the original is in the session backup).
    Cleaned { removed: usize },
    /// The file held no ghost records or did not exist.
    Clean,
    /// The file was left untouched; the message says why.
    Refused(String),
}

/// Clean the `.sav` at `sav` before the core loads it. Call only after the session backup was
/// taken. An invalid save is left byte for byte as it was and reported.
#[must_use]
pub fn clean_at_start(sav: &Path) -> StartClean {
    let bytes = match std::fs::read(sav) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return StartClean::Clean,
        Err(err) => return StartClean::Refused(format!("cannot read {}: {err}", sav.display())),
    };
    match plan_clean(&bytes) {
        CleanOutcome::Cleaned { bytes, removed } => {
            match crate::emu::sram::write_atomic(sav, &bytes) {
                Ok(()) => StartClean::Cleaned { removed },
                Err(err) => StartClean::Refused(err),
            }
        }
        CleanOutcome::Unchanged => StartClean::Clean,
        CleanOutcome::Invalid(err) => StartClean::Refused(err),
    }
}

/// The single session-level "cleaning allowed" flag, decided once at session start. Only a
/// session whose start backup succeeded may clean a save at any time; every runtime clean goes
/// through [`SaveCleaning::clean_core`] (or [`SaveCleaning::before_final_flush`]) which checks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveCleaning {
    allowed: bool,
}

impl SaveCleaning {
    pub const ALLOWED: SaveCleaning = SaveCleaning { allowed: true };
    pub const DISABLED: SaveCleaning = SaveCleaning { allowed: false };

    /// Whether this session may clean at all.
    #[must_use]
    pub fn is_allowed(self) -> bool {
        self.allowed
    }

    /// The single cleaning entry point for the core's save RAM: returns `None` when cleaning is
    /// disabled for this session, otherwise the validated clean outcome.
    pub fn clean_core(self, emu: &mut Emulator) -> Option<CleanOutcome> {
        if !self.allowed {
            return None;
        }
        Some(clean_core_save_now(emu))
    }

    /// Clean the core's save RAM right before a final flush when allowed; when cleaning is
    /// disabled, leave the game's bytes untouched and log why.
    pub fn before_final_flush(self, emu: &mut Emulator, reason: &str) {
        let Some(outcome) = self.clean_core(emu) else {
            eprintln!(
                "world: save cleaning is disabled for this session because there is no backup; flushing the game's bytes unchanged ({reason})"
            );
            return;
        };
        match outcome {
            CleanOutcome::Cleaned { removed, .. } => {
                eprintln!("world: removed {removed} ghost record(s) before the final flush ({reason})");
            }
            CleanOutcome::Unchanged => {}
            CleanOutcome::Invalid(err) => {
                eprintln!(
                    "world: save not cleaned before the final flush ({reason}): {err}; flushing the game's bytes unchanged"
                );
            }
        }
    }
}

/// The session's save backup result and start cleaning, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartSave {
    pub backup: Result<Option<PathBuf>, String>,
    pub clean: StartClean,
    /// Decided once here from whether the backup succeeded and a backup dir was configured.
    pub cleaning: SaveCleaning,
}

fn start_save_with(
    sav: &Path,
    backup_dir: Option<&Path>,
    clean: impl FnOnce(&Path) -> StartClean,
) -> StartSave {
    let backup = match backup_dir {
        Some(dir) => crate::emu::sram::backup(dir, sav),
        None => Ok(None),
    };
    // The backup must exist before cleaning may replace the save: a failed backup, or no backup
    // directory configured at all, leaves the file untouched and disables cleaning for the whole
    // session.
    let backup_ok = backup.is_ok() && backup_dir.is_some();
    let cleaning = if backup_ok {
        SaveCleaning::ALLOWED
    } else {
        SaveCleaning::DISABLED
    };
    let clean = match (&backup, backup_dir.is_some()) {
        (Err(err), _) => StartClean::Refused(format!(
            "cleaning disabled for this session because there is no backup (backup failed: {err}); save left untouched"
        )),
        (Ok(_), false) => StartClean::Refused(
            "cleaning disabled for this session because there is no backup (no backup directory configured); save left untouched"
                .to_string(),
        ),
        (Ok(_), true) => clean(sav),
    };
    StartSave {
        backup,
        clean,
        cleaning,
    }
}

/// Back the save up (when a backup dir was given) and then clean the `.sav` at start, in that
/// order.
#[must_use]
pub fn start_save(sav: &Path, backup_dir: Option<&Path>) -> StartSave {
    start_save_with(sav, backup_dir, clean_at_start)
}

/// Clean the core's save RAM in place with the same validated decision as after a settled save.
/// On a valid cleaned image the cleaned bytes replace the core's save RAM; otherwise the core's
/// bytes are left untouched.
fn clean_core_save_now(emu: &mut Emulator) -> CleanOutcome {
    match plan_clean(emu.save_ram()) {
        CleanOutcome::Cleaned { bytes, removed } => match write_save_ram(emu, &bytes) {
            Ok(_) => CleanOutcome::Cleaned { bytes, removed },
            Err(err) => CleanOutcome::Invalid(format!(
                "cannot write the cleaned save into the core: {err}"
            )),
        },
        other => other,
    }
}

/// The save-settle gate for post-save ghost cleaning: reused the trade code's [`SaveGate`] so both
/// sides wait the same [`SAVE_SETTLE_FRAMES`] after the last battery-save write.
#[derive(Debug, Default)]
pub struct SettleClean {
    gate: SaveGate,
}

impl SettleClean {
    #[must_use]
    pub fn new() -> SettleClean {
        SettleClean {
            gate: SaveGate::new(),
        }
    }

    /// A battery-save write happened at `frame`; the settle window restarts.
    pub fn on_save_write(&mut self, frame: u64) {
        self.gate.on_write(frame, Vec::new());
    }

    /// Whether the last write has settled at `frame` (true once, then false until the next write).
    pub fn due(&mut self, frame: u64) -> bool {
        self.gate.settled(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;
    use crate::trade::enforce::SAVE_SETTLE_FRAMES;

    #[test]
    fn a_clean_write_is_offered_only_when_records_were_removed_and_validated() {
        let original = b"original-save-bytes".to_vec();
        let cleaned = decide_clean(
            &original,
            |copy| {
                copy[..2].copy_from_slice(b"Co");
                Ok(2)
            },
            |copy| {
                assert_eq!(&copy[..2], b"Co");
                Ok(())
            },
        );
        assert_eq!(
            cleaned,
            CleanOutcome::Cleaned {
                bytes: b"Coiginal-save-bytes".to_vec(),
                removed: 2
            }
        );
    }

    #[test]
    fn no_removed_records_means_the_save_is_left_alone() {
        let original = b"original".to_vec();
        let outcome = decide_clean(
            &original,
            |_| Ok(0),
            |_| panic!("validation must not run when nothing was removed"),
        );
        assert_eq!(outcome, CleanOutcome::Unchanged);
    }

    #[test]
    fn an_invalid_save_or_a_failed_validation_writes_nothing() {
        let original = b"original".to_vec();
        assert_eq!(
            decide_clean(
                &original,
                |_| Err("seal does not match".into()),
                |_| panic!("not called"),
            ),
            CleanOutcome::Invalid("seal does not match".into())
        );
        assert_eq!(
            decide_clean(
                &original,
                |copy| {
                    copy[0] = b'X';
                    Ok(1)
                },
                |_| Err("block CRC".into()),
            ),
            CleanOutcome::Invalid("block CRC".into())
        );
        // A real image that is not a valid Boundless save is refused untouched by plan_clean.
        assert!(matches!(plan_clean(b"short"), CleanOutcome::Invalid(_)));
        let zeros = vec![0u8; SAVE_LEN];
        assert!(matches!(plan_clean(&zeros), CleanOutcome::Invalid(_)));
    }

    #[test]
    fn an_invalid_save_file_is_left_byte_for_byte_and_reported() {
        let dir = TempDir::new("saveclean-invalid");
        let sav = dir.file("game.sav");
        std::fs::write(&sav, b"not a boundless save").expect("write");
        let outcome = clean_at_start(&sav);
        assert!(matches!(outcome, StartClean::Refused(_)), "{outcome:?}");
        assert_eq!(std::fs::read(&sav).expect("read"), b"not a boundless save");
        assert_eq!(clean_at_start(&dir.file("missing.sav")), StartClean::Clean);
    }

    #[test]
    fn the_session_backup_is_taken_before_the_save_is_cleaned() {
        let dir = TempDir::new("saveclean-order");
        let sav = dir.file("game.sav");
        let original = b"player save with ghosts".to_vec();
        std::fs::write(&sav, &original).expect("write");
        let backups = dir.file("backups");
        let start = start_save_with(&sav, Some(&backups), |path| {
            // Simulate the cleaning replacing the save file.
            std::fs::write(path, b"cleaned save").expect("clean");
            StartClean::Cleaned { removed: 1 }
        });
        let copy = start.backup.expect("backup ok").expect("a backup copy");
        assert_eq!(
            std::fs::read(&copy).expect("backup"),
            original,
            "the backup holds the pre-clean save"
        );
        assert_eq!(std::fs::read(&sav).expect("save"), b"cleaned save");
        assert_eq!(start.clean, StartClean::Cleaned { removed: 1 });

        // Without a backup dir there is no copy, and the cleaning still runs.
        let start = start_save_with(&sav, None, |_| StartClean::Clean);
        assert_eq!(start.backup, Ok(None));
        assert!(!start.cleaning.is_allowed());
    }

    #[test]
    fn cleaning_waits_for_the_save_to_settle_like_the_trade_check() {
        let mut settle = SettleClean::new();
        assert!(!settle.due(1000), "no battery-save write yet");
        settle.on_save_write(100);
        assert!(
            !settle.due(100 + SAVE_SETTLE_FRAMES - 1),
            "one frame short of the settle window"
        );
        assert!(settle.due(100 + SAVE_SETTLE_FRAMES));
        assert!(!settle.due(100 + SAVE_SETTLE_FRAMES + 10), "only once per write");
        settle.on_save_write(1000);
        settle.on_save_write(1200);
        assert!(!settle.due(1000 + SAVE_SETTLE_FRAMES), "the second write restarted it");
        assert!(settle.due(1200 + SAVE_SETTLE_FRAMES));
    }

    #[test]
    fn cleaning_never_touches_the_trade_checks_regions() {
        // save_eligible reads the party/boxes regions in both copies; clean_ghosts touches block
        // 41, the checksum table and the seal slots. The ranges must not overlap.
        let trade_ranges = [
            (0x18E00usize, 0x19330usize),
            (0x400, 0x18400),
            (0xC5000 + 0x18E00, 0xC5000 + 0x19330),
            (0xC5000 + 0x400, 0xC5000 + 0x18400),
        ];
        let clean_ranges = [
            (0x1E200usize, 0x1E200 + 0x1400 + 4),
            (0x36200, 0x362C4),
            (0xC5000 + 0x1E200, 0xC5000 + 0x1E200 + 0x1400 + 4),
            (0xC5000 + 0x36200, 0xC5000 + 0x362C4),
            (0x80000, 0x80080),
            (0xA0000, 0xA0080),
        ];
        for (trade_start, trade_end) in trade_ranges {
            for (clean_start, clean_end) in clean_ranges {
                assert!(
                    trade_end <= clean_start || clean_end <= trade_start,
                    "trade region {trade_start:#x}..{trade_end:#x} overlaps clean region {clean_start:#x}..{clean_end:#x}"
                );
            }
        }
    }

    #[test]
    fn no_configured_backup_dir_also_leaves_the_save_untouched() {
        let dir = TempDir::new("no-backup-dir");
        let sav = dir.file("game.sav");
        std::fs::write(&sav, b"before").unwrap();
        let out = start_save_with(&sav, None, |path| {
            std::fs::write(path, b"cleaned").unwrap();
            StartClean::Cleaned { removed: 1 }
        });
        assert_eq!(out.backup, Ok(None));
        assert!(matches!(out.clean, StartClean::Refused(_)));
        assert_eq!(std::fs::read(sav).unwrap(), b"before");
    }

    #[test]
    fn verifier_no_clean_after_failed_backup() {
        let dir = TempDir::new("backup-failure");
        let sav = dir.file("game.sav");
        let backups = dir.file("backup");
        std::fs::write(&sav, b"before").unwrap();
        std::fs::write(&backups, b"ordinary file blocking the directory").unwrap();
        let out = start_save_with(&sav, Some(&backups), |path| {
            std::fs::write(path, b"cleaned").unwrap();
            StartClean::Cleaned { removed: 1 }
        });
        assert!(out.backup.is_err());
        assert_eq!(std::fs::read(sav).unwrap(), b"before");
    }
}
