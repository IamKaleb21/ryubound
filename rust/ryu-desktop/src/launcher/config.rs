//! The remembered form, stored in `~/.config/ryubound/config.toml`.
//!
//! The file is written as the TOML the egui launcher wrote (`toml::to_string_pretty` of this
//! struct: one `key = value` line per field, a `None` left out), so an existing config keeps
//! working and anything that reads TOML still reads this one. The encoder and decoder below are
//! deliberately tiny: five keys, strings and one boolean, parsed by hand because this crate does
//! not depend on a TOML library (the dialog plugin's GTK stack is the only UI dependency needed).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What the launcher remembers between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// The chosen ROM (any ROM; validity is checked when it is chosen and before Play).
    pub rom: Option<PathBuf>,
    /// The chosen `.sav`; `None` means "New game" (no save).
    pub sav: Option<PathBuf>,
    /// The player name sent to the relay.
    pub name: String,
    /// The room code both players type; old configs load with `boundless`.
    #[serde(default = "default_room")]
    pub room: String,
    /// `true` = Create room (this machine hosts the relay), `false` = Join.
    pub host: bool,
    /// The friend's address, as typed (kept verbatim; normalized before Play).
    pub join: String,
    /// Whether the shared world (friends shown as ghosts) is on for the session. Defaults to true;
    /// a config file from before this key loads with true, and a page form that omits the field
    /// deserializes with true.
    #[serde(default = "default_shared_world")]
    pub shared_world: bool,
}

fn default_shared_world() -> bool {
    true
}

fn default_room() -> String {
    crate::launcher::room::DEFAULT.to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            rom: None,
            sav: None,
            name: default_name(),
            room: default_room(),
            host: false,
            join: String::new(),
            shared_world: true,
        }
    }
}

/// The current user's name, or `Player` when `$USER`/`%USERNAME%` is missing.
#[must_use]
pub fn default_name() -> String {
    std::env::var("USER")
        .or_else(|_| {
            if cfg!(windows) {
                std::env::var("USERNAME")
            } else {
                Err(std::env::VarError::NotPresent)
            }
        })
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Player".to_string())
}

/// `$XDG_CONFIG_HOME`, else `%APPDATA%` on Windows, else `~/.config` when unset.
#[must_use]
pub fn config_home() -> PathBuf {
    crate::dirs::config_home(crate::dirs::Os::CURRENT, &crate::dirs::Env::process())
        .unwrap_or_else(|| home().join(".config"))
}

/// `$XDG_DATA_HOME`, else `%LOCALAPPDATA%` on Windows, else `~/.local/share` when unset.
#[must_use]
pub fn data_home() -> PathBuf {
    crate::dirs::data_home(crate::dirs::Os::CURRENT, &crate::dirs::Env::process())
        .unwrap_or_else(|| home().join(".local/share"))
}

/// `$XDG_CACHE_HOME`, else `%LOCALAPPDATA%` on Windows, else `~/.cache` when unset.
#[must_use]
pub fn cache_home() -> PathBuf {
    crate::dirs::cache_home(crate::dirs::Os::CURRENT, &crate::dirs::Env::process())
        .unwrap_or_else(|| home().join(".cache"))
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| {
            if cfg!(windows) {
                std::env::var_os("USERPROFILE")
            } else {
                None
            }
        })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Where session backups of the save go: `~/.local/share/ryubound/backups`.
#[must_use]
pub fn backup_dir() -> PathBuf {
    backup_dir_in(&data_home())
}

/// `backup_dir` for an explicit data home (testable without touching `$XDG_DATA_HOME`).
#[must_use]
pub fn backup_dir_in(data_home: &Path) -> PathBuf {
    data_home.join("ryubound").join("backups")
}

/// The trade journal: `$XDG_DATA_HOME/ryubound/trades.jsonl`.
#[must_use]
pub fn trades_file() -> PathBuf {
    trades_file_in(&data_home())
}

/// `trades_file` for an explicit data home (testable without touching `$XDG_DATA_HOME`).
#[must_use]
pub fn trades_file_in(data_home: &Path) -> PathBuf {
    data_home.join("ryubound").join("trades.jsonl")
}

