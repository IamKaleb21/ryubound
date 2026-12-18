//! Platform directories.
//!
//! `XDG_*` overrides win on every platform (the tests and the harness set them). Without them a
//! Windows build uses the conventional `%APPDATA%` and `%LOCALAPPDATA%` folders, and every other
//! build keeps the XDG fallbacks under `HOME`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The operating system family that selects directory conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Unix,
    Windows,
}

impl Os {
    /// The operating system family this build targets.
    pub const CURRENT: Os = if cfg!(windows) { Os::Windows } else { Os::Unix };
}

/// The environment values the directory rules read.
#[derive(Debug, Default, Clone)]
pub struct Env {
    pub xdg_config_home: Option<OsString>,
    pub xdg_data_home: Option<OsString>,
    pub xdg_cache_home: Option<OsString>,
    pub xdg_state_home: Option<OsString>,
    pub home: Option<OsString>,
    pub userprofile: Option<OsString>,
    pub appdata: Option<OsString>,
    pub localappdata: Option<OsString>,
}

impl Env {
    /// Read the current process's environment.
    #[must_use]
    pub fn process() -> Env {
        Env {
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            xdg_data_home: std::env::var_os("XDG_DATA_HOME"),
            xdg_cache_home: std::env::var_os("XDG_CACHE_HOME"),
            xdg_state_home: std::env::var_os("XDG_STATE_HOME"),
            home: std::env::var_os("HOME"),
            userprofile: std::env::var_os("USERPROFILE"),
            appdata: std::env::var_os("APPDATA"),
            localappdata: std::env::var_os("LOCALAPPDATA"),
        }
    }
}

