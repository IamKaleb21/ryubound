//! The emulator-thread glue for PvP link battles: reads the RAM conditions, drives the pure
//! session, applies its effects to the living RAM, the relay and the page, and pumps the mailbox
//! rings. All exact writes live in [`super::ram`]; this module only follows their conditions.

use std::path::Path;

use retro_rs::Emulator;
use serde_json::{Value, json};

use super::ram::{self, InRing, MacOriginal, PACKET_SIZE};
use super::session::{BattleEffect, BattleMessage, BattleObservation, BattleSession};
use crate::emu::net::{self, Direct, Incoming, RelayBattle};
use crate::emu::ram::PartyLayout;
use crate::emu::{ram_view, report, write_ram};
use crate::hub::Hub;
use crate::shared::ingame::TriggerEvent;
use crate::shared::link_contract::{VAR_CHOICE, VAR_GO, find_trade_script_work, local_var_addr};
use crate::trade::executor::{self, ZoneTable};
use crate::trade::hex_decode;

/// Everything one session's PvP battle support needs on the emulator thread.
/// Frames between two link diagnostic lines in the app log (~2 s).
const LINK_DIAGNOSTIC_FRAMES: u64 = 120;

pub struct BattleRuntime {
    session: BattleSession,
    player: String,
    layout: PartyLayout,
    game_code: Vec<u8>,
    battle: Option<ryu_core::battle::BattleFlag>,
    places: Option<ryu_core::places::Places>,
    relay: Option<Direct>,
    inbox: Option<super::Inbox>,
    prepared: bool,
    installed: bool,
    mac_original: Option<MacOriginal>,
    out_last: u32,
    /// Packets sent to / received from the relay during this link (for the periodic diagnostic).
    pkt_sent: u64,
    pkt_received: u64,
    /// First frame of the current gap in the peer's packet sequence, if any.
    gap_since: Option<u64>,
    /// The game overwrote OUT packets before we read them: the link is broken.
    out_lost: bool,
    in_ring: InRing,
    ready_in: Vec<(u32, [u8; PACKET_SIZE])>,
    /// Remaining receive-ring byte budget for the current emulated frame.
    in_bytes_remaining: usize,
    /// The emulated frame the byte budget was last refilled for (paused ticks keep it).
    in_budget_frame: Option<u64>,
    pages_seen: u64,
    was_active: bool,
}

impl BattleRuntime {
    /// Build the runtime for one session from the SOURCE ROM (for the field gate and the party
    /// layout); `player` is the identity the distinct MAC is derived from.
    #[must_use]
    pub fn new(
        rom: &Path,
        player: &str,
        inbox: Option<super::Inbox>,
        relay: Option<Direct>,
    ) -> BattleRuntime {
        let game_code = report::game_code(rom).unwrap_or_default();
        let layout = crate::emu::ram::layout_for_game_code(&game_code);
        let battle = report::battle_flag(rom);
        let places = ryu_core::places::Places::from_file(rom).ok();
        if places.is_none() {
            eprintln!("battle: no zone-name table from the ROM; PvP battles stay idle");
        }
        BattleRuntime {
            session: BattleSession::new(),
            player: player.to_string(),
            layout,
            game_code,
            battle,
            places,
            relay,
            inbox,
            prepared: false,
            installed: false,
            mac_original: None,
            out_last: 0,
            pkt_sent: 0,
            pkt_received: 0,
            gap_since: None,
            out_lost: false,
            in_ring: InRing::new(),
            ready_in: Vec::new(),
            in_bytes_remaining: ram::RECV_RING_FRAME_BUDGET,
            in_budget_frame: None,
            pages_seen: 0,
            was_active: false,
        }
    }

    /// The shared world poked a friend's ghost (or the interaction missed).
    pub fn on_trigger(&mut self, event: TriggerEvent, _frame: u64) {
        match event {
            TriggerEvent::Poked { friend } => self.session.on_poked(&friend),
            TriggerEvent::Missed => self.session.on_missed(),
        }
    }

    fn field_ok_in(&self, emu: &Emulator) -> bool {
        if self.places.is_none() {
            return false;
        }
        let view = ram_view(emu);
        let zones = self.places.as_ref().map(|p| p as &dyn ZoneTable);
        executor::safe_to_write(
            view.data,
            self.layout,
            &self.game_code,
            self.battle.as_ref(),
            zones,
        )
        .is_ok()
    }

