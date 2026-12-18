//! The emulator thread's side of trading: page requests, relay messages, the journal, the
//! safe-state write executor, enforcement, recovery events and the save-settle hook. All RAM reads
//! and writes go through the same [`ram_view`] and [`write_ram`] the rest of the emulator uses.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use retro_rs::Emulator;
use serde_json::{Value, json};

use super::feed::Feed;
use super::net::{self, Direct, RelayTrade};
use super::ram::{self, PartyLayout};
use super::report;
use super::{ram_view, write_ram};
use crate::hub::Hub;
use crate::shared::ingame::{
    self, AfterScript, GameBridge, GameEffect, GameObservation, GameTradeObs, TrainerNameStep,
    TriggerEvent, SCAN_FRAMES,
};
use crate::shared::link_contract::{self, OfferRecord, TRADE_OFFER_INDEX, VAR_GO};
use crate::trade::enforce::{Enforcer, SaveGate, StableGate, SAVE_SETTLE_FRAMES};
use crate::trade::executor::{self, Plan, RamAccess, SaveVerdict, ZoneTable};
use crate::trade::identity::{self, SaveIdentity, entries_for_save};
use crate::trade::journal::{Entry, Journal, JournalPhase};
use crate::trade::protocol::{
    self, Action, Effect, Engine, JournalNote, JournalState, Mon, TradeView, WriteJob,
};
use crate::trade::recovery;

/// Access to real DS main RAM through the core's memory map / system RAM.
struct RealRam<'a> {
    emu: &'a mut Emulator,
}

impl RamAccess for RealRam<'_> {
    fn write(&mut self, addr: u32, bytes: &[u8]) -> Result<(), String> {
        write_ram(self.emu, addr, bytes)
    }

    fn read(&self, addr: u32, len: usize) -> Option<Vec<u8>> {
        ram_view(self.emu).bytes_at(addr, len).map(<[u8]>::to_vec)
    }
}

/// One committed in-game trade whose received copies are being overwritten in RAM.
#[derive(Clone, Debug)]
struct GameInject {
    started: u64,
    received: [u8; 220],
    /// The friend whose display name the trade animation names.
    friend: String,
    /// Writes the friend's name into the game's trade trainer `PlayerInfo` once.
    trainer_name: ingame::TradeTrainerName,
    /// PIDs of the game's received copies the scan overwrote in this animation.
    seen_pids: Vec<u32>,
    /// PIDs in the party when the game's trade started (VAR_GO=1).
    party_before: Vec<u32>,
    /// Holds writes back until each copy is finished.
    stable: ingame::StableCopies,
}

/// The in-game trade whose script ended and whose party slot is being verified / fallback-written.
#[derive(Clone, Debug)]
struct PendingVerify {
    id: String,
    /// PIDs of the game's received copies seen during the animation (fallback identity check).
    seen_pids: Vec<u32>,
    /// PIDs in the party when the game's trade started.
    party_before: Vec<u32>,
    /// Waits for the chosen slot to settle before it is judged.
    settle: ingame::SlotSettle,
}

/// Everything trading needs on the emulator thread for one session.
pub struct TradeRuntime {
    engine: Engine,
    journal: Journal,
    inbox: Option<crate::trade::Inbox>,
    relay: Option<Direct>,
    layout: PartyLayout,
    game_code: Vec<u8>,
    battle: Option<ryu_core::battle::BattleFlag>,
    tables: Option<Value>,
    places: Option<ryu_core::places::Places>,
    save_path: Option<PathBuf>,
    identity: Option<SaveIdentity>,
    recovery_done: bool,
    duplicate_notified: std::collections::HashSet<String>,
    superseded_notified: HashSet<String>,
    stable: StableGate,
    enforcer: Enforcer,
    save_gate: SaveGate,
    pages_seen: u64,
    started: Instant,
    bridge: GameBridge,
    offer_record: Option<OfferRecord>,
    /// The name the ROM's trade trainer shows in the animation (`None` when it cannot be read:
    /// the animation then keeps the game's own name).
    expected_trainer_name: Option<String>,
    game_deferred: HashSet<String>,
    /// Trades whose commit was made durable (journal append + sync) and acknowledged by the engine
    /// in this session: the only ones that may start the game's trade (VAR_GO=1).
    game_committed: HashSet<String>,
    inject: Option<GameInject>,
    pending_verify: Option<PendingVerify>,
}

