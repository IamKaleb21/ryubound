//! Everything the app prints to stderr also goes to a small file, so a problem seen in the installed
//! app can be read afterwards.
//!
//! Started from the app menu, Ryubound's stderr goes nowhere: a panic in a thread, a reader that stops or
//! a sound clock that cannot keep up disappear with the terminal that is not there. This module tees
//! stderr into the state directory's `ryubound/ryubound.log`
//! (`$XDG_STATE_HOME/ryubound/ryubound.log` or `~/.local/state/ryubound/ryubound.log` on Unix,
//! `%LOCALAPPDATA%\ryubound\ryubound.log` on Windows) and keeps the newest megabyte, leaving the
//! previous one beside it as `ryubound.log.1`. stderr still receives every byte when one exists.
//!
//! The redirection is a pipe and `dup2` on Unix and a pipe plus `SetStdHandle` on Windows. The log is
//! a diagnostic aid, never a reason to refuse to start: [`install`] returns an error the caller
//! prints and ignores.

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
    let state_dir = match crate::dirs::Os::CURRENT {
        crate::dirs::Os::Unix => dir(
            std::env::var_os("XDG_STATE_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        ),
        crate::dirs::Os::Windows => {
            crate::dirs::state_home(
                crate::dirs::Os::Windows,
                &crate::dirs::Env::process(),
            )
            .map(|home| home.join("ryubound"))
        }
    };
    state_dir.map(|dir| dir.join(FILE))
}

/// Start teeing stderr into the log file and return its path.
pub fn install() -> Result<PathBuf, String> {
    let path = path_from_env()
        .ok_or("no XDG_STATE_HOME, LOCALAPPDATA or HOME to write the log")?;
    watch(&path)?;
    Ok(path)
}

/// One log file that rotates to `<name>.1` once it holds [`LIMIT`] bytes.
#[derive(Debug)]
pub struct Log {
    file: Option<File>,
    path: PathBuf,
    size: u64,
    limit: u64,
}

impl Log {
    /// Open (or create) the log at `path`, rotating one that is already at its limit.
    pub fn open(path: &Path, limit: u64) -> Result<Log, String> {
        let limit = limit.max(1);
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        if size >= limit {
            rotate_file(path).map_err(|err| format!("cannot rotate {}: {err}", path.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
        Ok(Log {
            file: Some(file),
            path: path.to_path_buf(),
            size: if size >= limit { 0 } else { size },
            limit,
        })
    }

    /// Append bytes, rotating first when they would carry the file past its limit.
    pub fn write(&mut self, bytes: &[u8]) {
        if self.size > 0 && self.size.saturating_add(bytes.len() as u64) > self.limit {
            // A log that cannot rotate is still better than no log: keep writing to it.
            let _ = self.rotate();
        }
        if let Some(file) = self.file.as_mut()
            && file.write_all(bytes).is_ok()
        {
            self.size = self.size.saturating_add(bytes.len() as u64);
        }
    }

    /// Move the log aside as `<name>.1` and start a new one.
    fn rotate(&mut self) -> std::io::Result<()> {
        // Close the current file first: Windows cannot rename a file that is still open.
        self.file = None;
        let moved = rotate_file(&self.path);
        let reopened = match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            Ok(file) => {
                self.file = Some(file);
                Ok(())
            }
            Err(err) => Err(err),
        };
        if moved.is_ok() {
            self.size = 0;
        }
        moved.and(reopened)
    }
}

/// Move `path` aside as `<name>.1`, replacing the previous run's tail.
fn rotate_file(path: &Path) -> std::io::Result<()> {
    let previous = path.with_extension("log.1");
    // The previous run's tail is what it is: replace it.
    let _ = std::fs::remove_file(&previous);
    std::fs::rename(path, &previous)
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

/// Point the Windows standard error handle at a pipe and copy everything written there to the
/// original stderr (when there is a console) and the log file.
#[cfg(windows)]
pub fn watch(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::io::{FromRawHandle, RawHandle};

    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4; // (DWORD)-12
    const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;

    unsafe extern "system" {
        fn GetStdHandle(std_handle: u32) -> RawHandle;
        fn SetStdHandle(std_handle: u32, handle: RawHandle) -> i32;
        fn GetCurrentProcess() -> RawHandle;
        fn DuplicateHandle(
            source_process: RawHandle,
            source: RawHandle,
            target_process: RawHandle,
            target: *mut RawHandle,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
        fn CreatePipe(
            read: *mut RawHandle,
            write: *mut RawHandle,
            attributes: *mut c_void,
            size: u32,
        ) -> i32;
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let log = Log::open(path, LIMIT)?;
    let mut read: RawHandle = std::ptr::null_mut();
    let mut write: RawHandle = std::ptr::null_mut();
    // SAFETY: both handles are owned here; a null SECURITY_ATTRIBUTES makes them non-inheritable.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null_mut(), 0) } == 0 {
        return Err(format!(
            "cannot open the log pipe: {}",
            std::io::Error::last_os_error()
        ));
    }
    let original = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    let mut saved: RawHandle = std::ptr::null_mut();
    // SAFETY: duplicate the process's stderr handle so the tee still reaches a real console when
    // there is one; a GUI launch has no console, so fall back to the NUL device.
    let saved_valid = !original.is_null()
        && original as isize != INVALID_HANDLE_VALUE
        && unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                original,
                GetCurrentProcess(),
                &mut saved,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        } != 0;
    let stderr: File = if saved_valid {
        // SAFETY: `saved` is a new owned handle returned by DuplicateHandle.
        unsafe { File::from_raw_handle(saved) }
    } else {
        match OpenOptions::new().write(true).open("NUL") {
            Ok(file) => file,
            Err(err) => {
                // Close both pipe ends before giving up.
                drop(unsafe { File::from_raw_handle(read) });
                drop(unsafe { File::from_raw_handle(write) });
                return Err(format!("cannot open NUL for stderr: {err}"));
            }
        }
    };
    // SAFETY: `read` is owned by this function and handed to the File.
    let source = unsafe { File::from_raw_handle(read) };
    if let Err(err) = std::thread::Builder::new()
        .name("ryu-log".into())
        .spawn(move || copy_through(source, stderr, log))
    {
        // The closure (and with it the read end) was dropped; close the write end too.
        drop(unsafe { File::from_raw_handle(write) });
        return Err(format!("cannot start the log thread: {err}"));
    }
    // SAFETY: point the process's stderr handle at the pipe's write end; the handle is owned by
    // the process, not by a File here.
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, write) } == 0 {
        drop(unsafe { File::from_raw_handle(write) });
        return Err(format!(
            "cannot point stderr at the log pipe: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// Without a stderr redirection there is nothing to point at the log; stderr keeps everything.
#[cfg(not(any(unix, windows)))]
pub fn watch(_path: &Path) -> Result<(), String> {
    Err("keeping a log file needs a stderr redirection on this platform".to_string())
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