    fn accept_packet(&mut self, emu: &mut Emulator, seq: u32, packet: [u8; PACKET_SIZE]) {
        // In sequence order into the queue; the ring gets only what it has room for.
        self.ready_in.extend(self.in_ring.push(seq, packet));
        self.deliver_ready(emu);
    }

    /// Put the captured original MAC back in both MAC words; no-op when nothing was captured (or
    /// it was already restored).
    fn restore_mac(&mut self, emu: &mut Emulator) {
        let Some(original) = self.mac_original.take() else {
            return;
        };
        for write in ram::restore_mac_writes(original) {
            if let Err(err) = write_ram(emu, write.addr, &write.bytes) {
                eprintln!(
                    "battle: cannot restore the MAC at 0x{:08X}: {err}",
                    write.addr
                );
            }
        }
        eprintln!("battle: MAC restored");
    }

    /// Write queued peer packets into the IN ring, as many as the game has room for.
    fn deliver_ready(&mut self, emu: &mut Emulator) {
        if !self.installed || self.ready_in.is_empty() {
            return;
        }
        let writes = {
            let view = ram_view(emu);
            ram::take_deliverable(
                view.data,
                &mut self.ready_in,
                &mut self.in_bytes_remaining,
            )
        };
        for write in writes {
            if let Err(err) = write_ram(emu, write.addr, &write.bytes) {
                eprintln!("battle: cannot deliver packet at 0x{:08X}: {err}", write.addr);
            }
        }
    }

    fn apply_effects(
        &mut self,
        emu: &mut Emulator,
        hub: &Hub,
        effects: Vec<BattleEffect>,
        frame: u64,
    ) {
        let mut queue: std::collections::VecDeque<BattleEffect> = effects.into();
        while let Some(effect) = queue.pop_front() {
            match effect {
                BattleEffect::Relay { to, message } => {
                    if let Some(relay) = &self.relay {
                        relay.send_raw(net::to_message(&to, message.to_body()));
                    } else {
                        eprintln!("battle: no relay; cannot send {:?} to {to}", message.kind());
                    }
                }
                BattleEffect::SetVarGo(value) => {
                    let addr = {
                        let view = ram_view(emu);
                        find_trade_script_work(view.data)
                            .and_then(|base| local_var_addr(base, VAR_GO))
                    };
                    if let Some(addr) = addr {
                        if let Err(err) = write_ram(emu, addr, &value.to_le_bytes()) {
                            eprintln!("battle: cannot write VAR_GO at 0x{addr:08X}: {err}");
                        } else {
                            eprintln!("battle: VAR_GO = {value}");
                        }
                    }
                }
                BattleEffect::Prepare => {
                    if !self.prepared && self.field_ok_in(emu) {
                        if self.mac_original.is_none() {
                            let view = ram_view(emu);
                            self.mac_original = ram::capture_mac(view.data);
                        }
                        let Some(role) = self.session.current_role() else {
                            continue;
                        };
                        // Hook the field task wherever it lives now; never write a blind slot.
                        let slot = ram::find_field_tcb_slot(ram_view(emu).data);
                        let Some(slot) = slot else {
                            eprintln!(
                                "battle: the field task was not found; the battle is cancelled"
                            );
                            if let Some(id) = self.session.battle_id().map(str::to_string)
                                && let Ok(cancel) = self
                                    .session
                                    .command(frame, super::session::BattleCommand::Cancel { id })
                            {
                                queue.extend(cancel);
                            }
                            continue;
                        };
                        let writes = ram::pre_event_writes(&self.player, role, slot);
                        let mut ok = true;
                        for write in writes {
                            if let Err(err) = write_ram(emu, write.addr, &write.bytes) {
                                eprintln!(
                                    "battle: cannot write pre-event bytes at 0x{:08X}: {err}",
                                    write.addr
                                );
                                ok = false;
                            }
                        }
                        if ok {
                            self.prepared = true;
                            self.out_last = 0;
                            self.in_ring = InRing::new();
                            self.ready_in.clear();
                            self.in_bytes_remaining = ram::RECV_RING_FRAME_BUDGET;
                            eprintln!(
                                "battle: pre-event writes in place for {} (netId {}, field task hook at 0x{slot:08X})",
                                self.player,
                                role.net_id()
                            );
                        }
                    }
                }
                BattleEffect::PushEvent => {
                    if self.prepared && self.field_ok_in(emu) {
                        if let Err(err) =
                            write_ram(emu, ram::EV_TRIGGER_ADDR, &1u32.to_le_bytes())
                        {
                            eprintln!("battle: cannot write the event trigger: {err}");
                        } else {
                            eprintln!("battle: CallIRC event pushed through the TCB hook");
                        }
                    } else {
                        eprintln!("battle: event push skipped (hook or field gate not ready)");
                    }
                }
                BattleEffect::Install => {
                    let plan = {
                        let view = ram_view(emu);
                        ram::install_writes(view.data)
                    };
                    let Some(writes) = plan else {
                        eprintln!("battle: install conditions vanished; nothing written");
                        continue;
                    };
                    let mut ok = true;
                    for write in writes {
                        if let Err(err) = write_ram(emu, write.addr, &write.bytes) {
                            eprintln!(
                                "battle: cannot install at 0x{:08X}: {err}",
                                write.addr
                            );
                            ok = false;
                        }
                    }
                    if ok {
                        self.installed = true;
                        eprintln!("battle: fake IR device installed; link running");
                        self.deliver_ready(emu);
                    }
                }
                BattleEffect::RaiseError => {
                    let write = {
                        let view = ram_view(emu);
                        ram::raise_error_write(view.data)
                    };
                    match write {
                        Some(write) => {
                            if let Err(err) = write_ram(emu, write.addr, &write.bytes) {
                                eprintln!("battle: cannot raise isError: {err}");
                            } else {
                                eprintln!("battle: isError raised in the IR device table");
                            }
                        }
                        None => eprintln!(
                            "battle: isError not raised (the fake IR table is not ours)"
                        ),
                    }
                }
                BattleEffect::RestoreMac => self.restore_mac(emu),
                BattleEffect::Page(view) => {
                    hub.publish_text(
                        json!({ "type": "battle", "battle": view.json() }).to_string(),
                    );
                }
            }
        }
    }

