//! The pure write and reconcile plans: the safe-state gate, the own-slot check, the journal-before-
//! write ordering and the verified read-back. The emulator thread turns these into RAM writes.

use serde_json::Value;

use super::identity::{SaveIdentity, entries_for_save};
use super::journal::{Entry, Journal, JournalPhase};
use super::protocol::WriteJob;
use super::validate;
use crate::emu::ram::{self, PartyLayout, RamSource, RamView};

/// The ROM's zone-name table (the reporter's `Places`): a zone id is in the field only when the
/// table names it.
pub trait ZoneTable {
    fn names(&self, zone: u16) -> bool;
}

impl ZoneTable for ryu_core::places::Places {
    fn names(&self, zone: u16) -> bool {
        self.name(zone).is_some()
    }
}

/// Access to DS main RAM for one verified write (the emulator, or a test's fake RAM).
pub trait RamAccess {
    fn write(&mut self, addr: u32, bytes: &[u8]) -> Result<(), String>;
    fn read(&self, addr: u32, len: usize) -> Option<Vec<u8>>;
}

/// One exact primary-slot write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WritePlan {
    pub addr: u32,
    pub slot: u8,
    pub bytes: Vec<u8>,
}

/// What to do with a confirmed trade right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Safe to write now.
    Ready(WritePlan),
    /// Not safe yet (battle, not in the overworld, party not readable); try again later.
    Wait(String),
    /// This trade cannot be written safely; fail it with this error.
    Refuse(String),
    /// The write is paused until the player resolves a duplicate (the received PID is already in
    /// the party); keep the trade committed and retry later.
    Blocked(String),
}

/// The page's error text while a would-be received Pokémon is already in the party.
pub const DUPLICATE_ERROR: &str =
    "A Pokémon you would receive is already in your party; resolve the duplicate to finish the trade.";

/// The page's error text for a trade superseded by a later trade of the Pokémon it received.
pub const SUPERSEDED_ERROR: &str =
    "This trade was superseded by a later trade of the same Pokémon.";