impl TradeRuntime {
    /// Build the runtime for one session: the ROM decides the party layout, the battle flag and the
    /// species table received records are validated with; the save path is part of the save
    /// identity that binds the journal.
    #[must_use]
    pub fn new(
        rom: &Path,
        inbox: Option<crate::trade::Inbox>,
        relay: Option<Direct>,
        journal: Journal,
        save_path: Option<PathBuf>,
    ) -> TradeRuntime {
        let game_code = report::game_code(rom).unwrap_or_default();
        let layout = ram::layout_for_game_code(&game_code);
        let battle = report::battle_flag(rom);
        let tables = ryu_core::names::species_table(rom)
            .ok()
            .map(|sp5| json!({ "sp5": sp5 }));
        let places = ryu_core::places::Places::from_file(rom).ok();
        if places.is_none() {
            eprintln!("trade: no zone-name table from the ROM; trading is disabled");
        }
        let mut engine = Engine::new(tables.clone());
        if let Ok(entries) = journal.entries() {
            let notes = entries.into_iter().map(|entry| {
                let state = match entry.phase {
                    JournalPhase::Prepared => JournalState::Prepared,
                    JournalPhase::Committed | JournalPhase::Written | JournalPhase::Saved => {
                        JournalState::Committed
                    }
                    JournalPhase::Aborted | JournalPhase::Pending => JournalState::Aborted,
                };
                JournalNote {
                    settled: matches!(
                        entry.phase,
                        JournalPhase::Saved | JournalPhase::Aborted | JournalPhase::Pending
                    ),
                    given_pid: entry.given_pid,
                    id: entry.id,
                    partner: entry.partner,
                    state,
                    received_hex: entry.received_bytes,
                }
            });
            engine.seed_journal(notes);
        }
        let offer_record = match link_contract::read_offer_record_from_path(rom, TRADE_OFFER_INDEX) {
            Ok(record) => Some(record),
            Err(err) => {
                eprintln!("trade: no in-game offer record ({err}); in-game trades cannot inject");
                None
            }
        };
        let expected_trainer_name = match link_contract::read_trainer_name_from_path(rom, TRADE_OFFER_INDEX) {
            Ok(name) => Some(name),
            Err(err) => {
                eprintln!(
                    "trade: cannot read the trade trainer name from the ROM ({err}); the in-game animation keeps the game's own name"
                );
                None
            }
        };
        eprintln!("trade: journal at {}", journal.path().display());
        TradeRuntime {
            engine,
            journal,
            inbox,
            relay,
            layout,
            game_code,
            battle,
            tables,
            places,
            save_path,
            identity: None,
            recovery_done: false,
            duplicate_notified: std::collections::HashSet::new(),
            superseded_notified: HashSet::new(),
            stable: StableGate::new(),
            enforcer: Enforcer::new(),
            save_gate: SaveGate::new(),
            pages_seen: 0,
            started: Instant::now(),
            bridge: GameBridge::new(),
            offer_record,
            expected_trainer_name,
            game_deferred: HashSet::new(),
            game_committed: HashSet::new(),
            inject: None,
            pending_verify: None,
        }
    }

    /// The shared world poked a friend's ghost (or the interaction missed): arm or disarm the bridge.
    pub fn on_trigger(&mut self, event: TriggerEvent, frame: u64) {
        match event {
            TriggerEvent::Poked { friend } => {
                if !self.bridge.busy() {
                    self.bridge.arm(friend, frame);
                }
            }
            TriggerEvent::Missed => self.bridge.disarm(),
        }
    }

    /// The script-variable / protocol bridge: observe the trade script and the engine, run the
    /// effects (VAR_GO, offer/answer/confirm/cancel), scan and overwrite received copies, and
    /// verify the party slot once the game's script ends. Returns `true` to refresh the reporter.
    fn run_game_bridge(
        &mut self,
        emu: &mut Emulator,
        feed: &mut Option<Feed>,
        hub: &Hub,
        frame: u64,
        now: Duration,
        friend_present: &dyn Fn(&str) -> bool,
    ) -> bool {
        let mut refresh = false;
        let mut script = None;
        let mut queue: VecDeque<GameEffect> = VecDeque::new();
        if self.bridge.busy() {
            script = ingame::read_script(ram_view(emu).data);
            let journal = &self.journal;
            let trades: Vec<GameTradeObs> = ingame::observe_trades(
                self.engine.views(),
                |id| journal.latest(id).ok().flatten().map(|entry| entry.phase),
                &self.game_committed,
            );
            let friend_ok = self.bridge.pending_friend().is_none_or(friend_present);
            let observation = GameObservation {
                script,
                friend_present: friend_ok,
                trades,
            };
            let new_id = crate::trade::new_id();
            queue.extend(self.bridge.observe(frame, &observation, &new_id));
        }
        while let Some(effect) = queue.pop_front() {
            match effect {
                GameEffect::SetGo(value) => {
                    if let Some(script) = script
                        && let Some(addr) = link_contract::local_var_addr(script.base, VAR_GO)
                    {
                        if let Err(err) = write_ram(emu, addr, &value.to_le_bytes()) {
                            eprintln!("trade: cannot write VAR_GO at 0x{addr:08X}: {err}");
                        } else {
                            eprintln!("trade: in-game VAR_GO = {value}");
                        }
                    }
                }
                GameEffect::Offer { id, to, slot } => {
                    self.game_deferred.insert(id.clone());
                    let result = self
                        .mon_at(emu, feed.as_ref(), slot)
                        .and_then(|mon| {
                            self.engine.offer_game(id.clone(), to, mon, now)
                        });
                    match result {
                        Ok(effects) => self.apply_effects(emu, hub, effects, now),
                        Err(err) => {
                            eprintln!("trade: in-game offer refused: {err}");
                            self.game_deferred.remove(&id);
                            queue.extend(self.bridge.abort(frame));
                        }
                    }
                }
                GameEffect::Answer { id, slot } => {
                    self.game_deferred.insert(id.clone());
                    let result = self
                        .mon_at(emu, feed.as_ref(), slot)
                        .and_then(|mon| self.engine.answer(&id, mon, now));
                    match result {
                        Ok(effects) => self.apply_effects(emu, hub, effects, now),
                        Err(err) => {
                            eprintln!("trade: in-game answer refused: {err}");
                            self.game_deferred.remove(&id);
                            queue.extend(self.bridge.abort(frame));
                        }
                    }
                }
                GameEffect::Confirm { id } => match self.engine.confirm(&id, now) {
                    Ok(effects) => self.apply_effects(emu, hub, effects, now),
                    Err(err) => {
                        eprintln!("trade: in-game confirm refused: {err}");
                        queue.extend(self.bridge.abort(frame));
                    }
                },
                GameEffect::Cancel { id } => match self.engine.cancel(&id, now) {
                    Ok(effects) => self.apply_effects(emu, hub, effects, now),
                    Err(err) => eprintln!("trade: in-game cancel refused: {err}"),
                },
                GameEffect::BeginInject {
                    id,
                    slot: _,
                    friend,
                } => {
                    self.game_deferred.insert(id.clone());
                    let party_before = {
                        let view = ram_view(emu);
                        crate::emu::ram::read_party(&view, self.layout)
                            .map(|dump| {
                                let count = usize::try_from(dump.count)
                                    .unwrap_or(0)
                                    .min(dump.slots.len());
                                dump.slots[..count]
                                    .iter()
                                    .filter_map(|slot| executor::pid_of(slot))
                                    .collect()
                            })
                            .unwrap_or_default()
                    };
                    self.start_injection(&id, &friend, frame, party_before);
                }
                GameEffect::Release { id } => {
                    // A later commit is written by step 1's executor like a Binder trade.
                    self.game_deferred.remove(&id);
                }
                GameEffect::Verify { id, slot: _ } => {
                    let (seen_pids, party_before) = self
                        .inject
                        .take()
                        .map(|inject| (inject.seen_pids, inject.party_before))
                        .unwrap_or_default();
                    self.pending_verify = Some(PendingVerify {
                        id,
                        seen_pids,
                        party_before,
                        settle: ingame::SlotSettle::default(),
                    });
                }
                GameEffect::Battle { friend } => {
                    // The link menu chose Combatir: the battle runtime observes the same script.
                    eprintln!("trade: link menu chose battle with {friend}; handing the script over");
                }
            }
        }
        if let Some(pending) = self.pending_verify.clone() {
            refresh |= self.try_verify(emu, feed, hub, now, frame, &pending);
        }
        if self.inject.is_some() {
            self.scan_injected(emu, frame);
        }
        refresh
    }

