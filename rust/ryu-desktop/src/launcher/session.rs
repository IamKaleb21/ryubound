//! What `start_game` hands the emulator thread, built from a [`launch::Play`] without a window.
//!
//! The one place the page's form meets `emu::Config`, so the values the engine depends on (no
//! bench tap, the backup directory, the player name, the room) are decided here and tested here.

use crate::emu;
use crate::launcher::launch::Play;

/// The emulator configuration for one session.
#[must_use]
pub fn emu_config(play: &Play) -> emu::Config {
    emu::Config {
        core: play.core.clone(),
        rom: play.rom.clone(),
        sav: play.sav.clone(),
        // Nothing is tapped or scripted: a played session takes its input from the page.
        tap: None,
        script: Vec::new(),
        speed: 1,
        load_state: None,
        backup_dir: Some(play.backup_dir.clone()),
        player: play.name.clone(),
        relay: Some(crate::emu::net::RelayConfig {
            url: play.relay_url.clone(),
            room: play.room.clone(),
            player: play.name.clone(),
        }),
        trade: None,
        battle: None,
        shared_world: play.shared_world,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;
    use std::path::PathBuf;

    fn play(host: bool) -> Play {
        Play {
            core: PathBuf::from("/bin/melondsds_libretro.so"),
            rom: PathBuf::from("/games/boundless.nds"),
            sav: Some(PathBuf::from("/games/boundless.sav")),
            name: "Misty".to_string(),
            room: "boundless".to_string(),
            relay_url: if host {
                "ws://127.0.0.1:7878/ws".to_string()
            } else {
                "ws://192.168.1.5:7878/ws".to_string()
            },
            host,
            backup_dir: PathBuf::from("/data/ryubound/backups"),
            shared_world: true,
        }
    }

    #[test]
    fn the_session_starts_with_no_bench_tap_and_a_backup_directory() {
        let config = emu_config(&play(true));
        assert_eq!(config.tap, None);
        assert_eq!(config.backup_dir, Some(PathBuf::from("/data/ryubound/backups")));
        assert_eq!(config.rom, PathBuf::from("/games/boundless.nds"));
        assert_eq!(config.sav, Some(PathBuf::from("/games/boundless.sav")));
        assert_eq!(config.player, "Misty");
    }

    #[test]
    fn the_relay_is_the_room_under_the_players_name() {
        let hosting = emu_config(&play(true)).relay.expect("a relay");
        assert_eq!(hosting.url, "ws://127.0.0.1:7878/ws");
        assert_eq!(hosting.room, "boundless");
        assert_eq!(hosting.player, "Misty");

        let joining = emu_config(&play(false)).relay.expect("a relay");
        assert_eq!(joining.url, "ws://192.168.1.5:7878/ws");
    }

    #[test]
    fn the_room_code_from_the_form_reaches_the_relay_config() {
        let mut plan = play(true);
        plan.room = "K7Q2M9X4RT8P".to_string();
        let relay = emu_config(&plan).relay.expect("a relay");
        assert_eq!(relay.room, "K7Q2M9X4RT8P");
    }

    #[test]
    fn the_shared_world_switch_follows_the_form() {
        let mut plan = play(true);
        assert!(emu_config(&plan).shared_world);
        plan.shared_world = false;
        assert!(!emu_config(&plan).shared_world);
    }

    #[test]
    fn the_emulator_is_pointed_at_the_core_that_was_found() {
        let dir = TempDir::new("session-core");
        let mut plan = play(false);
        plan.core = dir.file("melondsds_libretro.so");
        assert_eq!(emu_config(&plan).core, plan.core);
    }
}
