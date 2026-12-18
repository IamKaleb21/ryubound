//! Where the melonDS DS core lives: next to the binary, in the new or legacy data dir, or in the
//! dev tree.

use std::path::{Path, PathBuf};

use super::config;
use crate::dirs::Os;

const CORE_UNIX: &str = "melondsds_libretro.so";
const CORE_WINDOWS: &str = "melondsds_libretro.dll";
const DEV_CORE_UNIX: &str = "tools/native/linux-x64/melondsds_libretro.so";
const DEV_CORE_WINDOWS: &str = "tools/native/windows-x64/melondsds_libretro.dll";

/// The core file name for an operating system.
#[must_use]
pub const fn core_file_for(os: Os) -> &'static str {
    match os {
        Os::Unix => CORE_UNIX,
        Os::Windows => CORE_WINDOWS,
    }
}

/// The core as checked out in this repository for an operating system, relative to the working
/// directory.
#[must_use]
pub const fn dev_core_for(os: Os) -> &'static str {
    match os {
        Os::Unix => DEV_CORE_UNIX,
        Os::Windows => DEV_CORE_WINDOWS,
    }
}

/// The core file name for this build.
pub const CORE_FILE: &str = core_file_for(Os::CURRENT);

/// The core as checked out in this repository for this build, relative to the working directory.
pub const DEV_CORE: &str = dev_core_for(Os::CURRENT);

/// The message shown when no core can be found on `os`.
#[must_use]
pub fn missing_for(os: Os) -> String {
    match os {
        Os::Unix => format!(
            "The melonDS DS core ({CORE_UNIX}) was not found. Put it next to the ryubound binary or in ~/.local/share/ryubound/."
        ),
        Os::Windows => format!(
            "The melonDS DS core ({CORE_WINDOWS}) was not found. Put it next to Ryubound.exe or in %LOCALAPPDATA%\\ryubound\\."
        ),
    }
}

/// First existing of: `exe_dir/CORE_FILE`, `data_dir/CORE_FILE`, `legacy_data_dir/CORE_FILE`,
/// `cwd/DEV_CORE`.
pub fn resolve(
    exe_dir: &Path,
    data_dir: &Path,
    legacy_data_dir: &Path,
    cwd: &Path,
) -> Option<PathBuf> {
    [
        exe_dir.join(CORE_FILE),
        data_dir.join(CORE_FILE),
        legacy_data_dir.join(CORE_FILE),
        cwd.join(DEV_CORE),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

/// `resolve` for this process, with the message shown when nothing is found.
pub fn find() -> Result<PathBuf, String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let data = config::data_home();
    let data_dir = data.join("ryubound");
    let legacy_data_dir = data.join("ryu");
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve(&exe_dir, &data_dir, &legacy_data_dir, &cwd).ok_or_else(|| missing_for(Os::CURRENT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;

    #[test]
    fn the_core_file_name_follows_the_operating_system() {
        assert_eq!(core_file_for(Os::Unix), "melondsds_libretro.so");
        assert_eq!(core_file_for(Os::Windows), "melondsds_libretro.dll");
        assert_eq!(CORE_FILE, core_file_for(Os::CURRENT));
    }

    #[test]
    fn the_dev_core_path_follows_the_operating_system() {
        assert_eq!(
            dev_core_for(Os::Unix),
            "tools/native/linux-x64/melondsds_libretro.so"
        );
        assert_eq!(
            dev_core_for(Os::Windows),
            "tools/native/windows-x64/melondsds_libretro.dll"
        );
        assert_eq!(DEV_CORE, dev_core_for(Os::CURRENT));
    }

    #[test]
    fn the_dev_core_is_found_when_it_is_the_only_one() {
        let dir = TempDir::new("core-dev");
        let dev = dir.file(DEV_CORE);
        std::fs::create_dir_all(dev.parent().expect("parent")).expect("mkdir");
        std::fs::write(&dev, b"core").expect("write");

        let found = resolve(
            &dir.file("bin"),
            &dir.file("data/ryubound"),
            &dir.file("data/ryu"),
            dir.path(),
        );
        assert_eq!(found, Some(dev));
    }

    #[test]
    fn the_core_next_to_the_binary_wins() {
        let dir = TempDir::new("core-exe");
        let exe = dir.file("bin").join(CORE_FILE);
        let data = dir.file("data/ryubound").join(CORE_FILE);
        let legacy = dir.file("data/ryu").join(CORE_FILE);
        let dev = dir.file(DEV_CORE);
        for path in [&exe, &data, &legacy, &dev] {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, b"core").expect("write");
        }

        let found = resolve(
            &dir.file("bin"),
            &dir.file("data/ryubound"),
            &dir.file("data/ryu"),
            dir.path(),
        );
        assert_eq!(found, Some(exe));
    }

    #[test]
    fn the_data_dir_is_used_when_the_binary_has_none() {
        let dir = TempDir::new("core-data");
        let data = dir.file("data/ryubound").join(CORE_FILE);
        std::fs::create_dir_all(data.parent().expect("parent")).expect("mkdir");
        std::fs::write(&data, b"core").expect("write");

        let found = resolve(
            &dir.file("bin"),
            &dir.file("data/ryubound"),
            &dir.file("data/ryu"),
            dir.path(),
        );
        assert_eq!(found, Some(data));
    }

    #[test]
    fn the_new_data_dir_wins_over_the_legacy_one() {
        let dir = TempDir::new("core-both-data");
        let data = dir.file("data/ryubound").join(CORE_FILE);
        let legacy = dir.file("data/ryu").join(CORE_FILE);
        for path in [&data, &legacy] {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, b"core").expect("write");
        }

        let found = resolve(
            &dir.file("bin"),
            &dir.file("data/ryubound"),
            &dir.file("data/ryu"),
            dir.path(),
        );
        assert_eq!(found, Some(data));
    }

    #[test]
    fn the_legacy_data_dir_is_still_found() {
        let dir = TempDir::new("core-legacy-data");
        let legacy = dir.file("data/ryu").join(CORE_FILE);
        std::fs::create_dir_all(legacy.parent().expect("parent")).expect("mkdir");
        std::fs::write(&legacy, b"core").expect("write");

        let found = resolve(
            &dir.file("bin"),
            &dir.file("data/ryubound"),
            &dir.file("data/ryu"),
            dir.path(),
        );
        assert_eq!(found, Some(legacy));
    }

    #[test]
    fn nothing_found_is_reported_as_missing() {
        let dir = TempDir::new("core-none");
        assert_eq!(
            resolve(
                &dir.file("bin"),
                &dir.file("data/ryubound"),
                &dir.file("data/ryu"),
                dir.path(),
            ),
            None
        );
    }

    #[test]
    fn the_missing_core_message_names_the_file_and_the_place_to_put_it() {
        let unix = missing_for(Os::Unix);
        assert!(unix.contains("melondsds_libretro.so"), "{unix}");
        assert!(unix.contains("~/.local/share/ryubound"), "{unix}");
        let windows = missing_for(Os::Windows);
        assert!(windows.contains("melondsds_libretro.dll"), "{windows}");
        assert!(windows.contains("%LOCALAPPDATA%\\ryubound"), "{windows}");
    }
}