    /// Start overwriting the received copies with the committed received bytes.
    fn start_injection(&mut self, id: &str, friend: &str, frame: u64, party_before: Vec<u32>) {
        if self.offer_record.is_none() {
            eprintln!("trade: no offer record; cannot overwrite the received copies for {id}");
            return;
        }
        let Some(entry) = self.journal.latest(id).ok().flatten() else {
            eprintln!("trade: no journal entry for {id}; cannot inject the received bytes");
            return;
        };
        let received = match crate::trade::slot_from_hex(&entry.received_bytes) {
            Ok(bytes) => bytes,
            Err(err) => {
                eprintln!("trade: the committed received bytes for {id} are invalid: {err}");
                return;
            }
        };
        eprintln!("trade: in-game trade {id} committed; overwriting received copies with {} bytes", received.len());
        self.inject = Some(GameInject {
            started: frame,
            received,
            friend: friend.to_string(),
            trainer_name: ingame::TradeTrainerName::default(),
            seen_pids: Vec::new(),
            party_before,
            stable: ingame::StableCopies::default(),
        });
    }

    /// Overwrite every matching received copy in RAM while the game's trade screen runs.
    fn scan_injected(&mut self, emu: &mut Emulator, frame: u64) {
        self.override_trainer_name(emu, frame);
        let Some(inject) = self.inject.as_ref() else {
            return;
        };
        if frame.saturating_sub(inject.started) > SCAN_FRAMES {
            return;
        }
        let received = inject.received;
        let Some(offer) = self.offer_record else {
            return;
        };
        let writes = {
            let view = ram_view(emu);
            let planned = ingame::plan_received_writes(view.data, offer, &received);
            match self.inject.as_mut() {
                Some(inject) => inject.stable.filter(frame, view.data, planned),
                None => Vec::new(),
            }
        };
        for write in writes {
            let pid = ram_view(emu)
                .bytes_at(write.addr, 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            if let (Some(pid), Some(inject)) = (pid, self.inject.as_mut())
                && !inject.seen_pids.contains(&pid)
            {
                inject.seen_pids.push(pid);
            }
            match write_ram(emu, write.addr, &write.bytes) {
                Ok(()) => eprintln!("trade: overwrote received copy at 0x{:08X}", write.addr),
                Err(err) => eprintln!("trade: cannot overwrite 0x{:08X}: {err}", write.addr),
            }
        }
    }

    /// Write the friend's name into the game's trade trainer `PlayerInfo` once, inside the
    /// animation's scan window; a miss keeps the ROM name and never fails the trade.
    fn override_trainer_name(&mut self, emu: &mut Emulator, frame: u64) {
        let Some(expected) = self.expected_trainer_name.as_deref() else {
            return;
        };
        let Some(inject) = self.inject.as_mut() else {
            return;
        };
        let step = {
            let view = ram_view(emu);
            inject
                .trainer_name
                .step(frame, inject.started, view.data, expected, &inject.friend)
        };
        match step {
            TrainerNameStep::Wait => {}
            TrainerNameStep::KeepOriginal => {
                let candidates = {
                    let view = ram_view(emu);
                    crate::shared::ingame::trainer_name_candidates(view.data, expected)
                };
                eprintln!(
                    "trade: kept the ROM trade name {expected:?} in the animation (no unique trade-trainer PlayerInfo for the friend name {:?}; name fields: {candidates:?})",
                    inject.friend
                );
            }
            TrainerNameStep::Write(write) => {
                let friend = inject.friend.clone();
                let result = write_ram(emu, write.addr, &write.bytes).and_then(|()| {
                    let view = ram_view(emu);
                    let back = view
                        .bytes_at(write.addr, write.bytes.len())
                        .map(<[u8]>::to_vec);
                    if back.as_deref() == Some(write.bytes.as_slice()) {
                        Ok(())
                    } else {
                        Err("the written name did not read back".to_string())
                    }
                });
                match result {
                    Ok(()) => eprintln!(
                        "trade: the animation names {friend} (trade-trainer PlayerInfo at 0x{:08X})",
                        write.addr
                    ),
                    Err(err) => eprintln!(
                        "trade: kept the ROM trade name {expected:?} in the animation: cannot write the friend name {friend:?}: {err}"
                    ),
                }
            }
        }
    }

    /// Verify that the game left the received bytes in the chosen party slot, or fall back to
    /// step 1's executor raw write. Returns `true` when the reporter should re-read the game.
    fn try_verify(
        &mut self,
        emu: &mut Emulator,
        feed: &mut Option<Feed>,
        hub: &Hub,
        now: Duration,
        frame: u64,
        pending: &PendingVerify,
    ) -> bool {
        let Ok(Some(entry)) = self.journal.latest(&pending.id) else {
            eprintln!("trade: no journal entry for {}", pending.id);
            self.pending_verify = None;
            self.game_deferred.remove(&pending.id);
            return false;
        };
        if matches!(entry.phase, JournalPhase::Written | JournalPhase::Saved) {
            self.pending_verify = None;
            self.game_deferred.remove(&pending.id);
            return false;
        }
        // Judge the slot only once the game has finished with it (or it already holds the
        // received bytes): the party is still being updated right after the script ends.
        if let Ok(received) = crate::trade::slot_from_hex(&entry.received_bytes) {
            let slot = ingame::party_slot(ram_view(emu).data, self.layout, entry.slot);
            let settled = self
                .pending_verify
                .as_mut()
                .is_some_and(|pending| pending.settle.settled(slot.as_ref(), &received, frame));
            if !settled {
                return false;
            }
        }
        let zones = self.places.as_ref().map(|places| places as &dyn ZoneTable);
        let copies = self.offer_record.map(|offer| ingame::GameCopies {
            offer,
            pids: pending.seen_pids.clone(),
            party_before: pending.party_before.clone(),
        });
        let decision = {
            let view = ram_view(emu);
            ingame::decide_after_script(
                view.data,
                self.layout,
                &self.game_code,
                self.battle.as_ref(),
                zones,
                &entry,
                self.tables.as_ref(),
                copies.as_ref(),
            )
        };
        match decision {
            AfterScript::AlreadyWritten => {
                self.pending_verify = None;
                self.game_deferred.remove(&pending.id);
                false
            }
            AfterScript::MarkWritten { slot, .. } => match self
                .journal
                .mark(&pending.id, JournalPhase::Written)
            {
                Ok(()) => {
                    let effects = self.engine.mark_written(&pending.id, now);
                    self.apply_effects(emu, hub, effects, now);
                    eprintln!(
                        "trade: in-game trade {} left the received bytes in slot {slot}; marked written",
                        pending.id
                    );
                    self.pending_verify = None;
                    self.game_deferred.remove(&pending.id);
                    if let Some(feed) = feed.as_mut() {
                        feed.forget();
                    }
                    true
                }
                Err(err) => {
                    eprintln!("trade: cannot mark {} written: {err}", pending.id);
                    false
                }
            },
            AfterScript::Fallback(plan) => {
                let result = {
                    let mut ram = RealRam { emu: &mut *emu };
                    executor::execute(&self.journal, &entry, &plan, &mut ram)
                };
                match result {
                    Ok(()) => {
                        let effects = self.engine.mark_written(&pending.id, now);
                        self.apply_effects(emu, hub, effects, now);
                        eprintln!(
                            "trade: in-game fallback wrote {} into slot {} at 0x{:08X}",
                            pending.id, plan.slot, plan.addr
                        );
                        self.pending_verify = None;
                        self.game_deferred.remove(&pending.id);
                        if let Some(feed) = feed.as_mut() {
                            feed.forget();
                        }
                        true
                    }
                    Err(err) => {
                        eprintln!("trade: in-game fallback write for {} failed: {err}", pending.id);
                        let effects = self.engine.fail(
                            &pending.id,
                            format!("the trade could not be written: {err}"),
                            now,
                        );
                        self.apply_effects(emu, hub, effects, now);
                        self.pending_verify = None;
                        self.game_deferred.remove(&pending.id);
                        false
                    }
                }
            }
            AfterScript::Wait(_reason) => false,
            AfterScript::Blocked(err) => {
                let effects = self.engine.block(&pending.id, err, now);
                self.apply_effects(emu, hub, effects, now);
                false
            }
            AfterScript::Refuse(err) => {
                eprintln!("trade: in-game trade {} refused: {err}", pending.id);
                let effects = self.engine.fail(&pending.id, err, now);
                self.apply_effects(emu, hub, effects, now);
                self.pending_verify = None;
                self.game_deferred.remove(&pending.id);
                false
            }
        }
    }

    /// One tick of the emulator loop. Returns `true` when the reporter should re-read the game.
    pub fn pump(
        &mut self,
        emu: &mut Emulator,
        feed: &mut Option<Feed>,
        hub: &Hub,
        relay_texts: &[String],
        frame: u64,
        friend_present: &dyn Fn(&str) -> bool,
    ) -> bool {
        let now = self.started.elapsed();
        let mut refresh = false;

        if let Some(pids) = executor::party_pids(ram_view(emu).data, self.layout) {
            self.engine.set_party_pids(&pids);
        }
        for text in relay_texts {
            if let net::Incoming::Trade(trade) = net::classify_incoming(text) {
                self.handle_relay(trade, emu, hub, now);
            }
        }
        if let Some(inbox) = &self.inbox {
            for request in inbox.requests() {
                let (result, effects) = self.handle_action(request.action, emu, feed.as_ref(), now);
                self.apply_effects(emu, hub, effects, now);
                if let Some(reply) = request.reply {
                    let _ = reply.send(result);
                }
            }
        }
        let effects = self.engine.tick(now);
        self.apply_effects(emu, hub, effects, now);
        refresh |= self.run_game_bridge(emu, feed, hub, frame, now, friend_present);

        let zones = self.places.as_ref().map(|p| p as &dyn ZoneTable);
        let stable = self.stable.observe(
            frame,
            ram_view(emu).data,
            self.layout,
            &self.game_code,
            self.battle.as_ref(),
            zones,
        );
        if stable {
            if self.enforcer.due(frame) {
                refresh |= self.enforce(emu, feed, hub, now);
            }
            refresh |= self.execute_confirmed(emu, feed, hub, now);
            self.publish_recovery(emu, hub);
        }
        let settled = self.save_gate.settle(frame);
        if !settled.is_empty() {
            self.settle_saved(emu, settled, hub);
        }

        let pages = hub.page_count();
        if pages != self.pages_seen {
            self.pages_seen = pages;
            let trades: Vec<Value> = self.engine.views().iter().map(TradeView::json).collect();
            hub.publish_text(json!({ "type": "trades", "trades": trades }).to_string());
        }
        refresh
    }

    /// The battery save file the `Saver` just wrote, or `None` when unreadable.
    fn read_save_file(&self) -> Option<Vec<u8>> {
        let path = self.save_path.as_ref()?;
        match std::fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(err) => {
                eprintln!("trade: cannot read {} for the save check: {err}", path.display());
                None
            }
        }
    }

