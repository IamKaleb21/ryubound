//! The emulator-thread glue for the shared world.
//!
//! One [`WorldRuntime`] per session: it reads the local player and the in-field signal (the same
//! [`executor::safe_to_write`] rule the trade engine uses), routes relay `pos` broadcasts to the
//! [`GhostDriver`], publishes this player's own `pos` through the relay's direct sender at most
//! once per [`POS_INTERVAL_FRAMES`], applies the ghost RAM plan through [`write_ram`], cleans the
//! core's save RAM after a battery save settles, and publishes the `world` status message.

use std::path::Path;

use retro_rs::Emulator;

use super::ghost::{GhostDriver, GhostWrite, RamWrite, ShownGhost};
use super::ingame::{self, GhostTrigger, TriggerEvent};
use super::link_contract;
use super::pos::{
    self, LocalPlayer, POS_INTERVAL_FRAMES, Pos, PosEnvelope, PosSender, accept_pos,
};
use super::romcache;
use super::saveclean::{CleanOutcome, SaveCleaning, SettleClean};
use crate::emu::net::{self, Direct, Incoming};
use crate::emu::ram::{PartyLayout, layout_for_game_code};
use crate::emu::sram::Saver;
use crate::emu::{ram_view, report, write_ram};
use crate::hub::Hub;
use crate::trade::executor::{self, ZoneTable};

impl From<&LocalPlayer> for Pos {
    fn from(player: &LocalPlayer) -> Pos {
        Pos {
            zone: player.zone,
            x: player.x,
            y: player.y,
            facing: player.facing,
            sprite: player.sprite,
            moving: player.moving,
        }
    }
}

impl From<&Pos> for super::ghost::FriendPos {
    fn from(pos: &Pos) -> Self {
        super::ghost::FriendPos {
            zone: pos.zone,
            x: pos.x,
            y: pos.y,
            facing: pos.facing,
            sprite: pos.sprite,
            moving: pos.moving,
        }
    }
}

/// Filter one relay `pos` envelope: ignore our own name (the relay only excludes the sender's
/// connection, so another window of the same player or a viewer can echo it back).
fn accept_envelope(local_name: &str, envelope: &PosEnvelope) -> Option<(String, super::ghost::FriendPos)> {
    accept_pos(local_name, envelope).then(|| (envelope.player.clone(), (&envelope.pos).into()))
}

/// The zone this session may act on: only when the in-field gate holds AND the local player's
/// zone is named by the ROM's zone table (a save-preview/Continue screen can hold field RAM
/// before the player is actually in the map).
fn field_zone_with(
    in_field: bool,
    local_zone: Option<u32>,
    named: impl Fn(u32) -> bool,
) -> Option<u32> {
    if !in_field {
        return None;
    }
    let zone = local_zone?;
    named(zone).then_some(zone)
}

/// Everything the shared world needs on the emulator thread for one session.
pub struct WorldRuntime {
    local_name: String,
    driver: GhostDriver,
    sender: PosSender,
    relay: Option<Direct>,
    layout: PartyLayout,
    game_code: Vec<u8>,
    battle: Option<ryu_core::battle::BattleFlag>,
    places: Option<ryu_core::places::Places>,
    available: bool,
    cleaning: SaveCleaning,
    settle: SettleClean,
    last_status: Option<(bool, bool, Vec<String>)>,
    trigger: GhostTrigger,
    shown_ghosts: Vec<ShownGhost>,
    last_field_zone: Option<u32>,
}

impl WorldRuntime {
    /// Build the runtime for one session from the SOURCE ROM (never the patched image):
    /// `available` is whether the ghost-patched ROM image was built and loaded.
    #[must_use]
    pub fn new(
        source_rom: &Path,
        local_name: &str,
        relay: Option<Direct>,
        available: bool,
    ) -> WorldRuntime {
        let game_code = report::game_code(source_rom).unwrap_or_default();
        let layout = layout_for_game_code(&game_code);
        let battle = report::battle_flag(source_rom);
        let places = ryu_core::places::Places::from_file(source_rom).ok();
        if places.is_none() {
            eprintln!("world: no zone-name table from the ROM; the shared world stays idle");
        }
        WorldRuntime {
            local_name: local_name.to_string(),
            driver: GhostDriver::new(),
            sender: PosSender::with_interval(POS_INTERVAL_FRAMES),
            relay,
            layout,
            game_code,
            battle,
            places,
            available,
            cleaning: SaveCleaning::ALLOWED,
            settle: SettleClean::new(),
            last_status: None,
            trigger: GhostTrigger::new(),
            shown_ghosts: Vec::new(),
            last_field_zone: None,
        }
    }

