//! What "Play" does, decided without a window: pure, so the choices are testable.

use std::path::{Path, PathBuf};

use super::addr;
use super::config::Config;
use super::rom;

/// Everything `emu::headless::run` (and the windowed session) needs, decided from the form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Play {
    pub core: PathBuf,
    pub rom: PathBuf,
    pub sav: Option<PathBuf>,
    pub name: String,
    /// The relay this session talks to (always `Some`: hosting uses `127.0.0.1`).
    pub relay_url: String,
    /// `true` when this machine also hosts the relay.
    pub host: bool,
    pub backup_dir: PathBuf,
    /// Whether the shared world (friends shown as ghosts) starts on for this session.
    pub shared_world: bool,
}

/// The relay URL this machine talks to when it hosts, for the port the relay actually bound.
///
/// The relay is bound before the session starts, so a busy port can move the number; the page
/// and the player both use this one form.
#[must_use]
pub fn host_relay_url(port: u16) -> String {
    format!("ws://127.0.0.1:{port}/ws")
}

/// Validate the form and turn it into a [`Play`].
pub fn plan(cfg: &Config, core: &Path, backup_dir: &Path) -> Result<Play, String> {
    let rom_path = cfg
        .rom
        .clone()
        .ok_or_else(|| "Choose a ROM first.".to_string())?;
    rom::check(&rom_path)?;

    let name = cfg.name.trim().to_string();
    if name.is_empty() {
        return Err("Enter your name.".to_string());
    }

    let sav = match &cfg.sav {
        Some(sav) => {
            if !sav.is_file() {
                return Err(format!("The save file does not exist: {}", sav.display()));
            }
            Some(sav.clone())
        }
        None => None,
    };

    let relay_url = if cfg.host {
        host_relay_url(addr::DEFAULT_PORT)
    } else {
        addr::parse(&cfg.join)?.url
    };

    Ok(Play {
        core: core.to_path_buf(),
        rom: rom_path,
        sav,
        name,
        relay_url,
        host: cfg.host,
        backup_dir: backup_dir.to_path_buf(),
        shared_world: cfg.shared_world,
    })
}