    /// A battery-save write reached disk: record which unsaved entries of this save are in the
    /// right party state now, and let the settle window decide later whether the save is final.
    pub fn on_battery_save(&mut self, emu: &Emulator, frame: u64) {
        let identity = self.current_identity(emu);
        let all_entries = match self.journal.entries() {
            Ok(entries) => entries,
            Err(err) => {
                eprintln!("trade: cannot read the journal on save: {err}");
                return;
            }
        };
        let entries = match &identity {
            Some(identity) => entries_for_save(&all_entries, identity),
            None => Vec::new(),
        };
        let save_bytes = self.read_save_file();
        let mut eligible = Vec::new();
        for entry in entries.into_iter().filter(|entry| {
            matches!(
                entry.phase,
                JournalPhase::Committed | JournalPhase::Written
            ) && identity.as_ref().is_some_and(|identity| {
                !executor::is_superseded(&all_entries, identity, entry)
            })
        }) {
            let Some(bytes) = save_bytes.as_ref() else {
                break;
            };
            match executor::save_eligible(bytes, &entry) {
                SaveVerdict::Eligible => eligible.push(entry.id),
                SaveVerdict::Ineligible => {}
                SaveVerdict::NotSettled => eprintln!(
                    "trade: {} waits: the flushed save's party mirror does not agree yet",
                    entry.id
                ),
            }
        }
        eprintln!(
            "trade: battery save written at frame {frame}; waiting {SAVE_SETTLE_FRAMES} frames for it to settle ({} eligible)",
            eligible.len()
        );
        self.save_gate.on_write(frame, eligible);
    }