/// Where the cached ghost-patched ROM images go: `$XDG_CACHE_HOME/ryubound/rom`.
#[must_use]
pub fn rom_cache_dir() -> PathBuf {
    rom_cache_dir_in(&cache_home())
}

/// `rom_cache_dir` for an explicit cache home (testable without touching `$XDG_CACHE_HOME`).
#[must_use]
pub fn rom_cache_dir_in(cache_home: &Path) -> PathBuf {
    cache_home.join("ryubound").join("rom")
}

/// The config file inside an explicit config home: `$XDG_CONFIG_HOME/ryubound/config.toml`.
#[must_use]
pub fn config_file(config_home: &Path) -> PathBuf {
    config_home.join("ryubound").join("config.toml")
}

/// The old config file inside an explicit config home: `$XDG_CONFIG_HOME/ryu/config.toml`.
#[must_use]
pub fn legacy_config_file(config_home: &Path) -> PathBuf {
    config_home.join("ryu").join("config.toml")
}

/// Load the form, copying the old `ryu/config.toml` into `path` on the first start.
///
/// Once `path` exists it is the only config read: later edits to the old file are ignored. The old
/// file is never modified or removed.
#[must_use]
pub fn load_migrating(path: &Path, legacy: &Path) -> Config {
    if path.is_file() {
        return Config::load_from(path);
    }
    if legacy.is_file() {
        if let Some(parent) = path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            eprintln!("config: cannot create {}: {err}", parent.display());
            return Config::load_from(legacy);
        }
        if let Err(err) = std::fs::copy(legacy, path) {
            eprintln!(
                "config: cannot copy {} to {}: {err}",
                legacy.display(),
                path.display()
            );
            return Config::load_from(legacy);
        }
        eprintln!(
            "config: copied {} to {}",
            legacy.display(),
            path.display()
        );
        return Config::load_from(path);
    }
    Config::default()
}

impl Config {
    /// `~/.config/ryubound/config.toml` (or under `$XDG_CONFIG_HOME`).
    #[must_use]
    pub fn path() -> PathBuf {
        config_file(&config_home())
    }

    /// The old `~/.config/ryu/config.toml` (or under `$XDG_CONFIG_HOME`), read once on migration.
    #[must_use]
    pub fn legacy_path() -> PathBuf {
        legacy_config_file(&config_home())
    }

    /// Load the remembered form; a missing or unreadable file gives the defaults. A first start
    /// with no Ryubound config copies `~/.config/ryu/config.toml` if it exists.
    #[must_use]
    pub fn load() -> Config {
        load_migrating(&Config::path(), &Config::legacy_path())
    }

    #[must_use]
    pub fn load_from(path: &Path) -> Config {
        std::fs::read_to_string(path)
            .ok()
            .map(|text| Config::from_toml(&text))
            .unwrap_or_default()
    }

