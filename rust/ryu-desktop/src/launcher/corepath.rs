//! Where the melonDS DS core lives: next to the binary, in the new or legacy data dir, or in the
//! dev tree.

use std::path::{Path, PathBuf};

use super::config;

/// The core file name.
pub const CORE_FILE: &str = "melondsds_libretro.so";

/// The core as checked out in this repository, relative to the working directory.
pub const DEV_CORE: &str = "tools/native/linux-x64/melondsds_libretro.so";

/// The message shown when no core can be found anywhere.
pub const MISSING: &str = "The melonDS DS core (melondsds_libretro.so) was not found. \
Put it next to the ryubound binary or in ~/.local/share/ryubound/.";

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
    resolve(&exe_dir, &data_dir, &legacy_data_dir, &cwd).ok_or_else(|| MISSING.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;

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
        assert!(MISSING.contains(CORE_FILE), "{MISSING}");
        assert!(MISSING.contains("~/.local/share/ryubound"), "{MISSING}");
    }
}