    /// One tick of the emulator loop (after the frame stepped): relay enemy packets, page
    /// commands, the session observation, all effects, the overlay-12 level patch and the rings.
    /// Whether the ghost trigger must stay off (see [`super::session::BattleSession::blocks_trigger`]).
    #[must_use]
    pub fn blocks_trigger(&self) -> bool {
        self.session.blocks_trigger()
    }

    pub fn pump(
        &mut self,
        emu: &mut Emulator,
        hub: &Hub,
        relay_texts: &[String],
        frame: u64,
        friend_present: &dyn Fn(&str) -> bool,
    ) {
        // One pump runs per emulated frame; refill the game's receive-ring byte budget here. A
        // paused tick keeps the frame number unchanged and does not refill, so packets held while
        // paused still fit one poll when the game resumes.
        if self.in_budget_frame != Some(frame) {
            self.in_budget_frame = Some(frame);
            self.in_bytes_remaining = ram::RECV_RING_FRAME_BUDGET;
        }
        let mut pending_packets: Vec<(u32, [u8; PACKET_SIZE])> = Vec::new();
        for text in relay_texts {
            match net::classify_incoming(text) {
                Incoming::Battle(RelayBattle::From { from, body }) => {
                    let Some(message) = BattleMessage::from_body(&body) else {
                        continue;
                    };
                    if let BattleMessage::Pkt { id, seq, hex } = &message {
                        let same_battle = self.session.battle_id() == Some(id.as_str());
                        let same_friend = self.session.current_friend() == Some(from.as_str());
                        if same_battle && same_friend
                            && let Ok(bytes) = hex_decode(hex)
                            && let Ok(packet) =
                                <[u8; PACKET_SIZE]>::try_from(bytes.as_slice())
                        {
                            pending_packets.push((*seq, packet));
                            self.pkt_received += 1;
                        }
                    }
                    let effects = self.session.receive(frame, &from, message);
                    self.apply_effects(emu, hub, effects, frame);
                }
                Incoming::Battle(RelayBattle::Undelivered { player, body }) => {
                    eprintln!("battle: the relay could not deliver to {player}: {body}");
                }
                _ => {}
            }
        }
        for (seq, packet) in pending_packets {
            self.accept_packet(emu, seq, packet);
        }

        let requests = self
            .inbox
            .as_ref()
            .map(super::Inbox::requests)
            .unwrap_or_default();
        for request in requests {
            let result = match self.session.command(frame, request.action) {
                Ok(effects) => {
                    self.apply_effects(emu, hub, effects, frame);
                    Ok(())
                }
                Err(err) => Err(err),
            };
            if let Some(reply) = request.reply {
                let _ = reply.send(result);
            }
        }

        let friend_present_now = self
            .session
            .current_friend()
            .is_none_or(friend_present);
        let (script_active, script_choice, field_ok, install_ready, link_active) = {
            let view = ram_view(emu);
            let script = find_trade_script_work(view.data);
            let script_choice = script
                .and_then(|base| crate::shared::link_contract::read_var(view.data, base, VAR_CHOICE))
                .unwrap_or(0);
            let zones = self.places.as_ref().map(|p| p as &dyn ZoneTable);
            let field_ok = self.places.is_some()
                && executor::safe_to_write(
                    view.data,
                    self.layout,
                    &self.game_code,
                    self.battle.as_ref(),
                    zones,
                )
                .is_ok();
            (
                script.is_some(),
                script_choice,
                field_ok,
                ram::install_ready(view.data),
                ram::link_active(view.data),
            )
        };
        let link_gap = self.out_lost || if self.in_ring.has_gap() {
            frame.saturating_sub(*self.gap_since.get_or_insert(frame))
                >= super::session::LINK_GAP_FRAMES
        } else {
            self.gap_since = None;
            false
        };
        let observation = BattleObservation {
            friend_present: friend_present_now,
            script_active,
            script_choice,
            field_ok,
            prepared: self.prepared,
            install_ready,
            link_active,
            link_gap,
        };
        let new_id = super::new_id();
        let effects = self.session.tick(frame, &observation, &new_id);
        self.apply_effects(emu, hub, effects, frame);

        // The level patch follows overlay 12 whenever our battle session is active and the overlay
        // is loaded (and the call is not already `bx lr`).
        if self.session.is_active() {
            let write = {
                let view = ram_view(emu);
                ram::level_patch_write(view.data)
            };
            if let Some(write) = write
                && let Err(err) = write_ram(emu, write.addr, &write.bytes)
            {
                eprintln!("battle: cannot patch the level call: {err}");
            }
        }

        // Rings: queued peer packets go in as the game frees slots; new OUT packets go to the relay.
        self.deliver_ready(emu);
        if self.installed {
            let link = self
                .session
                .linking()
                .map(|(id, friend, _)| (id.to_string(), friend.to_string()));
            if let Some((id, friend)) = link {
                let drained = {
                    let view = ram_view(emu);
                    ram::drain_out(view.data, &mut self.out_last)
                };
                if drained.lost > 0 {
                    eprintln!(
                        "battle: the game overwrote {} unsent packets; the link cannot recover",
                        drained.lost
                    );
                    self.out_lost = true;
                }
                for (seq, packet) in drained.packets {
                    if let Some(relay) = &self.relay {
                        let message = BattleMessage::Pkt {
                            id: id.clone(),
                            seq,
                            hex: crate::trade::hex_encode(&packet),
                        };
                        relay.send_raw(net::to_message(&friend, message.to_body()));
                        self.pkt_sent += 1;
                    }
                }
            }
        }

        // Every ~2 s while the fake device is installed: what moved and where the game stands.
        if self.installed && frame.is_multiple_of(LINK_DIAGNOSTIC_FRAMES) {
            let state = ram::link_diagnostic(ram_view(emu).data);
            eprintln!(
                "battle: link sent {} received {}; {state}",
                self.pkt_sent, self.pkt_received
            );
        }

        let active = self.session.is_active();
        if self.was_active && !active {
            // Safety net: whatever terminal path the session took, a captured MAC must not stay
            // patched after the session is over.
            self.restore_mac(emu);
            self.pkt_sent = 0;
            self.pkt_received = 0;
            self.gap_since = None;
            self.out_lost = false;
            self.prepared = false;
            self.installed = false;
            self.out_last = 0;
            self.in_ring = InRing::new();
            self.ready_in.clear();
            self.in_bytes_remaining = ram::RECV_RING_FRAME_BUDGET;
            self.in_budget_frame = None;
        }
        self.was_active = active;

        let pages = hub.page_count();
        if pages != self.pages_seen {
            self.pages_seen = pages;
            let battles: Vec<Value> = self
                .session
                .view()
                .map(|view| vec![view.json()])
                .unwrap_or_default();
            hub.publish_text(json!({ "type": "battles", "battles": battles }).to_string());
        }
    }

}