    /// Save the form, creating `~/.config/ryubound` when needed.
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Config::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("Cannot create {}: {err}", parent.display()))?;
        }
        std::fs::write(path, self.to_toml())
            .map_err(|err| format!("Cannot write {}: {err}", path.display()))
    }

    /// The form as TOML text, in the shape the egui launcher wrote it.
    #[must_use]
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        if let Some(rom) = &self.rom {
            push_str(&mut out, "rom", &rom.to_string_lossy());
        }
        if let Some(sav) = &self.sav {
            push_str(&mut out, "sav", &sav.to_string_lossy());
        }
        push_str(&mut out, "name", &self.name);
        // The default ("boundless") stays out so old files keep their shape.
        if self.room != crate::launcher::room::DEFAULT {
            push_str(&mut out, "room", &self.room);
        }
        out.push_str("host = ");
        out.push_str(if self.host { "true\n" } else { "false\n" });
        push_str(&mut out, "join", &self.join);
        // true is the default: leaving it out keeps the file in the shape older versions wrote.
        if !self.shared_world {
            out.push_str("shared_world = false\n");
        }
        out
    }

    /// The form read back from TOML; anything missing or unreadable keeps its default.
    #[must_use]
    pub fn from_toml(text: &str) -> Config {
        let mut config = Config::default();
        // Anything under a `[table]` header belongs to that table and is not this form.
        let mut in_table = false;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                in_table = true;
                continue;
            }
            if in_table {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim_start();
            match key.trim() {
                "rom" => {
                    if let Some(path) = parse_string(value) {
                        config.rom = Some(PathBuf::from(path));
                    }
                }
                "sav" => {
                    if let Some(path) = parse_string(value) {
                        config.sav = Some(PathBuf::from(path));
                    }
                }
                "name" => {
                    if let Some(name) = parse_string(value) {
                        config.name = name;
                    }
                }
                "room" => {
                    if let Some(room) = parse_string(value) {
                        config.room = room;
                    }
                }
                "join" => {
                    if let Some(join) = parse_string(value) {
                        config.join = join;
                    }
                }
                "host" => {
                    config.host = match value.split('#').next().unwrap_or_default().trim() {
                        "true" => true,
                        "false" => false,
                        _ => config.host,
                    };
                }
                "shared_world" => {
                    config.shared_world = match value.split('#').next().unwrap_or_default().trim() {
                        "true" => true,
                        "false" => false,
                        _ => config.shared_world,
                    };
                }
                _ => {}
            }
        }
        config
    }
}