    /// After the settle window with no further battery-save write, mark the eligible entries saved
    /// if the party still holds the received PID and not the given PID.
    fn settle_saved(&mut self, emu: &Emulator, ids: Vec<String>, hub: &Hub) {
        let identity = self.current_identity(emu);
        let entries = match self.journal.entries() {
            Ok(entries) => entries,
            Err(err) => {
                eprintln!("trade: cannot read the journal on settle: {err}");
                return;
            }
        };
        let save_bytes = self.read_save_file();
        for id in ids {
            let Some(entry) = entries.iter().find(|entry| {
                entry.id == id
                    && matches!(
                        entry.phase,
                        JournalPhase::Committed | JournalPhase::Written
                    )
                    && identity
                        .as_ref()
                        .is_none_or(|identity| identity.matches(&entry.save))
            }) else {
                continue;
            };
            let active = identity.clone().unwrap_or_else(|| entry.save.clone());
            if executor::is_superseded(&entries, &active, entry) {
                continue;
            }
            let Some(bytes) = save_bytes.as_ref() else {
                eprintln!("trade: {id} not marked saved: the save file is not readable");
                continue;
            };
            match executor::save_eligible(bytes, entry) {
                SaveVerdict::Eligible => {
                    for settled_id in executor::chain_settled_ids(&entries, &active, entry) {
                        match self.journal.mark(&settled_id, JournalPhase::Saved) {
                            Ok(()) => {
                                // A trade recovered from the journal is not live in the engine:
                                // close its card here, the engine only reports its own trades.
                                let live = self.engine.has_trade(&settled_id);
                                let effects = self.engine.mark_saved(&settled_id);
                                self.apply_effects(emu, hub, effects, self.started.elapsed());
                                if !live {
                                    self.publish_saved_entry(emu, hub, &settled_id);
                                }
                                eprintln!(
                                    "trade: saved {settled_id} after the battery save settled"
                                );
                            }
                            Err(err) => {
                                eprintln!("trade: cannot mark {settled_id} saved: {err}")
                            }
                        }
                    }
                }
                SaveVerdict::Ineligible => eprintln!(
                    "trade: {id} not marked saved: the flushed save does not hold the received PID without the given one"
                ),
                SaveVerdict::NotSettled => eprintln!(
                    "trade: {id} not marked saved: the flushed save's party mirror does not agree yet"
                ),
            }
        }
    }

    /// The save identity of this session, cached once computed. Part B replaces the underlying
    /// `identity::save_identity` with the trainer block.
    fn current_identity(&mut self, emu: &Emulator) -> Option<SaveIdentity> {
        if self.identity.is_none() {
            self.identity =
                identity::save_identity(self.save_path.as_deref(), ram_view(emu).data);
        }
        self.identity.clone()
    }

    fn handle_relay(&mut self, trade: RelayTrade, emu: &Emulator, hub: &Hub, now: Duration) {
        match trade {
            RelayTrade::From { from, body } => {
                let effects = self.engine.receive(&from, &body, now);
                self.apply_effects(emu, hub, effects, now);
            }
            RelayTrade::Undelivered { player, body } => {
                // A lost `to` message is tolerated: the protocol resends until an ack or timeout.
                eprintln!("trade: the relay could not deliver to {player}: {body}");
            }
        }
    }

