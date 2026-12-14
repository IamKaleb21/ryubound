//! Everything the app prints to stderr also goes to a small file, so a problem seen in the installed
//! app can be read afterwards.
//!
//! Started from the app menu, Ryubound's stderr goes nowhere: a panic in a thread, a reader that stops or
//! a sound clock that cannot keep up disappear with the terminal that is not there. This module tees
//! file descriptor 2 into `$XDG_STATE_HOME/ryubound/ryubound.log` (`~/.local/state/ryubound/ryubound.log`
//! by default) and keeps the newest megabyte, leaving the previous one beside it as
//! `ryubound.log.1`. stderr still
//! receives every byte.
//!
//! The redirection itself is Unix (a pipe and `dup2`); elsewhere the app keeps writing to stderr and
//! [`install`] says why it cannot keep a file. The log is a diagnostic aid, never a reason to refuse
//! to start: [`install`] returns an error the caller prints and ignores.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The log file's name inside the state directory's `ryubound` folder.
pub const FILE: &str = "ryubound.log";
/// Most bytes one log holds before it is rotated.
pub const LIMIT: u64 = 1 << 20;

/// The directory of the log: `$XDG_STATE_HOME/ryubound`, else `$HOME/.local/state/ryubound`; `None` when
/// neither variable names a place to write.
#[must_use]
pub fn dir(xdg_state_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let state = xdg_state_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|value| !value.is_empty())
                .map(|value| PathBuf::from(value).join(".local/state"))
        })?;
    Some(state.join("ryubound"))
}

