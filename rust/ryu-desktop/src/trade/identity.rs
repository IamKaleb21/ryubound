//! The journal's save identity: the save file path plus the trainer's identity from the game's
//! trainer block (name, public ID and secret ID), binding entries to one save so another save's
//! trades are never enforced or restored into it.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::journal::Entry;
use crate::emu::ram::{RamSource, RamView};

/// Boundless trainer block offsets behind the save-block pointer (`ptr` at `0x02000024`).
const TRAINER_NAME_OFFSET: u32 = 0x19DF4;
const TRAINER_NAME_LEN: usize = 16;
const TRAINER_TID_OFFSET: u32 = 0x19E04;
const TRAINER_SID_OFFSET: u32 = 0x19E06;

/// One save: its file path and the trainer's public/secret ID and name.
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
    /// Trainer name from the save's trainer block.
    #[serde(default)]
    pub name: String,
}

impl SaveIdentity {
    /// Whether `other` belongs to this save. A legacy entry written before the trainer block was
    /// read (empty `name`) still matches by path and TID/SID; entries with a name must match it.
    #[must_use]
    pub fn matches(&self, other: &SaveIdentity) -> bool {
        self.path == other.path
            && self.tid == other.tid
            && self.sid == other.sid
            && (self.name == other.name || other.name.is_empty())
    }
}

/// Decode the 16-byte UTF-16LE trainer name, stopping at `0xFFFF` or NUL.
fn decode_trainer_name(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(TRAINER_NAME_LEN / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let unit = u16::from_le_bytes(*pair);
        if unit == 0xFFFF || unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

/// The save identity of the running session: the save path plus the trainer block's name, TID and
/// SID (`ptr+0x19DF4`, `ptr+0x19E04`, `ptr+0x19E06`; `ptr = u32 @ 0x02000024`).
pub fn save_identity(save_path: Option<&Path>, ram: &[u8]) -> Option<SaveIdentity> {
    let view = RamView::new(ram, RamSource::MemoryMap);
    let ptr = view.party_ptr()?;
    let name_at = ptr.checked_add(TRAINER_NAME_OFFSET)?;
    let name = decode_trainer_name(view.bytes_at(name_at, TRAINER_NAME_LEN)?);
    let tid_at = ptr.checked_add(TRAINER_TID_OFFSET)?;
    let tid_bytes = view.bytes_at(tid_at, 2)?;
    let tid = u16::from_le_bytes([tid_bytes[0], tid_bytes[1]]);
    let sid_at = ptr.checked_add(TRAINER_SID_OFFSET)?;
    let sid_bytes = view.bytes_at(sid_at, 2)?;
    let sid = u16::from_le_bytes([sid_bytes[0], sid_bytes[1]]);
    Some(SaveIdentity {
        path: save_path.map_or_else(String::new, |path| path.to_string_lossy().into_owned()),
        tid,
        sid,
        name,
    })
}

/// Only entries bound to this save identity are enforced or restored in the Binder.
#[must_use]
pub fn entries_for_save(entries: &[Entry], identity: &SaveIdentity) -> Vec<Entry> {
    entries
        .iter()
        .filter(|entry| identity.matches(&entry.save))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::ram::{self, DS_RAM_START};
    use crate::trade::journal::JournalPhase;
    use crate::trade::test_support::slot_bytes;

    const PTR: u32 = 0x0220_0000;

    fn off(addr: u32) -> usize {
        (addr - DS_RAM_START) as usize
    }

    /// Synthetic main RAM with the save-block pointer and the trainer block filled in.
    fn ram_with_trainer(name: &str, tid: u16, sid: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; (ram::DS_RAM_END - DS_RAM_START) as usize];
        bytes[off(ram::PARTY_PTR_ADDR)..off(ram::PARTY_PTR_ADDR) + 4]
            .copy_from_slice(&PTR.to_le_bytes());
        let name_at = off(PTR + TRAINER_NAME_OFFSET);
        bytes[name_at..name_at + TRAINER_NAME_LEN].fill(0xFF);
        for (i, unit) in name.encode_utf16().enumerate() {
            let at = name_at + i * 2;
            bytes[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
        let tid_at = off(PTR + TRAINER_TID_OFFSET);
        bytes[tid_at..tid_at + 2].copy_from_slice(&tid.to_le_bytes());
        let sid_at = off(PTR + TRAINER_SID_OFFSET);
        bytes[sid_at..sid_at + 2].copy_from_slice(&sid.to_le_bytes());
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
    fn the_save_identity_comes_from_the_trainer_block_and_save_path() {
        let ram_bytes = ram_with_trainer("Kaehre", 1264, 21239);
        let identity = save_identity(Some(Path::new("/games/copy.sav")), &ram_bytes)
            .expect("identity");
        assert_eq!(
            identity,
            SaveIdentity {
                path: "/games/copy.sav".into(),
                tid: 1264,
                sid: 21239,
                name: "Kaehre".into(),
            }
        );
    }

    #[test]
    fn a_legacy_stopgap_entry_still_matches_the_same_save() {
        let current = SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        };
        let legacy = SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: String::new(),
        };
        assert!(current.matches(&legacy), "empty legacy name matches by path/TID/SID");
        let other_name = SaveIdentity {
            name: "Beto".into(),
            ..current.clone()
        };
        assert!(!current.matches(&other_name));
    }

    #[test]
    fn enforcement_ignores_entries_for_another_save() {
        let mine = SaveIdentity {
            path: "/games/mine.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        };
        let other = SaveIdentity {
            path: "/games/mine.sav".into(),
            tid: 8,
            sid: 9,
            name: "Kaehre".into(),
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