    fn handle_action(
        &mut self,
        action: Action,
        emu: &Emulator,
        feed: Option<&Feed>,
        now: Duration,
    ) -> (Result<(), String>, Vec<Effect>) {
        match action {
            Action::Offer { id, to, slot } => match self.mon_at(emu, feed, slot) {
                Ok(mon) => match self.engine.offer(id, to, mon, now) {
                    Ok(effects) => (Ok(()), effects),
                    Err(err) => {
                        eprintln!("trade: offer refused: {err}");
                        (Err(err), Vec::new())
                    }
                },
                Err(err) => (Err(err), Vec::new()),
            },
            Action::Answer { id, slot } => match slot {
                Some(slot) => match self.mon_at(emu, feed, slot) {
                    Ok(mon) => match self.engine.answer(&id, mon, now) {
                        Ok(effects) => (Ok(()), effects),
                        Err(err) => {
                            eprintln!("trade: answer {id} refused: {err}");
                            (Err(err), Vec::new())
                        }
                    },
                    Err(err) => {
                        eprintln!("trade: answer {id} refused: {err}");
                        (Err(err), Vec::new())
                    }
                },
                None => match self.engine.decline(&id, now) {
                    Ok(effects) => (Ok(()), effects),
                    Err(err) => {
                        eprintln!("trade: decline {id} refused: {err}");
                        (Err(err), Vec::new())
                    }
                },
            },
            Action::Confirm { id } => match self.engine.confirm(&id, now) {
                Ok(effects) => (Ok(()), effects),
                Err(err) => {
                    eprintln!("trade: confirm {id} refused: {err}");
                    (Err(err), Vec::new())
                }
            },
            Action::Cancel { id } => match self.engine.cancel(&id, now) {
                Ok(effects) => (Ok(()), effects),
                Err(err) => {
                    eprintln!("trade: cancel {id} refused: {err}");
                    (Err(err), Vec::new())
                }
            },
        }
    }

    /// Build the `<mon>` object and raw slot for one of this player's party slots.
    fn mon_at(&self, emu: &Emulator, feed: Option<&Feed>, slot: u8) -> Result<Mon, String> {
        if usize::from(slot) >= protocol::SLOT_COUNT {
            return Err(format!("slot {slot} is not a party slot (0-5)"));
        }
        let feed = feed.ok_or("the game's state is not being read")?;
        let party = feed
            .latest_party()
            .ok_or("the game's party has not been read yet")?;
        let entries = party.as_array().ok_or("the game's party is not readable")?;
        let entry = entries
            .get(usize::from(slot))
            .ok_or_else(|| format!("there is no Pokémon in slot {slot}"))?
            .clone();
        let view = ram_view(emu);
        let dump = ram::read_party(&view, self.layout)
            .map_err(|err| format!("the party is not readable: {}", ram::describe_error(err)))?;
        if dump.count == 0
            || dump.count > ram::PARTY_SLOT_COUNT as u32
            || u32::from(slot) >= dump.count
        {
            return Err(format!("there is no Pokémon in slot {slot}"));
        }
        let bytes = dump.slots[usize::from(slot)];
        let pid = executor::pid_of(&bytes).ok_or("the party slot has no PID")?;
        if let Some(key_pid) = mon_key_pid(&entry)
            && key_pid != pid
        {
            return Err("the game's party reading is out of date; try again".to_string());
        }
        let mut json = entry;
        json["slot"] = json!(slot);
        Ok(Mon {
            slot,
            pid,
            json,
            bytes: Some(bytes),
        })
    }

    /// Journal a trade as `prepared` durably before its data is acknowledged.
    fn prepare_trade(&mut self, emu: &Emulator, job: &WriteJob) -> Result<(), String> {
        let identity = self
            .current_identity(emu)
            .ok_or("the save identity is not readable")?;
        let entry = Entry::prepared(job, identity);
        self.journal.ensure_prepared(&entry)?;
        Ok(())
    }

    /// Run effects, handing durable journal writes (prepared, committed, aborted) in order before
    /// the engine continues.
    fn apply_effects(&mut self, emu: &Emulator, hub: &Hub, effects: Vec<Effect>, now: Duration) {
        let mut queue: VecDeque<Effect> = effects.into_iter().collect();
        while let Some(effect) = queue.pop_front() {
            match effect {
                Effect::Prepare(job) => match self.prepare_trade(emu, &job) {
                    Ok(()) => {
                        self.engine.note_journaled(std::iter::once(job.id.clone()));
                        let next = self.engine.prepared(&job.id, now);
                        queue.extend(next);
                    }
                    Err(err) => {
                        eprintln!("trade: cannot prepare {}: {err}", job.id);
                        let next = self.engine.fail(
                            &job.id,
                            format!("could not record the trade before acknowledging: {err}"),
                            now,
                        );
                        queue.extend(next);
                    }
                },
                Effect::Commit(id) => match self.journal.mark(&id, JournalPhase::Committed) {
                    Ok(()) => {
                        self.game_committed.insert(id.clone());
                        let active = self.engine.has_trade(&id);
                        let next = self.engine.journal_committed(&id, now);
                        queue.extend(next);
                        if !active {
                            self.publish_recovered_entry(emu, hub, &id);
                        }
                    }
                    Err(err) => eprintln!("trade: cannot journal committed for {id}: {err}"),
                },
                Effect::Abort { id, job } => {
                    let result = if self
                        .journal
                        .latest(&id)
                        .ok()
                        .flatten()
                        .is_some()
                    {
                        self.journal.mark(&id, JournalPhase::Aborted)
                    } else if let Some(job) = job {
                        match self.current_identity(emu) {
                            Some(identity) => {
                                self.journal.append(&Entry::aborted(&job, identity))
                            }
                            None => Err("the save identity is not readable".to_string()),
                        }
                    } else {
                        Err("no journal entry to abort".to_string())
                    };
                    match result {
                        Ok(()) => {
                            let active = self.engine.has_trade(&id);
                            let next = self.engine.journal_aborted(&id, now);
                            queue.extend(next);
                            if !active {
                                self.publish_aborted_entry(emu, hub, &id);
                            }
                        }
                        Err(err) => eprintln!("trade: cannot journal aborted for {id}: {err}"),
                    }
                }
                Effect::Page(view) => {
                    hub.publish_text(
                        json!({ "type": "trade", "trade": view.json() }).to_string(),
                    );
                }
                Effect::Relay { to, body } => {
                    if let Some(relay) = &self.relay {
                        relay.send_raw(net::to_message(&to, body));
                    }
                }
            }
        }
    }

