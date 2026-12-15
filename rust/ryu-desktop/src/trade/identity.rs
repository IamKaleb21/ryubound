//! The journal's save identity: the save file path plus the trainer's identity, binding entries to
//! one save so another save's trades are never enforced or restored into it.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::journal::Entry;
use crate::emu::ram::{self, PartyLayout, RamSource, RamView};

/// One save: its file path and the trainer's public/secret ID.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveIdentity {
    /// The save file path as configured (empty when the session has no save file).
    #[serde(default)]
    pub path: String,
    /// Trainer public ID.
    #[serde(default)]
    pub tid: u16,
    /// Trainer secret ID.
    #[serde(default)]
    pub sid: u16,
}

/// TEMPORARY (L16 stopgap): the trainer's OT ID/secret ID read from the first party slot's
/// decrypted OT fields. Part B can replace this one function with the game's trainer block.
pub fn trainer_id_from_first_slot(raw: &[u8], tables: Option<&Value>) -> Option<(u16, u16)> {
    if raw.len() != super::protocol::SLOT_LEN {
        return None;
    }
    let mon = ryu_core::port::party5::parse_mon5(super::hex_encode(raw), tables.cloned())
        .ok()??;
    // `parse_mon5` builds the key as `<pid hex>-<tid>-<sid>`.
    let key = mon.get("key")?.as_str()?;
    let mut parts = key.split('-');
    parts.next()?;
    let tid = parts.next()?.parse().ok()?;
    let sid = parts.next()?.parse().ok()?;
    Some((tid, sid))
}

/// The save identity of the running session. TEMPORARY stopgap (L16): reads the trainer identity
/// from the first party slot through [`trainer_id_from_first_slot`]; part B replaces this one
/// function with the game's trainer block.
pub fn save_identity(
    save_path: Option<&Path>,
    ram: &[u8],
    layout: PartyLayout,
    tables: Option<&Value>,
) -> Option<SaveIdentity> {
    let view = RamView::new(ram, RamSource::MemoryMap);
    let dump = ram::read_party(&view, layout).ok()?;
    if !(1..=6).contains(&dump.count) {
        return None;
    }
    let (tid, sid) = trainer_id_from_first_slot(&dump.slots[0], tables)?;
    Some(SaveIdentity {
        path: save_path.map_or_else(String::new, |path| path.to_string_lossy().into_owned()),
        tid,
        sid,
    })
}

/// Only entries bound to this save identity are enforced or restored in the Binder.
#[must_use]
pub fn entries_for_save(entries: &[Entry], identity: &SaveIdentity) -> Vec<Entry> {
    entries
        .iter()
        .filter(|entry| entry.save == *identity)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trade::journal::JournalPhase;
    use crate::trade::test_support::slot_bytes;

    const GAME_CODE: &[u8] = b"IMWE";
    const PTR: u32 = 0x0220_0000;

    fn layout() -> PartyLayout {
        ram::layout_for_game_code(GAME_CODE)
    }

    fn off(addr: u32) -> usize {
        (addr - ram::DS_RAM_START) as usize
    }

    fn ram_with_first_slot(pid: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; (ram::DS_RAM_END - ram::DS_RAM_START) as usize];
        bytes[off(ram::PARTY_PTR_ADDR)..off(ram::PARTY_PTR_ADDR) + 4]
            .copy_from_slice(&PTR.to_le_bytes());
        let count = PTR + layout().count_offset;
        bytes[off(count)..off(count) + 4].copy_from_slice(&1u32.to_le_bytes());
        let slot = PTR + layout().slots_offset;
        bytes[off(slot)..off(slot) + 220].copy_from_slice(&slot_bytes(pid, 25));
        bytes
    }

    fn entry(id: &str, save: SaveIdentity) -> Entry {
        Entry {
            id: id.to_string(),
            partner: "ana".into(),
            slot: 0,
            given_pid: 0x1111,
            given_bytes: crate::trade::hex_encode(&slot_bytes(0x1111, 25)),
            received_pid: 0x2222,
            received_bytes: crate::trade::hex_encode(&slot_bytes(0x2222, 25)),
            phase: JournalPhase::Prepared,
            received_slot: 1,
            role: "proposer".into(),
            save,
        }
    }

    #[test]
    fn the_trainer_identity_is_read_from_the_first_slot() {
        let bytes = slot_bytes(42, 25);
        assert_eq!(trainer_id_from_first_slot(&bytes, None), Some((7, 9)));
        assert_eq!(trainer_id_from_first_slot(&[0u8; 10], None), None);
    }

    #[test]
    fn the_save_identity_is_the_path_plus_the_trainer_ids() {
        let ram = ram_with_first_slot(42);
        let identity = save_identity(
            Some(Path::new("/games/copy.sav")),
            &ram,
            layout(),
            None,
        )
        .expect("identity");
        assert_eq!(
            identity,
            SaveIdentity {
                path: "/games/copy.sav".into(),
                tid: 7,
                sid: 9,
            }
        );
    }

    #[test]
    fn enforcement_ignores_entries_for_another_save() {
        let mine = SaveIdentity {
            path: "/games/mine.sav".into(),
            tid: 7,
            sid: 9,
        };
        let other = SaveIdentity {
            path: "/games/mine.sav".into(),
            tid: 8,
            sid: 9,
        };
        let entries = vec![
            entry("a", mine.clone()),
            entry("b", other),
            entry("c", mine.clone()),
        ];
        let ids: Vec<String> = entries_for_save(&entries, &mine)
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, vec!["a".to_string(), "c".to_string()]);
    }
}