/// The PID at the front of a raw party slot.
pub fn pid_of(slot: &[u8]) -> Option<u32> {
    let bytes = slot.get(0..4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The PIDs of the active party slots, or `None` when the party is not readable.
#[must_use]
pub fn party_pids(ram: &[u8], layout: PartyLayout) -> Option<Vec<u32>> {
    let view = RamView::new(ram, RamSource::MemoryMap);
    let dump = ram::read_party(&view, layout).ok()?;
    if !(1..=6).contains(&dump.count) {
        return None;
    }
    let active = usize::try_from(dump.count).ok()?.min(ram::PARTY_SLOT_COUNT);
    dump.slots[..active].iter().map(|slot| pid_of(slot)).collect()
}

/// Boundless Black 2 (`IMWE`) is the only ROM trades support until another layout is measured.
const TRADE_GAME_CODE: &[u8] = b"IMWE";
/// Overlay 80 signature in DS main RAM while the field is loaded.
const OVERLAY80_AT: u32 = 0x021E_A860;
const OVERLAY80_SIG: [u8; 32] = [
    0x01, 0x60, 0x70, 0x47, 0x00, 0x4B, 0x18, 0x47, 0x61, 0xA8, 0x1E, 0x02, 0x70, 0xB5, 0x84,
    0xB0, 0x05, 0x1C, 0x29, 0x89, 0x1D, 0x48, 0x60, 0xF6, 0xDB, 0xF8, 0x04, 0x1C, 0xA8, 0x69,
    0x2C, 0xF6,
];
/// X-menu marker byte: `0x16` while the X menu is open.
const X_MENU_AT: u32 = 0x0223_3B0C;
const X_MENU_OPEN: u8 = 0x16;
/// Overlay 165 signature (party menu).
const PARTY_OVERLAY_AT: u32 = 0x0219_9A00;
const PARTY_OVERLAY_SIG: [u8; 32] = [
    0xF8, 0xB5, 0x0D, 0x1C, 0x06, 0x1C, 0x28, 0x68, 0x14, 0x1C, 0x00, 0x28, 0x02, 0xD0, 0x01,
    0x28, 0x14, 0xD0, 0x1A, 0xE0, 0x03, 0x22, 0x01, 0x20, 0x17, 0x21, 0x12, 0x04, 0x01, 0x27,
    0xA0, 0xF6,
];
/// Overlay 142 signature (bag).
const BAG_OVERLAY_AT: u32 = 0x0219_98C0;
const BAG_OVERLAY_SIG: [u8; 32] = [
    0x02, 0x1C, 0x04, 0x48, 0x04, 0x4B, 0x11, 0x50, 0x23, 0x21, 0x89, 0x01, 0x50, 0x58, 0x09,
    0x1D, 0x51, 0x58, 0x18, 0x47, 0xFC, 0x04, 0x00, 0x00, 0xB5, 0xDE, 0x03, 0x02, 0x02, 0x4A,
    0x03, 0x49,
];

/// The per-frame state signature: a readable party (pointer and count), the positive in-field
/// signal (overlay 80 loaded, battle off, outer zone named by the ROM table, no X/party/bag menu),
/// and the zone id. `StableGate` and `safe_to_write` both read it; any other game code is refused.
pub(super) fn frame_state(
    ram: &[u8],
    layout: PartyLayout,
    game_code: &[u8],
    battle: Option<&ryu_core::battle::BattleFlag>,
    zones: Option<&dyn ZoneTable>,
) -> Result<(u32, u32, u16), String> {
    if game_code != TRADE_GAME_CODE {
        return Err(format!(
            "trades are only supported on Boundless Black 2 (IMWE), not {:?}",
            String::from_utf8_lossy(game_code)
        ));
    }
    let view = RamView::new(ram, RamSource::MemoryMap);
    let dump = ram::read_party(&view, layout)
        .map_err(|err| format!("the party is not readable: {}", ram::describe_error(err)))?;
    if !(1..=6).contains(&dump.count) {
        return Err(format!("the party count {} is not usable", dump.count));
    }
    let overlay80 = view
        .bytes_at(OVERLAY80_AT, 32)
        .ok_or("the field overlay signature is outside main RAM")?;
    if overlay80 != OVERLAY80_SIG {
        return Err("the game is not in the field (overlay 80 is not loaded)".to_string());
    }
    let flag = battle.ok_or("the battle state is unknown for this ROM")?;
    match ryu_core::battle::in_battle(ram, flag) {
        Some(false) => {}
        Some(true) => return Err("the game is in a battle".to_string()),
        None => return Err("the game's battle state is not readable".to_string()),
    }
    let x_menu = view
        .bytes_at(X_MENU_AT, 1)
        .and_then(|bytes| bytes.first().copied())
        .ok_or("the X-menu marker is outside main RAM")?;
    if x_menu == X_MENU_OPEN {
        return Err("a menu is open (X menu)".to_string());
    }
    let party = view
        .bytes_at(PARTY_OVERLAY_AT, 32)
        .ok_or("the party-menu overlay is outside main RAM")?;
    if party == PARTY_OVERLAY_SIG {
        return Err("a menu is open (party menu)".to_string());
    }
    let bag = view
        .bytes_at(BAG_OVERLAY_AT, 32)
        .ok_or("the bag overlay is outside main RAM")?;
    if bag == BAG_OVERLAY_SIG {
        return Err("a menu is open (bag)".to_string());
    }
    let zone = ryu_core::progress::zone(ram, game_code)
        .ok_or("the game is not in the overworld yet")?;
    let zones = zones.ok_or("the ROM's zone table is not readable")?;
    if !zones.names(zone) {
        return Err(format!(
            "zone {zone} is not named by the ROM's zone table (not in the field)"
        ));
    }
    Ok((dump.ptr, dump.count, zone))
}

/// The write gate: readable party, overworld (field set up), and known not to be in a battle.
pub fn safe_to_write(
    ram: &[u8],
    layout: PartyLayout,
    game_code: &[u8],
    battle: Option<&ryu_core::battle::BattleFlag>,
    zones: Option<&dyn ZoneTable>,
) -> Result<(), String> {
    frame_state(ram, layout, game_code, battle, zones).map(|_| ())
}

/// Decide whether a confirmed trade may be written now.
pub fn plan_write(
    ram: &[u8],
    layout: PartyLayout,
    game_code: &[u8],
    battle: Option<&ryu_core::battle::BattleFlag>,
    zones: Option<&dyn ZoneTable>,
    job: &WriteJob,
    tables: Option<&Value>,
) -> Plan {
    if let Err(err) = validate::validate_received(&job.received_bytes, job.received_pid, tables) {
        return Plan::Refuse(format!("the received Pokémon is not usable: {err}"));
    }
    if game_code != TRADE_GAME_CODE {
        return Plan::Refuse(
            "trades are only supported on Boundless Black 2 (IMWE)".to_string(),
        );
    }
    if battle.is_none() {
        return Plan::Refuse("cannot tell whether the game is in a battle".to_string());
    }
    if let Err(reason) = safe_to_write(ram, layout, game_code, battle, zones) {
        return Plan::Wait(reason);
    }
    let view = RamView::new(ram, RamSource::MemoryMap);
    let Ok(dump) = ram::read_party(&view, layout) else {
        return Plan::Wait("the party is not readable".to_string());
    };
    let active = usize::try_from(dump.count).unwrap_or(0).min(ram::PARTY_SLOT_COUNT);
    if (0..active).any(|i| pid_of(&dump.slots[i]) == Some(job.received_pid)) {
        return Plan::Blocked(DUPLICATE_ERROR.to_string());
    }
    let slot = usize::from(job.slot);
    if slot >= ram::PARTY_SLOT_COUNT || u32::try_from(slot).is_ok_and(|s| s >= dump.count) {
        return Plan::Refuse(format!(
            "your offered Pokémon is no longer in slot {}",
            job.slot
        ));
    }
    let held = dump.slots[slot];
    if pid_of(&held) != Some(job.given_pid) {
        return Plan::Refuse(format!(
            "your offered Pokémon is no longer in slot {}",
            job.slot
        ));
    }
    let Some(addr) = dump
        .ptr
        .checked_add(layout.slots_offset)
        .and_then(|base| base.checked_add(u32::from(job.slot) * ram::PARTY_SLOT_LEN as u32))
    else {
        return Plan::Refuse("the party slot address overflows".to_string());
    };
    Plan::Ready(WritePlan {
        addr,
        slot: job.slot,
        bytes: job.received_bytes.to_vec(),
    })
}

/// Write the bytes of a trade whose `committed` record is durably in the journal, read them back,
/// then mark the journal written. A trade with no durable committed record is refused before RAM is
/// touched.
pub fn execute<R: RamAccess>(
    journal: &Journal,
    entry: &Entry,
    plan: &WritePlan,
    ram: &mut R,
) -> Result<(), String> {
    let latest = journal
        .latest(&entry.id)?
        .ok_or_else(|| format!("no prepared journal record for {}", entry.id))?;
    if latest.phase != JournalPhase::Committed {
        return Err(format!(
            "the journal record for {} is not committed",
            entry.id
        ));
    }
    if latest.partner != entry.partner
        || latest.slot != entry.slot
        || latest.given_pid != entry.given_pid
        || latest.given_bytes != entry.given_bytes
        || latest.received_pid != entry.received_pid
        || latest.received_bytes != entry.received_bytes
        || latest.received_slot != entry.received_slot
        || latest.role != entry.role
        || latest.save != entry.save
    {
        return Err(format!(
            "the journal record for {} does not match this trade",
            entry.id
        ));
    }
    ram.write(plan.addr, &plan.bytes)?;
    let back = ram
        .read(plan.addr, plan.bytes.len())
        .ok_or_else(|| format!("the written slot at 0x{:08X} could not be read back", plan.addr))?;
    if back != plan.bytes {
        return Err(format!(
            "the written slot at 0x{:08X} did not read back as written",
            plan.addr
        ));
    }
    journal.mark(&entry.id, JournalPhase::Written)?;
    Ok(())
}

/// The result of checking a flushed battery save for one journal entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveVerdict {
    /// Both save bodies agree and the received PID is in the party or boxes and the given PID is in
    /// neither.
    Eligible,
    /// The save is settled but does not yet have the traded state (for example the given PID is
    /// still present).
    Ineligible,
    /// The canonical body and its mirror do not agree yet (or the file is too short): wait.
    NotSettled,
}

/// Check the battery save bytes the `Saver` just wrote: require the canonical body and its mirror
/// at +0xC5000 to agree on the party region and the boxes region, then look for the received PID
/// and the given PID in the canonical party and boxes (empty records with all-zero PID and checksum
/// skipped).
pub fn save_eligible(save: &[u8], entry: &Entry) -> SaveVerdict {
    const PARTY_REGION_START: usize = 0x18E00;
    const PARTY_REGION_END: usize = 0x19330;
    const MIRROR: usize = 0xC5000;
    const PARTY_SLOTS: usize = 0x18E08;
    const PARTY_SLOT_LEN: usize = 220;
    const BOXES_START: usize = 0x400;
    const BOX_STRIDE: usize = 0x1000;
    const BOX_COUNT: usize = 24;
    const BOX_SLOTS: usize = 30;
    const BOX_SLOT_LEN: usize = 136;

    const BOXES_REGION_START: usize = 0x400;
    const BOXES_REGION_END: usize = 0x400 + BOX_COUNT * BOX_STRIDE;
    let Some(canonical) = save.get(PARTY_REGION_START..PARTY_REGION_END) else {
        return SaveVerdict::NotSettled;
    };
    let Some(mirrored) = save.get(MIRROR + PARTY_REGION_START..MIRROR + PARTY_REGION_END) else {
        return SaveVerdict::NotSettled;
    };
    let Some(canonical_boxes) = save.get(BOXES_REGION_START..BOXES_REGION_END) else {
        return SaveVerdict::NotSettled;
    };
    let Some(mirrored_boxes) = save.get(MIRROR + BOXES_REGION_START..MIRROR + BOXES_REGION_END)
    else {
        return SaveVerdict::NotSettled;
    };
    if canonical != mirrored || canonical_boxes != mirrored_boxes {
        return SaveVerdict::NotSettled;
    }
    let count = u32::from_le_bytes([
        save[0x18E04],
        save[0x18E05],
        save[0x18E06],
        save[0x18E07],
    ]);
    let Ok(count) = usize::try_from(count) else {
        return SaveVerdict::NotSettled;
    };
    if count > 6 {
        return SaveVerdict::NotSettled;
    }

    fn record_pid(record: &[u8]) -> Option<u32> {
        let bytes = record.get(0..8)?;
        let pid = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let checksum = u16::from_le_bytes([bytes[6], bytes[7]]);
        (pid != 0 || checksum != 0).then_some(pid)
    }

    let mut holds_given = false;
    let mut holds_received = false;
    for i in 0..count.min(6) {
        let at = PARTY_SLOTS + i * PARTY_SLOT_LEN;
        let Some(record) = save.get(at..at + PARTY_SLOT_LEN) else {
            return SaveVerdict::NotSettled;
        };
        if let Some(pid) = record_pid(record) {
            holds_given |= pid == entry.given_pid;
            holds_received |= pid == entry.received_pid;
        }
    }
    for box_index in 0..BOX_COUNT {
        for slot in 0..BOX_SLOTS {
            let at = BOXES_START + box_index * BOX_STRIDE + slot * BOX_SLOT_LEN;
            let Some(record) = save.get(at..at + BOX_SLOT_LEN) else {
                return SaveVerdict::NotSettled;
            };
            if let Some(pid) = record_pid(record) {
                holds_given |= pid == entry.given_pid;
                holds_received |= pid == entry.received_pid;
            }
        }
    }
    if holds_received && !holds_given {
        SaveVerdict::Eligible
    } else {
        SaveVerdict::Ineligible
    }
}

/// A journal entry that takes part in a trade chain: only committed, written or saved trades ever
/// pass a received Pokémon on.
fn is_chain_link(entry: &Entry) -> bool {
    matches!(
        entry.phase,
        JournalPhase::Committed | JournalPhase::Written | JournalPhase::Saved
    )
}

/// The active-save chain links, in journal order.
fn chain_nodes(entries: &[Entry], identity: &SaveIdentity) -> Vec<Entry> {
    entries_for_save(entries, identity)
        .into_iter()
        .filter(is_chain_link)
        .collect()
}

/// Whether a later link of the active-save chain gives away the Pokémon `entry` received: `entry`
/// is an earlier link, never the chain's last, so it is not enforced and never waits for its own
/// save. Entries of other saves, and later entries in prepared/aborted/pending phases, never make
/// an entry superseded.
#[must_use]
pub fn is_superseded(entries: &[Entry], identity: &SaveIdentity, entry: &Entry) -> bool {
    if !identity.matches(&entry.save) || !is_chain_link(entry) {
        return false;
    }
    let Some(index) = entries.iter().position(|other| other.id == entry.id) else {
        return false;
    };
    entries.iter().skip(index + 1).any(|later| {
        later.id != entry.id
            && is_chain_link(later)
            && identity.matches(&later.save)
            && later.given_pid == entry.received_pid
    })
}

/// The earlier active-save chain links of `entry`, in journal order: the trades whose received PID
/// was passed on, directly or transitively, into `entry`'s given PID.
fn chain_predecessors_among(nodes: &[Entry], entry: &Entry) -> Vec<Entry> {
    let Some(index) = nodes.iter().position(|node| node.id == entry.id) else {
        return Vec::new();
    };
    let mut included = vec![false; index];
    let mut pending = vec![index];
    while let Some(current) = pending.pop() {
        let given = nodes[current].given_pid;
        for (i, candidate) in nodes[..current].iter().enumerate() {
            if !included[i] && candidate.received_pid == given {
                included[i] = true;
                pending.push(i);
            }
        }
    }
    nodes[..index]
        .iter()
        .enumerate()
        .filter(|(i, _)| included[*i])
        .map(|(_, entry)| entry.clone())
        .collect()
}

/// When the last link `entry` becomes saved, every earlier link of its chain is settled too: these
/// are the journal ids to mark `saved` (earlier links still committed/written first, then `entry`),
/// so nothing stays open, reserved or republished.
#[must_use]
pub fn chain_settled_ids(entries: &[Entry], identity: &SaveIdentity, entry: &Entry) -> Vec<String> {
    let nodes = chain_nodes(entries, identity);
    let mut ids: Vec<String> = chain_predecessors_among(&nodes, entry)
        .into_iter()
        .filter(|predecessor| {
            matches!(
                predecessor.phase,
                JournalPhase::Committed | JournalPhase::Written
            )
        })
        .map(|predecessor| predecessor.id)
        .collect();
    ids.push(entry.id.clone());
    ids
}

/// If an unsaved journal entry applies to this party, the write that restores the one-for-one
/// trade: the party holds the entry's own given PID (preferred) or an earlier reset state in
/// `fallback_pids`, does not hold the received PID, and the received bytes are valid. Any other
/// state returns `None` without touching the party.
fn reconcile_plan_for_pids(
    ram: &[u8],
    layout: PartyLayout,
    entry: &Entry,
    fallback_pids: &[u32],
    tables: Option<&Value>,
) -> Result<Option<WritePlan>, String> {
    if !matches!(
        entry.phase,
        JournalPhase::Committed | JournalPhase::Written
    ) {
        return Ok(None);
    }
    let bytes = super::slot_from_hex(&entry.received_bytes)?;
    validate::validate_received(&bytes, entry.received_pid, tables)?;
    let view = RamView::new(ram, RamSource::MemoryMap);
    let dump = ram::read_party(&view, layout)
        .map_err(|err| format!("the party is not readable: {}", ram::describe_error(err)))?;
    if !(1..=6).contains(&dump.count) {
        return Ok(None);
    }
    let active = usize::try_from(dump.count).unwrap_or(0).min(ram::PARTY_SLOT_COUNT);
    if (0..active).any(|i| pid_of(&dump.slots[i]) == Some(entry.received_pid)) {
        return Ok(None);
    }
    let given_slot = (0..active).find(|&i| pid_of(&dump.slots[i]) == Some(entry.given_pid));
    let Some(slot) = given_slot.or_else(|| {
        (0..active).find(|&i| {
            pid_of(&dump.slots[i]).is_some_and(|pid| fallback_pids.contains(&pid))
        })
    }) else {
        return Ok(None);
    };
    let addr = dump
        .ptr
        .checked_add(layout.slots_offset)
        .and_then(|base| base.checked_add(slot as u32 * ram::PARTY_SLOT_LEN as u32))
        .ok_or_else(|| "the party slot address overflows".to_string())?;
    Ok(Some(WritePlan {
        addr,
        slot: slot as u8,
        bytes: bytes.to_vec(),
    }))
}

/// The lone-trade reconcile plan (a chain of one): the reset protection for an unsaved entry.
pub fn reconcile_plan(
    ram: &[u8],
    layout: PartyLayout,
    entry: &Entry,
    tables: Option<&Value>,
) -> Result<Option<WritePlan>, String> {
    reconcile_plan_for_pids(ram, layout, entry, &[], tables)
}

/// The reconcile plan for `entry` under the chain rule: only the last link of its active-save
/// chain is enforced. If the party holds the last link's own given PID its slot is replaced;
/// otherwise the write may replace an earlier reset state — the given PID of an unsaved chain
/// link (a reset reloads the last save, which already contains every saved link's result, so a
/// saved link's given PID is never a reset state). No write when the final received PID is present.
pub fn reconcile_chain_plan(
    ram: &[u8],
    layout: PartyLayout,
    entries: &[Entry],
    identity: &SaveIdentity,
    entry: &Entry,
    tables: Option<&Value>,
) -> Result<Option<WritePlan>, String> {
    if !identity.matches(&entry.save) || is_superseded(entries, identity, entry) {
        return Ok(None);
    }
    let nodes = chain_nodes(entries, identity);
    let predecessors = chain_predecessors_among(&nodes, entry);
    if predecessors.is_empty() {
        return reconcile_plan(ram, layout, entry, tables);
    }
    let mut fallback: Vec<u32> = predecessors
        .into_iter()
        .filter(|predecessor| !matches!(predecessor.phase, JournalPhase::Saved))
        .map(|predecessor| predecessor.given_pid)
        .collect();
    fallback.sort_unstable();
    fallback.dedup();
    reconcile_plan_for_pids(ram, layout, entry, &fallback, tables)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;
    use crate::trade::hex_encode;
    use crate::trade::test_support::slot_bytes;

    const GAME_CODE: &[u8] = b"IMWE";
    const PTR: u32 = 0x0220_0000;
    const BATTLE_AT: u32 = 0x0230_0000;
    const ZONE_COPY: u32 = 0x5232C;
    const PARTY_CORE: u32 = 0x19720;
    const OVERLAY80_AT: u32 = 0x021EA860;
    const OVERLAY80_SIG: [u8; 32] = [
        0x01, 0x60, 0x70, 0x47, 0x00, 0x4B, 0x18, 0x47, 0x61, 0xA8, 0x1E, 0x02, 0x70, 0xB5, 0x84,
        0xB0, 0x05, 0x1C, 0x29, 0x89, 0x1D, 0x48, 0x60, 0xF6, 0xDB, 0xF8, 0x04, 0x1C, 0xA8, 0x69,
        0x2C, 0xF6,
    ];

    struct FakeZones(&'static [u16]);

    impl ZoneTable for FakeZones {
        fn names(&self, zone: u16) -> bool {
            self.0.contains(&zone)
        }
    }

    fn zones() -> FakeZones {
        FakeZones(&[443])
    }

    fn layout() -> PartyLayout {
        ram::layout_for_game_code(GAME_CODE)
    }

    fn battle_flag() -> ryu_core::battle::BattleFlag {
        ryu_core::battle::BattleFlag {
            addr: BATTLE_AT,
            at: BATTLE_AT,
            bytes: vec![1, 2, 3, 4],
            overlay: 167,
            family: "b2w2".into(),
        }
    }

    fn off(addr: u32) -> usize {
        (addr - ram::DS_RAM_START) as usize
    }

    /// Synthetic main RAM: pointer, overworld zone header, safe battle bytes, and a party of
    /// `slots` raw records.
    fn safe_ram(slots: &[u32]) -> Vec<u8> {
        let mut ram_bytes = vec![0u8; (ram::DS_RAM_END - ram::DS_RAM_START) as usize];
        let put32 = |ram: &mut Vec<u8>, addr: u32, v: u32| {
            ram[off(addr)..off(addr) + 4].copy_from_slice(&v.to_le_bytes());
        };
        put32(&mut ram_bytes, ram::PARTY_PTR_ADDR, PTR);
        let count = PTR + layout().count_offset;
        put32(&mut ram_bytes, count, slots.len() as u32);
        let slots_base = PTR + layout().slots_offset;
        for (i, pid) in slots.iter().enumerate() {
            let bytes = slot_bytes(*pid, 25);
            let addr = slots_base + i as u32 * ram::PARTY_SLOT_LEN as u32;
            ram_bytes[off(addr)..off(addr) + 220].copy_from_slice(&bytes);
        }
        // The zone header copy with a non-zero zone id after it: the field is set up.
        let zone_id = PTR + ZONE_COPY + 0x30;
        ram_bytes[off(zone_id)..off(zone_id) + 2].copy_from_slice(&443u16.to_le_bytes());
        // The field overlay 80 signature is loaded.
        let o80 = off(OVERLAY80_AT);
        ram_bytes[o80..o80 + 32].copy_from_slice(&OVERLAY80_SIG);
        // Leave the field bytes at the battle flag address different from the battle code.
        let at = off(BATTLE_AT);
        ram_bytes[at..at + 4].copy_from_slice(&[0, 0, 0, 0]);
        let _ = PARTY_CORE;
        ram_bytes
    }

    fn job(pid_give: u32, pid_get: u32, slot: u8) -> WriteJob {
        WriteJob {
            id: "t1".into(),
            partner: "ana".into(),
            slot,
            given_pid: pid_give,
            given_bytes: slot_bytes(pid_give, 25),
            received_pid: pid_get,
            received_bytes: slot_bytes(pid_get, 25),
            received_slot: 1,
            role: crate::trade::protocol::Role::Proposer,
        }
    }

    #[test]
    fn the_safe_gate_accepts_the_overworld_and_refuses_battle_or_unset_field() {
        let good = safe_ram(&[0x1111, 0x2222]);
        let flag = battle_flag();
        assert_eq!(
            safe_to_write(&good, layout(), GAME_CODE, Some(&flag), Some(&zones())),
            Ok(())
        );

        // In battle: the battle code stands at its address.
        let mut in_battle = good.clone();
        let at = off(BATTLE_AT);
        in_battle[at..at + 4].copy_from_slice(&flag.bytes);
        assert!(
            safe_to_write(&in_battle, layout(), GAME_CODE, Some(&flag), Some(&zones())).is_err(),
            "in battle"
        );

        // Unknown battle state cannot be called safe.
        assert!(safe_to_write(&good, layout(), GAME_CODE, None, Some(&zones())).is_err());

        // No overworld zone: the field was never set up.
        let mut boot = good.clone();
        let zone_id = off(PTR + ZONE_COPY + 0x30);
        boot[zone_id..zone_id + 2].copy_from_slice(&0u16.to_le_bytes());
        assert!(
            safe_to_write(&boot, layout(), GAME_CODE, Some(&flag), Some(&zones())).is_err(),
            "not in the overworld"
        );

        // Invalid party pointer.
        let mut no_ptr = good.clone();
        let ptr_at = off(ram::PARTY_PTR_ADDR);
        no_ptr[ptr_at..ptr_at + 4].copy_from_slice(&0x0100_0000u32.to_le_bytes());
        assert!(safe_to_write(&no_ptr, layout(), GAME_CODE, Some(&flag), Some(&zones())).is_err());
    }

    #[test]
    fn a_ready_plan_writes_only_the_primary_slot_of_the_offered_pokemon() {
        let ram_bytes = safe_ram(&[0x1111, 0x3333]);
        let job = job(0x1111, 0x2222, 0);
        let Plan::Ready(plan) = plan_write(
            &ram_bytes,
            layout(),
            GAME_CODE,
            Some(&battle_flag()),
            Some(&zones()),
            &job,
            None,
        ) else {
            panic!("expected a ready plan");
        };
        assert_eq!(
            plan.addr,
            PTR + layout().slots_offset,
            "primary slot 0 only (no shadow copy)"
        );
        assert_eq!(plan.bytes, slot_bytes(0x2222, 25));
        assert_eq!(plan.slot, 0);
    }

    #[test]
    fn a_changed_own_slot_refuses_the_write() {
        let ram_bytes = safe_ram(&[0x3333, 0x4444]);
        let write_job = job(0x1111, 0x2222, 0);
        assert!(matches!(
            plan_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones()),
                &write_job,
                None
            ),
            Plan::Refuse(_)
        ));

        // An empty/out-of-party slot is also a refusal once the overworld is running.
        let ram_bytes = safe_ram(&[0x1111]);
        let empty_job = job(0x1111, 0x2222, 4);
        assert!(matches!(
            plan_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones()),
                &empty_job,
                None
            ),
            Plan::Refuse(_)
        ));
    }

    #[test]
    fn a_received_pid_already_in_the_party_blocks_the_write() {
        // The clone was withdrawn from its box into the party before the write.
        let ram_bytes = safe_ram(&[0x1111, 0x2222]);
        let job = job(0x1111, 0x2222, 0);
        let plan = plan_write(
            &ram_bytes,
            layout(),
            GAME_CODE,
            Some(&battle_flag()),
            Some(&zones()),
            &job,
            None,
        );
        match plan {
            Plan::Blocked(error) => assert!(error.contains("duplicate"), "{error}"),
            other => panic!("expected Blocked, got {other:?}"),
        }
    }

    #[test]
    fn a_battle_waits_instead_of_writing() {
        let mut ram_bytes = safe_ram(&[0x1111, 0x2222]);
        let flag = battle_flag();
        let at = off(BATTLE_AT);
        ram_bytes[at..at + 4].copy_from_slice(&flag.bytes);
        let job = job(0x1111, 0x2222, 0);
        assert!(matches!(
            plan_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&flag),
                Some(&zones()),
                &job,
                None
            ),
            Plan::Wait(_)
        ));
    }

    #[test]
    fn invalid_received_bytes_refuse_the_write() {
        let ram_bytes = safe_ram(&[0x1111, 0x2222]);
        let mut job = job(0x1111, 0x2222, 0);
        job.received_bytes[50] ^= 0xff;
        assert!(matches!(
            plan_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones()),
                &job,
                None
            ),
            Plan::Refuse(_)
        ));
    }

    /// Fake main RAM that records whether the journal already held the pending entry when the
    /// write happened.
    struct FakeRam {
        ram: Vec<u8>,
        journal: Journal,
        phase_at_write: Option<JournalPhase>,
    }

    impl RamAccess for FakeRam {
        fn write(&mut self, addr: u32, bytes: &[u8]) -> Result<(), String> {
            self.phase_at_write = self
                .journal
                .entries()?
                .into_iter()
                .find(|e| e.id == "t1")
                .map(|e| e.phase);
            let start = off(addr);
            self.ram[start..start + bytes.len()].copy_from_slice(bytes);
            Ok(())
        }

        fn read(&self, addr: u32, len: usize) -> Option<Vec<u8>> {
            let start = off(addr);
            self.ram.get(start..start + len).map(<[u8]>::to_vec)
        }
    }

    #[test]
    fn the_journal_is_prepared_before_the_ram_write_and_marked_after_verify() {
        let dir = TempDir::new("executor-order");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let ram_bytes = safe_ram(&[0x1111, 0x2222]);
        let job = job(0x1111, 0x2222, 0);
        let plan = WritePlan {
            addr: PTR + layout().slots_offset,
            slot: 0,
            bytes: job.received_bytes.to_vec(),
        };
        let save = crate::trade::identity::SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        };
        let entry = Entry::prepared(&job, save);

        // Without a durable committed record the write is refused.
        let mut refused = FakeRam {
            ram: ram_bytes.clone(),
            journal: journal.clone(),
            phase_at_write: None,
        };
        assert!(execute(&journal, &entry, &plan, &mut refused).is_err());
        assert_eq!(refused.phase_at_write, None, "no RAM write without committed");

        journal.append(&entry).expect("prepared");
        let mut prepared_only = FakeRam {
            ram: ram_bytes.clone(),
            journal: journal.clone(),
            phase_at_write: None,
        };
        assert!(
            execute(&journal, &entry, &plan, &mut prepared_only).is_err(),
            "a prepared but uncommitted entry is not written"
        );
        assert_eq!(prepared_only.phase_at_write, None);
        journal.mark("t1", JournalPhase::Committed).expect("committed");
        let mut fake = FakeRam {
            ram: ram_bytes,
            journal: journal.clone(),
            phase_at_write: None,
        };
        execute(&journal, &entry, &plan, &mut fake).expect("execute");

        assert_eq!(
            fake.phase_at_write,
            Some(JournalPhase::Committed),
            "the committed line existed before the RAM write"
        );
        assert_eq!(
            &fake.ram[off(plan.addr)..off(plan.addr) + 220],
            job.received_bytes.as_slice(),
            "the bytes are in RAM"
        );
        let latest = journal.latest("t1").expect("latest").expect("entry");
        assert_eq!(latest.phase, JournalPhase::Written);
    }

    #[test]
    fn a_journal_that_cannot_be_written_blocks_the_ram_write() {
        let dir = TempDir::new("executor-readonly");
        // A directory where the journal file should be: opening it for append fails.
        let path = dir.file("trades.jsonl");
        std::fs::create_dir(&path).expect("dir");
        let journal = Journal::new(&path);
        let job = job(0x1111, 0x2222, 0);
        let plan = WritePlan {
            addr: PTR + layout().slots_offset,
            slot: 0,
            bytes: job.received_bytes.to_vec(),
        };
        let mut fake = FakeRam {
            ram: safe_ram(&[0x1111, 0x2222]),
            journal: journal.clone(),
            phase_at_write: None,
        };
        let before = fake.ram.clone();
        assert!(execute(&journal, &Entry::pending(&job), &plan, &mut fake).is_err());
        assert_eq!(fake.phase_at_write, None, "the RAM write never happened");
        assert_eq!(fake.ram, before);
    }

    fn entry_with(slot_given: u32, slot_received: u32, phase: JournalPhase) -> Entry {
        Entry {
            id: "old".into(),
            partner: "ana".into(),
            slot: 0,
            given_pid: slot_given,
            given_bytes: hex_encode(&slot_bytes(slot_given, 25)),
            received_pid: slot_received,
            received_bytes: hex_encode(&slot_bytes(slot_received, 25)),
            phase,
            received_slot: 0,
            role: "proposer".into(),
            save: crate::trade::identity::SaveIdentity::default(),
        }
    }

    #[test]
    fn reconcile_reapplies_the_received_bytes_when_given_is_present_and_received_absent() {
        let ram_bytes = safe_ram(&[0x1111, 0x2222]);
        let entry = entry_with(0x1111, 0x9999, JournalPhase::Written);
        let plan = reconcile_plan(&ram_bytes, layout(), &entry, None)
            .expect("no error")
            .expect("a plan");
        assert_eq!(plan.addr, PTR + layout().slots_offset);
        assert_eq!(plan.bytes, slot_bytes(0x9999, 25));

        // A committed entry is re-applied too; prepared/pending ones are not (no write in doubt).
        let committed = entry_with(0x1111, 0x9999, JournalPhase::Committed);
        assert!(reconcile_plan(&ram_bytes, layout(), &committed, None).unwrap().is_some());
        for phase in [JournalPhase::Prepared, JournalPhase::Pending, JournalPhase::Aborted] {
            let other = entry_with(0x1111, 0x9999, phase);
            assert!(
                reconcile_plan(&ram_bytes, layout(), &other, None).unwrap().is_none(),
                "{phase:?} must not be enforced"
            );
        }
    }

    #[test]
    fn reconcile_leaves_alone_a_saved_trade_or_a_party_without_given_or_with_received() {
        let ram_bytes = safe_ram(&[0x1111, 0x2222]);

        // Already saved: never touched.
        let saved = entry_with(0x1111, 0x9999, JournalPhase::Saved);
        assert!(reconcile_plan(&ram_bytes, layout(), &saved, None).unwrap().is_none());

        // The given PID is no longer in the party: the trade was applied (or the mon moved).
        let absent = entry_with(0x7777, 0x9999, JournalPhase::Written);
        assert!(reconcile_plan(&ram_bytes, layout(), &absent, None).unwrap().is_none());

        // The party already holds the received PID: never duplicate it.
        let already = entry_with(0x1111, 0x2222, JournalPhase::Written);
        assert!(reconcile_plan(&ram_bytes, layout(), &already, None).unwrap().is_none());

        // Invalid received bytes: refused with an error, never written.
        let mut broken = entry_with(0x1111, 0x9999, JournalPhase::Written);
        let mut bytes = slot_bytes(0x9999, 25);
        bytes[100] ^= 0xff;
        broken.received_bytes = hex_encode(&bytes);
        assert!(reconcile_plan(&ram_bytes, layout(), &broken, None).is_err());
    }

    fn chain_identity() -> crate::trade::identity::SaveIdentity {
        crate::trade::identity::SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        }
    }

    fn chain_entry(
        id: &str,
        given_pid: u32,
        received_pid: u32,
        phase: JournalPhase,
    ) -> Entry {
        Entry {
            id: id.into(),
            partner: "ana".into(),
            slot: 0,
            given_pid,
            given_bytes: hex_encode(&slot_bytes(given_pid, 25)),
            received_pid,
            received_bytes: hex_encode(&slot_bytes(received_pid, 25)),
            phase,
            received_slot: 0,
            role: "proposer".into(),
            save: chain_identity(),
        }
    }

    /// The reconcile plan enforcement computes for `entry` under the chain rule.
    fn enforced_plan(
        ram_bytes: &[u8],
        identity: &crate::trade::identity::SaveIdentity,
        entries: &[Entry],
        entry: &Entry,
    ) -> Option<WritePlan> {
        reconcile_chain_plan(ram_bytes, layout(), entries, identity, entry, None).expect("reconcile")
    }

    #[test]
    fn a_round_trip_trade_supersedes_the_first_trade_and_is_not_enforced() {
        // A gives paloma (0x1111) for Genesect (0x2222); B gives Genesect back for paloma.
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Written);
        let b = chain_entry("b", 0x2222, 0x1111, JournalPhase::Written);
        let entries = vec![a.clone(), b.clone()];

        assert!(is_superseded(&entries, &id, &a), "A passed its received PID on to B");
        assert!(
            !is_superseded(&entries, &id, &b),
            "B is the latest trade of the chain and still works until saved"
        );

        // After B the party holds B's received bytes (paloma), not A's (Genesect).
        let ram_bytes = safe_ram(&[0x1111]);
        let before = ram_bytes.clone();
        assert!(
            reconcile_plan(&ram_bytes, layout(), &a, None).unwrap().is_some(),
            "without the rule, A still looks like a reset to re-apply"
        );
        assert!(
            enforced_plan(&ram_bytes, &id, &entries, &a).is_none(),
            "an earlier link is never enforced"
        );
        assert!(
            enforced_plan(&ram_bytes, &id, &entries, &b).is_none(),
            "the round trip never writes: B's received bytes are already in the party"
        );
        assert_eq!(ram_bytes, before, "no write happens and the party is untouched");
        assert_eq!(entries, vec![a, b], "the journal entries are untouched");
    }

    #[test]
    fn passing_the_received_pokemon_on_to_a_third_friend_supersedes_the_first_trade() {
        // A gives P (0x1111) for X (0x2222); C gives X to a third friend for Z (0x3333).
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Written);
        let c = chain_entry("c", 0x2222, 0x3333, JournalPhase::Committed);
        let entries = vec![a.clone(), c.clone()];

        assert!(is_superseded(&entries, &id, &a), "C gave away the X that A received");
        assert!(!is_superseded(&entries, &id, &c));

        let ram_bytes = safe_ram(&[0x3333]);
        let before = ram_bytes.clone();
        assert!(enforced_plan(&ram_bytes, &id, &entries, &a).is_none());
        assert!(enforced_plan(&ram_bytes, &id, &entries, &c).is_none());
        assert_eq!(ram_bytes, before, "the party keeps Z");
        assert_eq!(entries, vec![a, c], "the journal entries are untouched");
    }

    #[test]
    fn a_lone_written_trade_is_still_reapplied_after_a_reset() {
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Written);
        let entries = vec![a.clone()];
        assert!(!is_superseded(&entries, &id, &a), "a lone trade has no successor");

        let ram_bytes = safe_ram(&[0x1111, 0x3333]);
        let plan = enforced_plan(&ram_bytes, &id, &entries, &a)
            .expect("reset protection still re-applies the written trade");
        assert_eq!(plan.addr, PTR + layout().slots_offset);
        assert_eq!(plan.slot, 0);
        assert_eq!(plan.bytes, slot_bytes(0x2222, 25));

        // Once the received bytes are in the party, the plan is idempotent.
        let mut healed = ram_bytes;
        let start = off(plan.addr);
        healed[start..start + plan.bytes.len()].copy_from_slice(&plan.bytes);
        assert!(enforced_plan(&healed, &id, &entries, &a).is_none());
    }

    #[test]
    fn a_chain_reloaded_to_the_pre_trade_save_keeps_the_given_pokemon() {
        // A gives P (0x1111) for X (0x2222); B gives X back for P.
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Committed);
        let b = chain_entry("b", 0x2222, 0x1111, JournalPhase::Committed);
        let entries = vec![a.clone(), b.clone()];
        assert!(is_superseded(&entries, &id, &a));
        assert!(!is_superseded(&entries, &id, &b));

        // The old save reloaded: the party holds the pre-A given P and no X.
        let ram_bytes = safe_ram(&[0x1111]);
        let before = ram_bytes.clone();
        assert!(
            enforced_plan(&ram_bytes, &id, &entries, &a).is_none(),
            "A is not the last link",
        );
        assert!(
            enforced_plan(&ram_bytes, &id, &entries, &b).is_none(),
            "the round trip never writes: the party already holds B's received P"
        );
        assert_eq!(ram_bytes, before, "the party keeps P, the net result of the round trip");
    }

    #[test]
    fn a_three_link_chain_reset_to_the_pre_chain_save_writes_the_final_pokemon() {
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Written);
        let b = chain_entry("b", 0x2222, 0x3333, JournalPhase::Written);
        let c = chain_entry("c", 0x3333, 0x4444, JournalPhase::Written);
        let entries = vec![a.clone(), b.clone(), c.clone()];
        assert!(is_superseded(&entries, &id, &a));
        assert!(is_superseded(&entries, &id, &b));
        assert!(!is_superseded(&entries, &id, &c));

        let ram_bytes = safe_ram(&[0x1111, 0x5555]);
        assert!(enforced_plan(&ram_bytes, &id, &entries, &a).is_none());
        assert!(enforced_plan(&ram_bytes, &id, &entries, &b).is_none());
        let plan = enforced_plan(&ram_bytes, &id, &entries, &c)
            .expect("the last link replays the chain over its first state");
        assert_eq!(plan.addr, PTR + layout().slots_offset);
        assert_eq!(plan.slot, 0);
        assert_eq!(plan.bytes, slot_bytes(0x4444, 25));

        let mut after = ram_bytes;
        let start = off(plan.addr);
        after[start..start + plan.bytes.len()].copy_from_slice(&plan.bytes);
        assert_eq!(
            party_pids(&after, layout()).unwrap(),
            vec![0x4444, 0x5555],
            "the party holds the final Pokémon"
        );
    }

    #[test]
    fn only_a_later_committed_written_or_saved_entry_supersedes() {
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Written);
        let ram_bytes = safe_ram(&[0x1111]);

        for phase in [
            JournalPhase::Prepared,
            JournalPhase::Pending,
            JournalPhase::Aborted,
        ] {
            let later = chain_entry("later", 0x2222, 0x3333, phase);
            let entries = vec![a.clone(), later];
            assert!(!is_superseded(&entries, &id, &a), "{phase:?} must not supersede A");
            let plan = enforced_plan(&ram_bytes, &id, &entries, &a)
                .expect("the reset protection still re-applies A");
            assert_eq!(plan.bytes, slot_bytes(0x2222, 25));
            assert_eq!(entries[0], a, "the journal entry is untouched for {phase:?}");
        }

        for phase in [
            JournalPhase::Committed,
            JournalPhase::Written,
            JournalPhase::Saved,
        ] {
            let later = chain_entry("later", 0x2222, 0x3333, phase);
            let last = later.clone();
            let entries = vec![a.clone(), later];
            assert!(is_superseded(&entries, &id, &a), "{phase:?} supersedes A");
            assert!(enforced_plan(&ram_bytes, &id, &entries, &a).is_none());
            match phase {
                JournalPhase::Saved => {
                    assert!(
                        enforced_plan(&ram_bytes, &id, &entries, &last).is_none(),
                        "a saved last link is not enforced again"
                    );
                }
                _ => {
                    let plan = enforced_plan(&ram_bytes, &id, &entries, &last)
                        .expect("the last link replays the chain over A's given PID");
                    assert_eq!(plan.bytes, slot_bytes(0x3333, 25));
                }
            }
        }
    }

    #[test]
    fn a_later_entry_for_another_save_does_not_supersede() {
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Written);
        let mut other = chain_identity();
        other.name = "Other".into();
        let mut later = chain_entry("later", 0x2222, 0x3333, JournalPhase::Written);
        later.save = other;
        let entries = vec![a.clone(), later];
        assert!(!is_superseded(&entries, &id, &a), "another save's trade cannot supersede");
        let plan = enforced_plan(&safe_ram(&[0x1111]), &id, &entries, &a)
            .expect("the active save's lone trade is unaffected by another save's chain");
        assert_eq!(plan.bytes, slot_bytes(0x2222, 25));
    }

    #[test]
    fn trade_verifier_replays_chain_after_pre_chain_reset() {
        let mut failures = Vec::new();
        for (path, roles) in [
            (vec![0x1111, 0x2222, 0x3333], vec!["proposer", "partner"]),
            (vec![0x1111, 0x2222, 0x3333, 0x2222], vec!["partner", "proposer", "partner"]),
        ] {
            let dir = TempDir::new("chain-reset-regression");
            let journal = Journal::new(dir.file("trades.jsonl"));
            for (i, pair) in path.windows(2).enumerate() {
                let job = WriteJob {
                    id: format!("t{i}"), partner: format!("peer{i}"), slot: 0,
                    given_pid: pair[0], given_bytes: slot_bytes(pair[0], 25),
                    received_pid: pair[1], received_bytes: slot_bytes(pair[1], 25),
                    received_slot: 0,
                    role: if roles[i] == "proposer" { crate::trade::protocol::Role::Proposer }
                          else { crate::trade::protocol::Role::Partner },
                };
                let mut entry = Entry::prepared(&job, Default::default());
                for phase in [JournalPhase::Prepared, JournalPhase::Committed, JournalPhase::Written] {
                    entry.phase = phase;
                    journal.append(&entry).unwrap();
                }
            }
            let before = std::fs::read(journal.path()).unwrap();
            let entries = journal.entries().unwrap();
            let identity = crate::trade::identity::SaveIdentity::default();
            for start in [path[0], *path.last().unwrap()] {
                let mut ram = safe_ram(&[start, 0x4444]);
                for entry in &entries {
                    if let Some(plan) = reconcile_chain_plan(
                        &ram,
                        layout(),
                        &entries,
                        &identity,
                        entry,
                        None,
                    )
                    .unwrap()
                    {
                        let at = off(plan.addr);
                        ram[at..at + plan.bytes.len()].copy_from_slice(&plan.bytes);
                    }
                }
                let actual = party_pids(&ram, layout()).unwrap();
                let expected = vec![*path.last().unwrap(), 0x4444];
                eprintln!("path={path:x?} start={start:x} expected={expected:x?} actual={actual:x?}");
                if actual != expected {
                    failures.push(format!("path={path:x?} start={start:x} expected={expected:x?} actual={actual:x?}"));
                }
                assert_eq!(std::fs::read(journal.path()).unwrap(), before);
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn trade_verifier_superseded_entry_does_not_reserve_returned_pokemon() {
        use crate::trade::protocol::{Engine, JournalNote, JournalState, Mon, Role};
        use crate::trade::identity::SaveIdentity;

        let dir = TempDir::new("chain-settled-reservation");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let identity = SaveIdentity::default();
        for (id, give, get) in [("a", 0x1111, 0x2222), ("b", 0x2222, 0x3333), ("c", 0x3333, 0x2222)] {
            let job = WriteJob { id: id.into(), partner: "peer".into(), slot: 0,
                given_pid: give, received_pid: get, given_bytes: slot_bytes(give, 25),
                received_bytes: slot_bytes(get, 25), received_slot: 0, role: Role::Proposer };
            let mut entry = Entry::prepared(&job, SaveIdentity::default());
            entry.phase = JournalPhase::Written;
            journal.append(&entry).expect("append");
        }
        let mut save = vec![0; 0xE0000];
        for base in [0, 0xC5000] {
            save[base + 0x18E04..base + 0x18E08].copy_from_slice(&1u32.to_le_bytes());
            save[base + 0x18E08..base + 0x18E08 + 220].copy_from_slice(&slot_bytes(0x2222, 25));
        }
        // A settled save holding X (0x2222) settles the last link and every earlier link of its
        // chain, as the runtime's settle path appends `saved` for all of them.
        let entries = journal.entries().expect("entries");
        for entry in &entries {
            if !is_superseded(&entries, &identity, entry)
                && save_eligible(&save, entry) == SaveVerdict::Eligible
            {
                for id in chain_settled_ids(&entries, &identity, entry) {
                    journal.mark(&id, JournalPhase::Saved).expect("settle chain");
                }
            }
        }
        let entries = journal.entries().expect("entries");
        assert!(
            entries.iter().all(|entry| entry.phase == JournalPhase::Saved),
            "the whole chain is settled with its last link"
        );
        let mut engine = Engine::new(None);
        engine.seed_journal(entries.iter().map(|e| JournalNote {
            id: e.id.clone(), partner: e.partner.clone(), given_pid: e.given_pid,
            state: JournalState::Committed, received_hex: e.received_bytes.clone(),
            settled: matches!(
                e.phase,
                JournalPhase::Saved | JournalPhase::Aborted | JournalPhase::Pending
            ),
        }));
        // After restarting, the player receives P back in a new trade, then offers it again.
        engine.set_party_pids(&[0x1111]);
        let p = Mon { slot: 0, pid: 0x1111, json: serde_json::json!({}), bytes: Some(slot_bytes(0x1111, 25)) };
        engine.offer("new".into(), "another".into(), p, std::time::Duration::ZERO).unwrap();
    }

    #[test]
    fn trade_chain_reset_preserves_a_legitimately_reacquired_predecessor() {
        let make = |id: &str, give, get, phase| {
            let job = WriteJob { id: id.into(), partner: "peer".into(), slot: 1,
                given_pid: give, received_pid: get, given_bytes: slot_bytes(give, 25),
                received_bytes: slot_bytes(get, 25), received_slot: 0,
                role: crate::trade::protocol::Role::Proposer };
            let mut e = Entry::prepared(&job, Default::default()); e.phase=phase; e
        };
        // A: P→X (saved). R: Q→P (saved), so P is legitimately back next to X.
        // B: X→Y (written). Reset to the save before B: [P, X].
        let entries = vec![make("a", 0x1111, 0x2222, JournalPhase::Saved),
                           make("r", 0x4444, 0x1111, JournalPhase::Saved),
                           make("b", 0x2222, 0x3333, JournalPhase::Written)];
        let entry = &entries[2];
        let mut ram = safe_ram(&[0x1111, 0x2222]);
        let plan = reconcile_chain_plan(&ram, layout(), &entries, &entry.save, entry, None).unwrap().unwrap();
        let at = off(plan.addr);
        ram[at..at + plan.bytes.len()].copy_from_slice(&plan.bytes);
        assert_eq!(party_pids(&ram, layout()).unwrap(), [0x1111, 0x3333]);
    }

    #[test]
    fn an_earlier_unsaved_links_given_pid_is_still_a_reset_state() {
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Written);
        let b = chain_entry("b", 0x2222, 0x3333, JournalPhase::Written);
        let entries = vec![a, b.clone()];

        // Pre-chain reset with nothing saved: only A's given P is present, not B's given X.
        let ram_bytes = safe_ram(&[0x1111, 0x5555]);
        let plan = enforced_plan(&ram_bytes, &id, &entries, &b)
            .expect("fallback to the unsaved predecessor's given PID");
        assert_eq!(plan.addr, PTR + layout().slots_offset);
        assert_eq!(plan.slot, 0);
        assert_eq!(plan.bytes, slot_bytes(0x3333, 25));
    }

    #[test]
    fn a_saved_links_given_pid_is_not_a_reset_state() {
        let id = chain_identity();
        let a = chain_entry("a", 0x1111, 0x2222, JournalPhase::Saved);
        let b = chain_entry("b", 0x2222, 0x3333, JournalPhase::Written);
        let entries = vec![a, b.clone()];

        let ram_bytes = safe_ram(&[0x1111, 0x5555]);
        assert!(
            enforced_plan(&ram_bytes, &id, &entries, &b).is_none(),
            "a reset reloads the last save, which already contains the saved link's result"
        );
    }
}