/// One `key = "value"` line.
fn push_str(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(" = \"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            control if (control as u32) < 0x20 || control as u32 == 0x7F => {
                out.push_str(&format!("\\u{:04X}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push_str("\"\n");
}

/// A TOML string (`"basic"` or `'literal'`) at the start of `value`, with anything after it
/// treated as a trailing comment. `None` when `value` does not start with a string at all.
fn parse_string(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let quote = *bytes.first()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut out = String::new();
    let mut chars = value[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' if quote == b'"' => return rest_is_comment(chars.as_str()).then_some(out),
            '\'' if quote == b'\'' => return rest_is_comment(chars.as_str()).then_some(out),
            '\\' if quote == b'"' => out.push(escape(&mut chars)?),
            other => out.push(other),
        }
    }
    // No closing quote: not a string we can trust.
    None
}

/// What follows a closing quote can only be a comment.
fn rest_is_comment(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

/// One escape sequence of a TOML basic string.
fn escape(chars: &mut std::str::Chars<'_>) -> Option<char> {
    let c = chars.next()?;
    Some(match c {
        '\\' => '\\',
        '"' => '"',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\u{08}',
        'f' => '\u{0C}',
        'u' => hex_char(chars, 4)?,
        'U' => hex_char(chars, 8)?,
        _ => return None,
    })
}

/// A `\u`-style escape's digits, `digits` of them.
fn hex_char(chars: &mut std::str::Chars<'_>, digits: usize) -> Option<char> {
    let mut code: u32 = 0;
    for _ in 0..digits {
        code = code
            .checked_mul(16)?
            .checked_add(chars.next()?.to_digit(16)?)?;
    }
    char::from_u32(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;

    fn sample() -> Config {
        Config {
            rom: Some(PathBuf::from("/games/boundless.nds")),
            sav: Some(PathBuf::from("/games/boundless.sav")),
            name: "Ash".to_string(),
            room: crate::launcher::room::DEFAULT.to_string(),
            host: true,
            join: "192.168.1.5:7878".to_string(),
            shared_world: true,
        }
    }

    #[test]
    fn a_saved_form_loads_back_unchanged() {
        let dir = TempDir::new("config-roundtrip");
        let path = dir.file("ryubound/config.toml");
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
            PathBuf::from("/xdg/config/ryubound/config.toml")
        );
        assert_eq!(
            backup_dir_in(Path::new("/xdg/data")),
            PathBuf::from("/xdg/data/ryubound/backups")
        );
        assert_eq!(
            trades_file_in(Path::new("/xdg/data")),
            PathBuf::from("/xdg/data/ryubound/trades.jsonl")
        );
        assert_eq!(
            legacy_config_file(Path::new("/xdg/config")),
            PathBuf::from("/xdg/config/ryu/config.toml")
        );
        assert_eq!(
            rom_cache_dir_in(Path::new("/xdg/cache")),
            PathBuf::from("/xdg/cache/ryubound/rom")
        );
    }

    #[test]
    fn a_page_form_without_shared_world_deserializes_as_on() {
        let form: Config = serde_json::from_str(
            r#"{"rom":"/games/g.nds","sav":null,"name":"Ash","host":true,"join":""}"#,
        )
        .expect("a form without shared_world must deserialize");
        assert!(form.shared_world, "missing shared_world means on");
        assert_eq!(form.name, "Ash");
        let off: Config = serde_json::from_str(
            r#"{"rom":null,"sav":null,"name":"Ash","host":false,"join":"","shared_world":false}"#,
        )
        .expect("explicit false");
        assert!(!off.shared_world);
    }

    #[test]
    fn the_shared_world_switch_is_backwards_compatible() {
        // An older config file has no shared_world key: it means on.
        assert!(Config::from_toml(EGUI_A_SAMPLE).shared_world);
        assert!(Config::default().shared_world);
        // Off is remembered, and on (the default) keeps the older file shape.
        let mut off = sample();
        off.shared_world = false;
        let text = off.to_toml();
        assert!(text.contains("shared_world = false"), "{text}");
        assert!(!Config::from_toml(&text).shared_world);
        assert_eq!(
            sample().to_toml(),
            EGUI_A_SAMPLE,
            "the default stays out of the file"
        );
        assert!(
            Config::from_toml("name = \"Ash\"\nshared_world = \"yes\"\n").shared_world,
            "a wrong type falls back to the default"
        );
    }

    #[test]
    fn an_old_config_without_a_room_loads_with_the_default_room() {
        let config = Config::from_toml(EGUI_A_SAMPLE);
        assert_eq!(config.room, "boundless");
        assert_eq!(Config::default().room, "boundless");
        assert!(
            !Config::default().to_toml().contains("room"),
            "the default stays out of the file"
        );
    }

    #[test]
    fn a_custom_room_round_trips_and_is_persisted() {
        let mut config = sample();
        config.room = "K7Q2M9X4RT8P".to_string();
        let text = config.to_toml();
        assert!(text.contains("room = \"K7Q2M9X4RT8P\""), "{text}");
        assert_eq!(Config::from_toml(&text), config);
    }

    #[test]
    fn a_page_form_without_a_room_deserializes_with_the_default_room() {
        let form: Config = serde_json::from_str(
            r#"{"rom":null,"sav":null,"name":"Ash","host":true,"join":""}"#,
        )
        .expect("a form without room must deserialize");
        assert_eq!(form.room, "boundless");
        let custom: Config = serde_json::from_str(
            r#"{"rom":null,"sav":null,"name":"Ash","room":"K7Q2M9X4RT8P","host":true,"join":""}"#,
        )
        .expect("explicit room");
        assert_eq!(custom.room, "K7Q2M9X4RT8P");
    }

    #[test]
    fn the_first_start_copies_the_legacy_config() {
        let dir = TempDir::new("config-migrate");
        let new = config_file(&dir.file("config"));
        let legacy = legacy_config_file(&dir.file("config"));
        sample().save_to(&legacy).expect("save legacy");

        let loaded = load_migrating(&new, &legacy);

        assert_eq!(loaded, sample());
        assert!(new.is_file(), "the config was copied to the new place");
        assert_eq!(
            std::fs::read_to_string(&new).expect("new"),
            std::fs::read_to_string(&legacy).expect("legacy")
        );
    }

    #[test]
    fn once_migrated_the_legacy_file_is_ignored() {
        let dir = TempDir::new("config-migrated-once");
        let new = config_file(&dir.file("config"));
        let legacy = legacy_config_file(&dir.file("config"));
        sample().save_to(&legacy).expect("save legacy");
        let _ = load_migrating(&new, &legacy);
        let mut changed = sample();
        changed.name = "Gary".to_string();
        changed.save_to(&legacy).expect("change legacy");

        let loaded = load_migrating(&new, &legacy);

        assert_eq!(loaded, sample(), "the migrated copy wins from then on");
    }

    #[test]
    fn a_ryubound_config_wins_over_the_legacy_one() {
        let dir = TempDir::new("config-both");
        let new = config_file(&dir.file("config"));
        let legacy = legacy_config_file(&dir.file("config"));
        sample().save_to(&legacy).expect("save legacy");
        let mut mine = sample();
        mine.name = "May".to_string();
        mine.save_to(&new).expect("save new");

        let loaded = load_migrating(&new, &legacy);

        assert_eq!(loaded.name, "May");
        assert_eq!(
            Config::load_from(&legacy).name,
            "Ash",
            "the legacy file is never rewritten"
        );
    }

    #[test]
    fn without_either_file_the_defaults_are_used_and_nothing_is_written() {
        let dir = TempDir::new("config-none");
        let new = config_file(&dir.file("config"));
        let legacy = legacy_config_file(&dir.file("config"));

        let loaded = load_migrating(&new, &legacy);

        assert_eq!(loaded, Config::default());
        assert!(!new.exists(), "no empty config is created");
        assert!(!legacy.exists());
    }

    /// The bytes `toml::to_string_pretty` writes for `sample()`; pinning them keeps the new
    /// writer interchangeable with the egui launcher's file.
    const EGUI_A_SAMPLE: &str = "rom = \"/games/boundless.nds\"\nsav = \"/games/boundless.sav\"\nname = \"Ash\"\nhost = true\njoin = \"192.168.1.5:7878\"\n";

    #[test]
    fn the_text_is_one_key_per_line_in_the_egui_launchers_shape() {
        assert_eq!(sample().to_toml(), EGUI_A_SAMPLE);
    }

    #[test]
    fn the_egui_launchers_file_loads() {
        assert_eq!(Config::from_toml(EGUI_A_SAMPLE), sample());
    }

    #[test]
    fn a_new_game_leaves_the_save_key_out() {
        let mut config = sample();
        config.sav = None;
        config.rom = None;
        let text = config.to_toml();
        assert!(!text.contains("sav"), "{text}");
        assert!(!text.contains("rom"), "{text}");
        assert_eq!(
            Config::from_toml(&text),
            config,
            "and comes back as new game"
        );
    }

    #[test]
    fn quotes_and_backslashes_survive_a_round_trip() {
        let mut config = sample();
        config.rom = Some(PathBuf::from("/games/weird \"name\" \\ here.nds"));
        config.name = "Ash \"Red\" \\ Ketchum".to_string();
        assert_eq!(Config::from_toml(&config.to_toml()), config);
    }

    #[test]
    fn comments_blank_lines_and_unknown_keys_are_ignored() {
        let text = "# the remembered form\n\nname = \"Misty\"\nfavourite = \"water\"\nhost = false # not hosting\n";
        let config = Config::from_toml(text);
        assert_eq!(config.name, "Misty");
        assert!(!config.host);
        assert_eq!(config.rom, None);
    }

    #[test]
    fn a_table_section_does_not_reach_the_form() {
        let text = "name = \"Brock\"\n[legacy]\nname = \"ignored\"\nrom = \"/gone.nds\"\n";
        let config = Config::from_toml(text);
        assert_eq!(config.name, "Brock");
        assert_eq!(config.rom, None);
    }

    #[test]
    fn a_value_of_the_wrong_type_falls_back_to_the_default() {
        let text = "rom = 42\nsav = nope\nname = 7\nhost = \"yes\"\n";
        let config = Config::from_toml(text);
        assert_eq!(config.rom, None);
        assert_eq!(config.sav, None);
        assert_eq!(config.name, default_name());
        assert!(!config.host);
    }

    #[test]
    fn a_literal_string_is_read_too() {
        let config = Config::from_toml("rom = '/games/literal.nds'\n");
        assert_eq!(config.rom, Some(PathBuf::from("/games/literal.nds")));
    }
}