    fn publish_recovered_entry(&mut self, emu: &Emulator, hub: &Hub, id: &str) {
        let Some(identity) = self.current_identity(emu) else {
            return;
        };
        let Ok(entries) = self.journal.entries() else {
            return;
        };
        let Some(entry) = entries.iter().find(|entry| entry.id == id).cloned() else {
            return;
        };
        if executor::is_superseded(&entries, &identity, &entry) {
            return;
        }
        let Some(pids) = executor::party_pids(ram_view(emu).data, self.layout) else {
            return;
        };
        if let Some(trade) = recovery::recovery_trades(
            std::slice::from_ref(&entry),
            &identity,
            &pids,
            self.tables.as_ref(),
        )
        .into_iter()
        .next()
        {
            hub.publish_text(json!({ "type": "trade", "trade": trade }).to_string());
        }
    }

    fn publish_saved_entry(&mut self, emu: &Emulator, hub: &Hub, id: &str) {
        let Ok(Some(entry)) = self.journal.latest(id) else {
            return;
        };
        let Some(pids) = executor::party_pids(ram_view(emu).data, self.layout) else {
            return;
        };
        let trade = recovery::saved_trade(&entry, &pids, self.tables.as_ref());
        hub.publish_text(json!({ "type": "trade", "trade": trade }).to_string());
    }

    fn publish_aborted_entry(&mut self, emu: &Emulator, hub: &Hub, id: &str) {
        let Ok(Some(entry)) = self.journal.latest(id) else {
            return;
        };
        let Some(pids) = executor::party_pids(ram_view(emu).data, self.layout) else {
            return;
        };
        let trade = recovery::aborted_trade(&entry, &pids, self.tables.as_ref());
        hub.publish_text(json!({ "type": "trade", "trade": trade }).to_string());
    }

    /// Publish Binder reminders from the journal once the session is in a stable overworld.
    fn publish_recovery(&mut self, emu: &Emulator, hub: &Hub) {
        if self.recovery_done {
            return;
        }
        let Some(identity) = self.current_identity(emu) else {
            return;
        };
        let entries = match self.journal.entries() {
            Ok(entries) => entries,
            Err(err) => {
                eprintln!("trade: cannot read the journal for recovery: {err}");
                return;
            }
        };
        let Some(pids) = executor::party_pids(ram_view(emu).data, self.layout) else {
            return;
        };
        for trade in
            recovery::recovery_trades(&entries, &identity, &pids, self.tables.as_ref())
        {
            if let Some(id) = trade.get("id").and_then(Value::as_str)
                && self.engine.has_trade(id)
            {
                continue;
            }
            hub.publish_text(json!({ "type": "trade", "trade": trade }).to_string());
        }
        self.recovery_done = true;
    }

    fn execute_confirmed(
        &mut self,
        emu: &mut Emulator,
        feed: &mut Option<Feed>,
        hub: &Hub,
        now: Duration,
    ) -> bool {
        let jobs: Vec<WriteJob> = self
            .engine
            .pending_writes()
            .into_iter()
            .filter(|job| !self.game_deferred.contains(&job.id))
            .collect();
        if jobs.is_empty() {
            return false;
        }
        let identity = self.current_identity(emu);
        let mut refresh = false;
        for job in jobs {
            if let Ok(entries) = self.journal.entries()
                && let Some(entry) = entries.iter().find(|entry| entry.id == job.id).cloned()
            {
                let active = identity.as_ref().unwrap_or(&entry.save);
                if executor::is_superseded(&entries, active, &entry) {
                    refresh |= self.close_superseded(emu, hub, &entry, now);
                    continue;
                }
            }
            let plan = {
                let view = ram_view(emu);
                executor::plan_write(
                    view.data,
                    self.layout,
                    &self.game_code,
                    self.battle.as_ref(),
                    self.places.as_ref().map(|p| p as &dyn ZoneTable),
                    &job,
                    self.tables.as_ref(),
                )
            };
            match plan {
                Plan::Wait(_) => {}
                Plan::Blocked(err) => {
                    let effects = self.engine.block(&job.id, err, now);
                    self.apply_effects(emu, hub, effects, now);
                }
                Plan::Refuse(err) => {
                    let effects = self.engine.fail(&job.id, err, now);
                    self.apply_effects(emu, hub, effects, now);
                }
                Plan::Ready(plan) => {
                    let Some(save_identity) = identity.as_ref() else {
                        let effects = self.engine.fail(
                            &job.id,
                            "the save identity is not readable; cannot write".to_string(),
                            now,
                        );
                        self.apply_effects(emu, hub, effects, now);
                        continue;
                    };
                    let entry = match self.journal.latest(&job.id) {
                        Ok(Some(entry)) => entry,
                        Ok(None) => {
                            let effects = self.engine.fail(
                                &job.id,
                                "the trade is not durably committed in the journal".to_string(),
                                now,
                            );
                            self.apply_effects(emu, hub, effects, now);
                            continue;
                        }
                        Err(err) => {
                            let effects = self.engine.fail(
                                &job.id,
                                format!("cannot read the journal: {err}"),
                                now,
                            );
                            self.apply_effects(emu, hub, effects, now);
                            continue;
                        }
                    };
                    if entry.phase != JournalPhase::Committed
                        || !save_identity.matches(&entry.save)
                        || entry.partner != job.partner
                        || entry.slot != job.slot
                        || entry.given_pid != job.given_pid
                        || entry.given_bytes != super::super::trade::hex_encode(&job.given_bytes)
                        || entry.received_pid != job.received_pid
                        || entry.received_bytes
                            != super::super::trade::hex_encode(&job.received_bytes)
                        || entry.received_slot != job.received_slot
                        || entry.role != job.role.as_str()
                    {
                        let effects = self.engine.fail(
                            &job.id,
                            "the committed journal record does not match this trade".to_string(),
                            now,
                        );
                        self.apply_effects(emu, hub, effects, now);
                        continue;
                    }
                    let result = {
                        let mut ram = RealRam { emu: &mut *emu };
                        executor::execute(&self.journal, &entry, &plan, &mut ram)
                    };
                    match result {
                        Ok(()) => {
                            eprintln!(
                                "trade: wrote {} into slot {} at 0x{:08X}",
                                job.id, plan.slot, plan.addr
                            );
                            let effects = self.engine.mark_written(&job.id, now);
                            self.apply_effects(emu, hub, effects, now);
                            if let Some(feed) = feed.as_mut() {
                                feed.forget();
                            }
                            refresh = true;
                        }
                        Err(err) => {
                            eprintln!("trade: cannot write {}: {err}", job.id);
                            let effects = self.engine.fail(
                                &job.id,
                                format!("the trade could not be written: {err}"),
                                now,
                            );
                            self.apply_effects(emu, hub, effects, now);
                        }
                    }
                }
            }
        }
        refresh
    }