    /// Whether the friend is still known to the shared world (not removed by relay presence).
    #[must_use]
    pub fn friend_present(&self, name: &str) -> bool {
        self.driver.has_friend(name)
    }

    /// The frame hook before the emulator runs it: when A is pressed facing a friend's ghost in the
    /// field (shared world on, field gate held), poke that ghost's grid and script id for this one
    /// frame; once the ScriptWork runs the trade script, restore the grid to the sentinel.
    pub fn pre_frame(
        &mut self,
        emu: &mut Emulator,
        frame: u64,
        a_pressed: bool,
        enabled: bool,
    ) -> Option<TriggerEvent> {
        let pending = self.trigger.pending();
        if !pending && (!a_pressed || !enabled || !self.available) {
            return None;
        }
        let (script_active, candidate) = {
            let view = ram_view(emu);
            let script_active = link_contract::find_trade_script_work(view.data).is_some();
            let candidate = if enabled && a_pressed && !pending {
                let field_zone = self.last_field_zone;
                match (field_zone, pos::read_local_player(view.data)) {
                    (Some(zone), Some(player)) if player.zone == zone => {
                        let mut ghosts = Vec::new();
                        for shown in &self.shown_ghosts {
                            let Some(base) =
                                super::ghost::find_ghost_object(view.data, shown.uid, shown.sprite)
                            else {
                                continue;
                            };
                            let Some(x) = view.u32_at(base + pos::OBJECT_WORLD_X) else {
                                continue;
                            };
                            let Some(y) = view.u32_at(base + pos::OBJECT_WORLD_Y) else {
                                continue;
                            };
                            ghosts.push(ingame::GhostInFront {
                                friend: shown.friend.clone(),
                                uid: shown.uid,
                                sprite: shown.sprite,
                                x: f64::from(x) / 65536.0,
                                y: f64::from(y) / 65536.0,
                            });
                        }
                        ingame::find_trigger_target(&player, &ghosts)
                    }
                    _ => None,
                }
            } else {
                None
            };
            (script_active, candidate)
        };
        let step = self.trigger.step(
            frame,
            a_pressed,
            enabled && self.available,
            script_active,
            candidate,
        );
        if !step.actions.is_empty() {
            let plan = {
                let view = ram_view(emu);
                ingame::plan_trigger_writes(view.data, &step.actions)
            };
            for write in plan {
                if let Err(err) = write_ram(emu, write.addr, &write.bytes) {
                    eprintln!("world: cannot write ghost trigger at 0x{:08X}: {err}", write.addr);
                }
            }
        }
        if let Some(friend) = step.started {
            return Some(TriggerEvent::Poked { friend });
        }
        step.missed.then_some(TriggerEvent::Missed)
    }

    /// Set the session's cleaning flag decided at start; when disabled, log it once.
    pub fn set_cleaning(&mut self, cleaning: SaveCleaning) {
        self.cleaning = cleaning;
        if !cleaning.is_allowed() {
            eprintln!("world: save cleaning is disabled for this session because there is no backup");
        }
    }

    /// Clean the core's save RAM right before a final flush, honoring the session flag.
    pub fn before_final_flush(&self, emu: &mut Emulator, reason: &str) {
        self.cleaning.before_final_flush(emu, reason);
    }

    /// Record a friend's position (the control driver's fake friend or a relay `pos`).
    pub fn feed_pos(&mut self, name: &str, pos: Pos, frame: u64) {
        let envelope = PosEnvelope {
            player: name.to_string(),
            pos,
        };
        if let Some((name, friend)) = accept_envelope(&self.local_name, &envelope) {
            self.driver.observe_pos(&name, friend, frame);
        }
    }

    /// A battery-save write reached disk at `frame`: restart the settle window (same gate as the
    /// trade check).
    pub fn on_battery_save(&mut self, frame: u64) {
        self.settle.on_save_write(frame);
    }