/// The log file for the running system's environment.
#[must_use]
pub fn path_from_env() -> Option<PathBuf> {
    dir(
        std::env::var_os("XDG_STATE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
    .map(|dir| dir.join(FILE))
}

/// Start teeing stderr into the log file and return its path.
pub fn install() -> Result<PathBuf, String> {
    let path = path_from_env().ok_or("no XDG_STATE_HOME or HOME to write the log")?;
    watch(&path)?;
    Ok(path)
}

/// One log file that rotates to `<name>.1` once it holds [`LIMIT`] bytes.
#[derive(Debug)]
pub struct Log {
    file: File,
    path: PathBuf,
    size: u64,
    limit: u64,
}

impl Log {
    /// Open (or create) the log at `path`, rotating one that is already at its limit.
    pub fn open(path: &Path, limit: u64) -> Result<Log, String> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
        let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        let mut log = Log {
            file,
            path: path.to_path_buf(),
            size,
            limit: limit.max(1),
        };
        if log.size >= log.limit {
            log.rotate().map_err(|err| {
                format!("cannot rotate {}: {err}", log.path.display())
            })?;
        }
        Ok(log)
    }

    /// Append bytes, rotating first when they would carry the file past its limit.
    pub fn write(&mut self, bytes: &[u8]) {
        if self.size > 0 && self.size.saturating_add(bytes.len() as u64) > self.limit {
            // A log that cannot rotate is still better than no log: keep writing to it.
            let _ = self.rotate();
        }
        if self.file.write_all(bytes).is_ok() {
            self.size = self.size.saturating_add(bytes.len() as u64);
        }
    }

    /// Move the log aside as `<name>.1` and start a new one.
    fn rotate(&mut self) -> std::io::Result<()> {
        let previous = self.path.with_extension("log.1");
        // The previous run's tail is what it is: replace it.
        let _ = std::fs::remove_file(&previous);
        std::fs::rename(&self.path, &previous)?;
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.size = 0;
        Ok(())
    }
}

/// Copy every chunk `source` produces to `stderr` and the log, until the source closes.
///
/// Both writes are best effort: a failing stderr or log never stops the copy, so the pipe the
/// process writes into always drains (a full pipe would block every `eprintln!`).
pub fn copy_through<R: Read, W: Write>(mut source: R, mut stderr: W, mut log: Log) {
    let mut buffer = [0u8; 8192];
    loop {
        match source.read(&mut buffer) {
            Ok(0) => return,
            Ok(n) => {
                let _ = stderr.write_all(&buffer[..n]);
                log.write(&buffer[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Point file descriptor 2 at a pipe and copy everything written there to the real stderr and the
/// log file.
#[cfg(unix)]
pub fn watch(path: &Path) -> Result<(), String> {
    use std::os::fd::FromRawFd;

    // `pipe`, `dup` and `dup2` are the only libc calls this needs; declaring them here keeps the
    // dependency list (and the packaged binary) as it is.
    unsafe extern "C" {
        fn dup(fd: i32) -> i32;
        fn dup2(source: i32, destination: i32) -> i32;
        fn pipe(fds: *mut i32) -> i32;
        fn close(fd: i32) -> i32;
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let log = Log::open(path, LIMIT)?;
    // SAFETY: the calls are the documented POSIX ones; every descriptor is checked before use and
    // the two that are kept are owned by `File`s that close them.
    let saved = unsafe { dup(2) };
    if saved < 0 {
        return Err("cannot duplicate stderr".to_string());
    }
    let mut fds = [0i32; 2];
    if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
        unsafe { close(saved) };
        return Err("cannot open the log pipe".to_string());
    }
    if unsafe { dup2(fds[1], 2) } < 0 {
        unsafe {
            close(saved);
            close(fds[0]);
            close(fds[1]);
        }
        return Err("cannot point stderr at the log pipe".to_string());
    }
    unsafe { close(fds[1]) };
    // SAFETY: both descriptors are owned by this function and not used anywhere else.
    let source = unsafe { File::from_raw_fd(fds[0]) };
    let stderr = unsafe { File::from_raw_fd(saved) };
    std::thread::Builder::new()
        .name("ryu-log".into())
        .spawn(move || copy_through(source, stderr, log))
        .map_err(|err| format!("cannot start the log thread: {err}"))?;
    Ok(())
}

/// Without `dup2` there is nothing to point at the log; stderr keeps everything.
#[cfg(not(unix))]
pub fn watch(_path: &Path) -> Result<(), String> {
    Err("keeping a log file needs Unix stderr redirection".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;

    #[test]
    fn the_log_lives_in_the_state_directory_or_under_home() {
        assert_eq!(
            dir(Some(OsStr::new("/state")), Some(OsStr::new("/home/ana"))),
            Some(PathBuf::from("/state/ryubound"))
        );
        assert_eq!(
            dir(None, Some(OsStr::new("/home/ana"))),
            Some(PathBuf::from("/home/ana/.local/state/ryubound")),
            "the default the user's log is read from"
        );
        assert_eq!(dir(Some(OsStr::new("")), Some(OsStr::new(""))), None);
        assert_eq!(dir(None, None), None);
    }

    #[test]
    fn the_copy_reaches_both_stderr_and_the_log() {
        let dir = TempDir::new("log-copy");
        let path = dir.file(FILE);
        let log = Log::open(&path, LIMIT).expect("log");
        let mut seen = Vec::new();
        copy_through(&b"reader: a panic\n"[..], &mut seen, log);
        assert_eq!(seen, b"reader: a panic\n", "stderr still gets every byte");
        assert_eq!(
            std::fs::read(&path).expect("the log"),
            b"reader: a panic\n",
            "and the file has it"
        );
    }

    #[test]
    fn a_log_past_its_limit_rotates_and_keeps_the_newest() {
        let dir = TempDir::new("log-rotate");
        let path = dir.file(FILE);
        {
            let mut log = Log::open(&path, 20).expect("log");
            log.write(b"0123456789");
            log.write(b"abcdefghij"); // exactly 20: still one file
            assert_eq!(std::fs::read(&path).expect("log").len(), 20);
            log.write(b"K"); // past the limit: the old twenty go aside
        }
        assert_eq!(std::fs::read(&path).expect("log"), b"K", "the new log");
        assert_eq!(
            std::fs::read(path.with_extension("log.1")).expect("the previous log"),
            b"0123456789abcdefghij"
        );
        // A log already over its limit at start is rotated before anything is written.
        let mut reopened = Log::open(&path, 1).expect("log");
        reopened.write(b"x");
        assert_eq!(std::fs::read(&path).expect("log"), b"x");
        assert_eq!(
            std::fs::read(path.with_extension("log.1")).expect("previous"),
            b"K"
        );
    }

    #[test]
    fn the_default_limit_is_a_megabyte() {
        assert_eq!(LIMIT, 1_048_576);
        assert_eq!(FILE, "ryubound.log");
    }
}