    fn enforce(
        &mut self,
        emu: &mut Emulator,
        feed: &mut Option<Feed>,
        hub: &Hub,
        now: Duration,
    ) -> bool {
        let Some(identity) = self.current_identity(emu) else {
            return false;
        };
        let entries = match self.journal.entries() {
            Ok(entries) => entries,
            Err(err) => {
                eprintln!("trade: cannot read the journal: {err}");
                return false;
            }
        };
        let mut refresh = false;
        let mut candidates: Vec<Entry> = Vec::new();
        for entry in entries_for_save(&entries, &identity) {
            if !matches!(
                entry.phase,
                JournalPhase::Committed | JournalPhase::Written
            ) {
                continue;
            }
            if executor::is_superseded(&entries, &identity, &entry) {
                refresh |= self.close_superseded(emu, hub, &entry, now);
                continue;
            }
            if self.engine.awaiting_protocol_write(&entry.id) {
                continue;
            }
            candidates.push(entry);
        }
        for entry in candidates {
            if entry.phase == JournalPhase::Committed {
                let pids = executor::party_pids(ram_view(emu).data, self.layout).unwrap_or_default();
                if pids.contains(&entry.received_pid) {
                    if self.duplicate_notified.insert(entry.id.clone()) {
                        self.publish_recovered_entry(emu, hub, &entry.id);
                    }
                    continue;
                }
                self.duplicate_notified.remove(&entry.id);
            }
            let plan = executor::reconcile_chain_plan(
                ram_view(emu).data,
                self.layout,
                &entries,
                &identity,
                &entry,
                self.tables.as_ref(),
            );
            match plan {
                Ok(Some(plan)) => {
                    let result = {
                        let mut ram = RealRam { emu: &mut *emu };
                        ram.write(plan.addr, &plan.bytes).and_then(|()| {
                            let back = ram.read(plan.addr, plan.bytes.len());
                            if back.as_deref() == Some(plan.bytes.as_slice()) {
                                Ok(())
                            } else {
                                Err("the written slot did not read back as written".to_string())
                            }
                        })
                    };
                    match result {
                        Ok(()) => {
                            if entry.phase != JournalPhase::Written
                                && let Err(err) =
                                    self.journal.mark(&entry.id, JournalPhase::Written)
                            {
                                eprintln!(
                                    "trade: enforced {} but cannot mark it written: {err}",
                                    entry.id
                                );
                            }
                            eprintln!("trade: enforced {} at 0x{:08X}", entry.id, plan.addr);
                            if let Some(feed) = feed.as_mut() {
                                feed.forget();
                            }
                            refresh = true;
                        }
                        Err(err) => {
                            eprintln!("trade: enforce {} failed: {err}", entry.id);
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!("trade: enforce {} skipped: {err}", entry.id);
                }
            }
        }
        refresh
    }

    /// Close the Binder card of an earlier link: a live written trade finishes like a saved one, a
    /// live in-doubt trade is failed, and a recovered card is closed once with a saved page.
    fn close_superseded(
        &mut self,
        emu: &Emulator,
        hub: &Hub,
        entry: &Entry,
        now: Duration,
    ) -> bool {
        if self.engine.has_trade(&entry.id) {
            let mut effects = self.engine.mark_saved(&entry.id);
            if effects.is_empty() {
                effects = self
                    .engine
                    .fail(&entry.id, executor::SUPERSEDED_ERROR.to_string(), now);
            }
            if effects.is_empty() {
                return false;
            }
            self.apply_effects(emu, hub, effects, now);
            return true;
        }
        if !self.superseded_notified.insert(entry.id.clone()) {
            return false;
        }
        let Some(pids) = executor::party_pids(ram_view(emu).data, self.layout) else {
            return false;
        };
        let trade = recovery::saved_trade(entry, &pids, self.tables.as_ref());
        hub.publish_text(json!({ "type": "trade", "trade": trade }).to_string());
        true
    }
}

/// The PID in a `<mon>`'s `key` (`pid-tid-sid`, with any clone suffix after it).
fn mon_key_pid(mon: &Value) -> Option<u32> {
    let key = mon.get("key").and_then(Value::as_str)?;
    let head = key.split('-').next()?;
    u32::from_str_radix(head, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pid_comes_from_the_mon_key() {
        assert_eq!(
            mon_key_pid(&json!({ "key": "00000abc-7-9" })),
            Some(0xabc)
        );
        assert_eq!(
            mon_key_pid(&json!({ "key": "00000abc-7-9~2" })),
            Some(0xabc),
            "a clone suffix keeps the PID"
        );
        assert_eq!(mon_key_pid(&json!({})), None);
    }
}