/// Whether `value` is a non-empty path that is absolute for `os`.
fn is_absolute_for(os: Os, value: &OsString) -> bool {
    if value.is_empty() {
        return false;
    }
    let Some(text) = value.to_str() else {
        // Non-UTF-8 values are only meaningful on Unix; let the host decide.
        return Path::new(value).is_absolute();
    };
    match os {
        Os::Unix => text.starts_with('/'),
        Os::Windows => {
            let bytes = text.as_bytes();
            (bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/'))
                || text.starts_with("\\\\")
                || text.starts_with("//")
        }
    }
}

fn xdg(value: Option<&OsString>, os: Os) -> Option<PathBuf> {
    let value = value?;
    is_absolute_for(os, value).then(|| PathBuf::from(value))
}

fn non_empty(value: Option<&OsString>) -> Option<&Path> {
    let value = value?;
    (!value.is_empty()).then(|| Path::new(value))
}

fn home(os: Os, env: &Env) -> Option<&Path> {
    match os {
        Os::Unix => non_empty(env.home.as_ref()),
        Os::Windows => {
            non_empty(env.userprofile.as_ref()).or_else(|| non_empty(env.home.as_ref()))
        }
    }
}

/// `%LOCALAPPDATA%`, else the user profile's `AppData\Local`, on Windows.
fn local_app_data(env: &Env) -> Option<PathBuf> {
    non_empty(env.localappdata.as_ref())
        .map(Path::to_path_buf)
        .or_else(|| {
            home(Os::Windows, env).map(|home| home.join("AppData").join("Local"))
        })
}

/// `$XDG_CONFIG_HOME`, else `%APPDATA%` on Windows, else `~/.config`.
#[must_use]
pub fn config_home(os: Os, env: &Env) -> Option<PathBuf> {
    if let Some(dir) = xdg(env.xdg_config_home.as_ref(), os) {
        return Some(dir);
    }
    match os {
        Os::Unix => home(Os::Unix, env).map(|home| home.join(".config")),
        Os::Windows => non_empty(env.appdata.as_ref())
            .map(Path::to_path_buf)
            .or_else(|| {
                home(Os::Windows, env).map(|home| home.join("AppData").join("Roaming"))
            }),
    }
}

/// `$XDG_DATA_HOME`, else `%LOCALAPPDATA%` on Windows, else `~/.local/share`.
#[must_use]
pub fn data_home(os: Os, env: &Env) -> Option<PathBuf> {
    if let Some(dir) = xdg(env.xdg_data_home.as_ref(), os) {
        return Some(dir);
    }
    match os {
        Os::Unix => home(Os::Unix, env).map(|home| home.join(".local/share")),
        Os::Windows => local_app_data(env),
    }
}

/// `$XDG_CACHE_HOME`, else `%LOCALAPPDATA%` on Windows, else `~/.cache`.
#[must_use]
pub fn cache_home(os: Os, env: &Env) -> Option<PathBuf> {
    if let Some(dir) = xdg(env.xdg_cache_home.as_ref(), os) {
        return Some(dir);
    }
    match os {
        Os::Unix => home(Os::Unix, env).map(|home| home.join(".cache")),
        Os::Windows => local_app_data(env),
    }
}

/// `$XDG_STATE_HOME`, else `%LOCALAPPDATA%` on Windows, else `~/.local/state`.
#[must_use]
pub fn state_home(os: Os, env: &Env) -> Option<PathBuf> {
    if let Some(dir) = xdg(env.xdg_state_home.as_ref(), os) {
        return Some(dir);
    }
    match os {
        Os::Unix => home(Os::Unix, env).map(|home| home.join(".local/state")),
        Os::Windows => local_app_data(env),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows_env() -> Env {
        Env {
            appdata: Some(r"C:\Users\ana\AppData\Roaming".into()),
            localappdata: Some(r"C:\Users\ana\AppData\Local".into()),
            userprofile: Some(r"C:\Users\ana".into()),
            home: Some("/home/ana".into()),
            ..Env::default()
        }
    }

    #[test]
    fn windows_uses_appdata_for_config_and_localappdata_for_data_state_cache() {
        let env = windows_env();
        let roaming = PathBuf::from(r"C:\Users\ana\AppData\Roaming");
        let local = PathBuf::from(r"C:\Users\ana\AppData\Local");
        assert_eq!(config_home(Os::Windows, &env), Some(roaming));
        assert_eq!(data_home(Os::Windows, &env), Some(local.clone()));
        assert_eq!(cache_home(Os::Windows, &env), Some(local.clone()));
        assert_eq!(state_home(Os::Windows, &env), Some(local));
    }

    #[test]
    fn unix_uses_the_xdg_fallbacks_under_home() {
        let env = Env {
            home: Some("/home/ana".into()),
            ..Env::default()
        };
        let home = PathBuf::from("/home/ana");
        assert_eq!(config_home(Os::Unix, &env), Some(home.join(".config")));
        assert_eq!(
            data_home(Os::Unix, &env),
            Some(home.join(".local/share"))
        );
        assert_eq!(cache_home(Os::Unix, &env), Some(home.join(".cache")));
        assert_eq!(
            state_home(Os::Unix, &env),
            Some(home.join(".local/state"))
        );
    }

    #[test]
    fn xdg_overrides_win_on_every_platform() {
        let mut env = Env {
            xdg_config_home: Some("/xdg/config".into()),
            xdg_data_home: Some("/xdg/data".into()),
            xdg_cache_home: Some("/xdg/cache".into()),
            xdg_state_home: Some("/xdg/state".into()),
            home: Some("/home/ana".into()),
            ..Env::default()
        };
        assert_eq!(config_home(Os::Unix, &env), Some("/xdg/config".into()));
        assert_eq!(data_home(Os::Unix, &env), Some("/xdg/data".into()));
        assert_eq!(cache_home(Os::Unix, &env), Some("/xdg/cache".into()));
        assert_eq!(state_home(Os::Unix, &env), Some("/xdg/state".into()));

        env.xdg_config_home = Some(r"D:\xdg\config".into());
        env.xdg_data_home = Some(r"D:\xdg\data".into());
        env.xdg_cache_home = Some(r"D:\xdg\cache".into());
        env.xdg_state_home = Some(r"D:\xdg\state".into());
        assert_eq!(
            config_home(Os::Windows, &env),
            Some(PathBuf::from(r"D:\xdg\config"))
        );
        assert_eq!(
            data_home(Os::Windows, &env),
            Some(PathBuf::from(r"D:\xdg\data"))
        );
        assert_eq!(
            cache_home(Os::Windows, &env),
            Some(PathBuf::from(r"D:\xdg\cache"))
        );
        assert_eq!(
            state_home(Os::Windows, &env),
            Some(PathBuf::from(r"D:\xdg\state"))
        );
    }

    #[test]
    fn a_relative_xdg_value_is_ignored_like_before() {
        let env = Env {
            xdg_config_home: Some("relative/config".into()),
            home: Some("/home/ana".into()),
            ..Env::default()
        };
        assert_eq!(
            config_home(Os::Unix, &env),
            Some(PathBuf::from("/home/ana").join(".config"))
        );
        let env = Env {
            xdg_config_home: Some("relative/config".into()),
            appdata: Some(r"C:\Users\ana\AppData\Roaming".into()),
            ..Env::default()
        };
        assert_eq!(
            config_home(Os::Windows, &env),
            Some(PathBuf::from(r"C:\Users\ana\AppData\Roaming"))
        );
    }

    #[test]
    fn windows_derives_the_locations_from_the_profile_when_appdata_is_missing() {
        let env = Env {
            userprofile: Some(r"C:\Users\ana".into()),
            ..Env::default()
        };
        let profile = PathBuf::from(r"C:\Users\ana");
        assert_eq!(
            config_home(Os::Windows, &env),
            Some(profile.join("AppData").join("Roaming"))
        );
        let local = profile.join("AppData").join("Local");
        assert_eq!(data_home(Os::Windows, &env), Some(local.clone()));
        assert_eq!(cache_home(Os::Windows, &env), Some(local.clone()));
        assert_eq!(state_home(Os::Windows, &env), Some(local));
    }
}