    /// One tick of the emulator loop: relay `pos` messages, local position publishing, ghost
    /// writes, settled save cleaning and the `world` status message.
    pub fn pump(
        &mut self,
        emu: &mut Emulator,
        frame: u64,
        enabled: bool,
        saver: &mut Option<Saver>,
        hub: Option<&Hub>,
        relay_texts: &[String],
    ) {
        for text in relay_texts {
            match net::classify_incoming(text) {
                Incoming::Pos(envelope) => {
                    if let Some((name, friend)) = accept_envelope(&self.local_name, &envelope) {
                        self.driver.observe_pos(&name, friend, frame);
                    }
                }
                Incoming::Trade(_) | Incoming::Battle(_) => {}
                Incoming::Page(_) => {
                    if let Some(online) = net::presence_online(text) {
                        self.driver.retain_online(&online);
                    }
                }
            }
        }

        let active = enabled && self.available;
        let (in_field, local) = {
            let view = ram_view(emu);
            let zones = self.places.as_ref().map(|p| p as &dyn ZoneTable);
            let ok = self.places.is_some()
                && executor::safe_to_write(
                    view.data,
                    self.layout,
                    &self.game_code,
                    self.battle.as_ref(),
                    zones,
                )
                .is_ok();
            (ok, pos::read_local_player(view.data))
        };
        let field_zone = field_zone_with(
            in_field,
            local.as_ref().map(|player| player.zone),
            |zone| {
                u16::try_from(zone)
                    .ok()
                    .is_some_and(|zone| self.places.as_ref().is_some_and(|places| places.name(zone).is_some()))
            },
        );

        let shown = if active {
            if field_zone.is_some()
                && let Some(local) = local.as_ref()
            {
                let pos = Pos::from(local);
                if let Some(message) = self.sender.observe(frame, &pos)
                    && let Some(relay) = &self.relay
                {
                    relay.send_raw(message);
                }
            }
            let update = self.driver.step(frame, field_zone);
            self.apply_ghost_writes(emu, &update.writes);
            self.shown_ghosts = update.shown_ghosts;
            self.last_field_zone = field_zone;
            update.shown
        } else {
            self.sender.reset();
            let writes = self.driver.deactivate_in_field(field_zone);
            self.apply_ghost_writes(emu, &writes);
            self.shown_ghosts.clear();
            self.last_field_zone = None;
            Vec::new()
        };

        if self.settle.due(frame) {
            self.clean_settled_save(emu, saver);
        }

        let status = (active, self.available, shown);
        if self.last_status.as_ref() != Some(&status) {
            let message = net::world_message(active, self.available, &status.2);
            if let Some(hub) = hub {
                hub.publish_text(message.clone());
            }
            eprintln!("world: {message}");
            self.last_status = Some(status);
        }
    }

    fn apply_ghost_writes(&self, emu: &mut Emulator, writes: &[GhostWrite]) {
        if writes.is_empty() {
            return;
        }
        let plan: Vec<RamWrite> = {
            let view = ram_view(emu);
            super::ghost::plan_ghost_writes(view.data, writes)
        };
        for write in plan {
            if let Err(err) = write_ram(emu, write.addr, &write.bytes) {
                eprintln!("world: cannot write ghost at 0x{:08X}: {err}", write.addr);
            }
        }
    }

    fn clean_settled_save(&mut self, emu: &mut Emulator, saver: &mut Option<Saver>) {
        let Some(outcome) = self.cleaning.clean_core(emu) else {
            return;
        };
        match outcome {
            CleanOutcome::Cleaned { removed, .. } => {
                if let Some(saver) = saver.as_mut() {
                    match saver.flush(emu) {
                        Ok(true) => {
                            eprintln!("world: removed {removed} ghost record(s) from the saved game")
                        }
                        Ok(false) => {}
                        Err(err) => eprintln!("world: cannot write the cleaned save: {err}"),
                    }
                }
            }
            CleanOutcome::Unchanged => {}
            CleanOutcome::Invalid(err) => {
                eprintln!("world: saved game not cleaned ({err}); left as it is")
            }
        }
    }
}