/// The Teams page for the current form: the host's page, or the friend's.
pub fn teams_page(cfg: &Config) -> String {
    if !cfg.host
        && let Ok(friend) = addr::parse(&cfg.join)
    {
        return friend.page;
    }
    addr::page("localhost", addr::DEFAULT_PORT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;

    fn form(dir: &TempDir) -> (Config, PathBuf) {
        let rom_path = dir.file("boundless.nds");
        let mut header = [0u8; 0x10];
        header[0x0C..0x10].copy_from_slice(b"IMWE");
        std::fs::write(&rom_path, header).expect("write the ROM");
        let config = Config {
            rom: Some(rom_path),
            sav: None,
            name: "Misty".to_string(),
            host: true,
            join: String::new(),
            shared_world: true,
        };
        (
            config,
            dir.file("bin").join(crate::launcher::corepath::CORE_FILE),
        )
    }

    fn backup(dir: &TempDir) -> PathBuf {
        dir.file("data/ryubound/backups")
    }

    #[test]
    fn hosting_points_the_game_at_this_machine() {
        let dir = TempDir::new("plan-host");
        let (config, core) = form(&dir);
        let play = plan(&config, &core, &backup(&dir)).expect("plan");
        assert_eq!(play.relay_url, "ws://127.0.0.1:7878/ws");
        assert!(play.host);
        assert_eq!(play.rom, config.rom.clone().expect("rom"));
        assert_eq!(play.sav, None);
        assert_eq!(play.name, "Misty");
        assert_eq!(play.backup_dir, backup(&dir));
        assert!(play.shared_world, "the shared world starts on by default");
    }

    #[test]
    fn a_form_with_the_shared_world_off_keeps_it_off() {
        let dir = TempDir::new("plan-world-off");
        let (mut config, core) = form(&dir);
        config.shared_world = false;
        let play = plan(&config, &core, &backup(&dir)).expect("plan");
        assert!(!play.shared_world);
    }

    #[test]
    fn joining_normalizes_the_friends_address() {
        let dir = TempDir::new("plan-join");
        let (mut config, core) = form(&dir);
        config.host = false;
        config.join = "192.168.1.5".to_string();
        let play = plan(&config, &core, &backup(&dir)).expect("plan");
        assert_eq!(play.relay_url, "ws://192.168.1.5:7878/ws");
        assert!(!play.host);
    }

    #[test]
    fn a_chosen_save_is_passed_through() {
        let dir = TempDir::new("plan-sav");
        let (mut config, core) = form(&dir);
        let sav = dir.file("boundless.sav");
        std::fs::write(&sav, b"save").expect("write the save");
        config.sav = Some(sav.clone());
        let play = plan(&config, &core, &backup(&dir)).expect("plan");
        assert_eq!(play.sav, Some(sav));
    }

    #[test]
    fn a_form_without_a_rom_is_refused() {
        let dir = TempDir::new("plan-no-rom");
        let (mut config, core) = form(&dir);
        config.rom = None;
        let message = plan(&config, &core, &backup(&dir)).expect_err("no ROM");
        assert!(message.contains("ROM"), "{message}");
    }

    #[test]
    fn another_game_is_refused() {
        let dir = TempDir::new("plan-other-rom");
        let (mut config, core) = form(&dir);
        let other = dir.file("other.nds");
        let mut header = [0u8; 0x10];
        header[0x0C..0x10].copy_from_slice(b"IREO");
        std::fs::write(&other, header).expect("write");
        config.rom = Some(other);
        let message = plan(&config, &core, &backup(&dir)).expect_err("other ROM");
        assert!(
            message.contains("This is not Boundless Black 2"),
            "{message}"
        );
    }

    #[test]
    fn a_save_that_vanished_is_refused() {
        let dir = TempDir::new("plan-missing-sav");
        let (mut config, core) = form(&dir);
        config.sav = Some(dir.file("gone.sav"));
        let message = plan(&config, &core, &backup(&dir)).expect_err("missing save");
        assert!(message.contains("save"), "{message}");
    }

    #[test]
    fn an_empty_name_is_refused() {
        let dir = TempDir::new("plan-no-name");
        let (mut config, core) = form(&dir);
        config.name = "  ".to_string();
        let message = plan(&config, &core, &backup(&dir)).expect_err("no name");
        assert!(message.contains("name"), "{message}");
    }

    #[test]
    fn a_bad_join_address_is_refused() {
        let dir = TempDir::new("plan-bad-join");
        let (mut config, core) = form(&dir);
        config.host = false;
        config.join = "http://example.com".to_string();
        assert!(plan(&config, &core, &backup(&dir)).is_err());
    }

    #[test]
    fn the_host_url_follows_the_port_the_relay_bound() {
        assert_eq!(host_relay_url(7878), "ws://127.0.0.1:7878/ws");
        assert_eq!(host_relay_url(9001), "ws://127.0.0.1:9001/ws");
    }

    #[test]
    fn the_teams_page_follows_the_mode() {
        let dir = TempDir::new("plan-teams");
        let (mut config, _core) = form(&dir);
        assert_eq!(teams_page(&config), "http://localhost:7878/?room=boundless");
        config.host = false;
        config.join = "192.168.1.5:8000".to_string();
        assert_eq!(
            teams_page(&config),
            "http://192.168.1.5:8000/?room=boundless"
        );
    }

    #[test]
    fn an_unparseable_join_falls_back_to_the_local_page() {
        let dir = TempDir::new("plan-teams-bad");
        let (mut config, _core) = form(&dir);
        config.host = false;
        config.join = "http://example.com".to_string();
        assert_eq!(teams_page(&config), "http://localhost:7878/?room=boundless");
    }
}
