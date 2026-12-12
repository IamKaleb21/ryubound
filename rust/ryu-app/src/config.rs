//! The remembered form, stored in `~/.config/ryu/config.toml`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What the launcher remembers between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The chosen ROM (any ROM; validity is checked when it is chosen and before Play).
    pub rom: Option<PathBuf>,
    /// The chosen `.sav`; `None` means "New game" (no save).
    pub sav: Option<PathBuf>,
    /// The player name sent to the relay.
    pub name: String,
    /// `true` = Create room (this machine hosts the relay), `false` = Join.
    pub host: bool,
    /// The friend's address, as typed (kept verbatim; normalized before Play).
    pub join: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            rom: None,
            sav: None,
            name: default_name(),
            host: false,
            join: String::new(),
        }
    }
}

/// The current user's name, or `Player` when `$USER` is missing.
pub fn default_name() -> String {
    std::env::var("USER")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Player".to_string())
}

/// `$XDG_CONFIG_HOME`, or `~/.config` when unset.
pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
}

/// `$XDG_DATA_HOME`, or `~/.local/share` when unset.
pub fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(".local/share"))
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Where session backups of the save go: `~/.local/share/ryu/backups`.
pub fn backup_dir() -> PathBuf {
    backup_dir_in(&data_home())
}

/// `backup_dir` for an explicit data home (testable without touching `$XDG_DATA_HOME`).
pub fn backup_dir_in(data_home: &Path) -> PathBuf {
    data_home.join("ryu").join("backups")
}

/// The config file inside an explicit config home.
pub fn config_file(config_home: &Path) -> PathBuf {
    config_home.join("ryu").join("config.toml")
}

impl Config {
    /// `~/.config/ryu/config.toml` (or under `$XDG_CONFIG_HOME`).
    pub fn path() -> PathBuf {
        config_file(&config_home())
    }

    /// Load the remembered form; a missing or unreadable file gives the defaults.
    pub fn load() -> Config {
        Config::load_from(&Config::path())
    }

    pub fn load_from(path: &Path) -> Config {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Save the form, creating `~/.config/ryu` when needed.
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Config::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("Cannot create {}: {err}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self)
            .map_err(|err| format!("Cannot write the config: {err}"))?;
        std::fs::write(path, text)
            .map_err(|err| format!("Cannot write {}: {err}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::TempDir;

    fn sample() -> Config {
        Config {
            rom: Some(PathBuf::from("/games/boundless.nds")),
            sav: Some(PathBuf::from("/games/boundless.sav")),
            name: "Ash".to_string(),
            host: true,
            join: "192.168.1.5:7878".to_string(),
        }
    }

    #[test]
    fn a_saved_form_loads_back_unchanged() {
        let dir = TempDir::new("config-roundtrip");
        let path = dir.file("ryu/config.toml");
        sample().save_to(&path).expect("save");
        assert!(path.exists());
        assert_eq!(Config::load_from(&path), sample());
    }

    #[test]
    fn saving_creates_the_parent_directory() {
        let dir = TempDir::new("config-parent");
        let path = dir.file("nested/deeper/config.toml");
        sample().save_to(&path).expect("save");
        assert!(path.exists());
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = TempDir::new("config-missing");
        let config = Config::load_from(&dir.file("config.toml"));
        assert_eq!(config, Config::default());
        assert!(!config.name.trim().is_empty());
    }

    #[test]
    fn a_save_without_a_file_is_kept_as_new_game() {
        let dir = TempDir::new("config-new-game");
        let path = dir.file("config.toml");
        let mut config = sample();
        config.sav = None;
        config.save_to(&path).expect("save");
        assert_eq!(Config::load_from(&path).sav, None);
    }

    #[test]
    fn a_broken_file_gives_the_defaults_instead_of_panicking() {
        let dir = TempDir::new("config-broken");
        let path = dir.file("config.toml");
        std::fs::write(&path, "this is not toml = [").expect("write");
        assert_eq!(Config::load_from(&path), Config::default());
    }

    #[test]
    fn the_paths_follow_the_xdg_directories() {
        assert_eq!(
            config_file(Path::new("/xdg/config")),
            PathBuf::from("/xdg/config/ryu/config.toml")
        );
        assert_eq!(
            backup_dir_in(Path::new("/xdg/data")),
            PathBuf::from("/xdg/data/ryu/backups")
        );
    }
}
