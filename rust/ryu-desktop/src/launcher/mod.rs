//! The launcher's logic, without a window: the remembered form, the ROM check, the address a
//! friend types, the relay this machine hosts on request, and what "Play" turns into.
//!
//! Every module here is pure or touches the filesystem only through paths it is handed, so the
//! page-facing commands in `main.rs` stay thin and these stay testable.

pub mod addr;
pub mod config;
pub mod corepath;
pub mod launch;
pub mod netip;
pub mod relay;
pub mod rom;
pub mod room;
pub mod session;

/// Scratch directories for tests: under the system temp dir, removed on drop.
#[cfg(test)]
pub(crate) mod scratch {
    use std::path::{Path, PathBuf};

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> TempDir {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let dir = std::env::temp_dir()
                .join(format!("ryu-desktop-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("create the temp dir");
            TempDir(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }

        pub fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