/// Build or reuse the ghost-patched ROM image for `source`, returning the image path and whether
/// patching succeeded. On failure the caller starts with the source ROM and disables the shared
/// world for the session.
#[must_use]
pub fn patched_rom(source: &Path) -> (std::path::PathBuf, bool) {
    match romcache::ensure_patched_rom(source) {
        Ok(path) => {
            eprintln!("world: ghost-patched ROM cached at {}", path.display());
            (path, true)
        }
        Err(err) => {
            eprintln!("world: cannot patch the ROM ({err}); shared world disabled for this session");
            (source.to_path_buf(), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(zone: u32, x: f64) -> Pos {
        Pos {
            zone,
            x,
            y: 14.5,
            facing: 1,
            sprite: 240,
            moving: false,
        }
    }

    #[test]
    fn an_incoming_pos_with_our_own_name_is_ignored() {
        let ours = PosEnvelope {
            player: "misti".into(),
            pos: pos(443, 7.5),
        };
        assert_eq!(
            accept_envelope("misti", &ours),
            None,
            "another connection of our own name is ignored"
        );
        let friend = PosEnvelope {
            player: "ana".into(),
            pos: pos(443, 8.5),
        };
        let (name, friend_pos) = accept_envelope("misti", &friend).expect("a friend's position");
        assert_eq!(name, "ana");
        assert_eq!(friend_pos.zone, 443);
        assert_eq!(friend_pos.x, 8.5);
        assert_eq!(friend_pos.sprite, 240);
    }

    #[test]
    fn only_a_named_zone_in_the_field_can_publish_pos() {
        assert_eq!(field_zone_with(true, Some(443), |z| z == 443), Some(443));
        assert_eq!(
            field_zone_with(true, Some(443), |_| false),
            None,
            "a zone the ROM table does not name is never published"
        );
        assert_eq!(field_zone_with(false, Some(443), |_| true), None);
        assert_eq!(field_zone_with(true, None, |_| true), None);
    }

    #[test]
    fn feeding_our_own_pos_does_not_reach_the_ghost_driver() {
        let mut runtime = test_runtime();
        runtime.feed_pos("misti", pos(443, 1.0), 0);
        let update = runtime.driver.step(0, Some(443));
        assert!(update.shown.is_empty(), "our own name is not a friend");
        runtime.feed_pos("ana", pos(443, 10.0), 1);
        let update = runtime.driver.step(1, Some(443));
        assert_eq!(update.shown, vec!["ana".to_string()]);
    }

    /// A runtime built without a ROM (the tests only exercise the friend filter).
    fn test_runtime() -> WorldRuntime {
        WorldRuntime {
            local_name: "misti".into(),
            driver: GhostDriver::new(),
            sender: PosSender::default(),
            relay: None,
            layout: layout_for_game_code(b"IMWE"),
            game_code: b"IMWE".to_vec(),
            battle: None,
            places: None,
            available: true,
            cleaning: SaveCleaning::ALLOWED,
            settle: SettleClean::new(),
            last_status: None,
            trigger: GhostTrigger::new(),
            shown_ghosts: Vec::new(),
            last_field_zone: None,
        }
    }

    #[test]
    #[ignore = "real copied ROM and melonDS"]
    fn verifier_switch_off_during_failed_field_gate_writes_nothing() {
        let path = |key| std::path::PathBuf::from(std::env::var_os(key).unwrap());
        let mut emu = Emulator::create(&path("RYU_CORE"), &path("RYU_ROM"));
        emu.run(&[]);
        let mut runtime = test_runtime(); // no zone table => field gate is false
        runtime.feed_pos("ana", pos(443, 10.0), 0);
        let plan = runtime.driver.step(0, Some(443));
        assert_eq!(plan.shown, ["ana"]);
        let base = super::pos::FIELD_OBJECT_BASE;
        write_ram(&mut emu, base + super::pos::OBJECT_UID, &0xc1u16.to_le_bytes()).unwrap();
        write_ram(&mut emu, base + super::pos::OBJECT_SPRITE, &240u32.to_le_bytes()).unwrap();
        let x = base + super::pos::OBJECT_WORLD_X;
        let initial = 0x000a0000u32.to_le_bytes();
        write_ram(&mut emu, x, &initial).unwrap();
        runtime.pump(&mut emu, 1, false, &mut None, None, &[]);
        assert_eq!(ram_view(&emu).bytes_at(x, 4), Some(initial.as_slice()));
    }
}
