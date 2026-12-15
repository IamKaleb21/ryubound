//! Binder recovery events from the journal: at session start every non-saved entry of this save
//! becomes a `trade` event again, and an entry whose given Pokémon is no longer in the party gets
//! the existing `error` field asking the player to put it back.

use serde_json::{Value, json};

use super::identity::{SaveIdentity, entries_for_save};
use super::journal::{Entry, JournalPhase};

/// Decode a `<mon>` page object from a journal entry's raw slot (with `slot` added), or `None`
/// when it cannot be decoded.
fn mon_from_hex(hex: &str, pid: u32, slot: u8, tables: Option<&Value>) -> Option<Value> {
    if hex.len() != super::protocol::SLOT_LEN * 2 {
        return None;
    }
    let mon = ryu_core::port::party5::parse_mon5(hex.to_string(), tables.cloned()).ok()??;
    if mon.get("pid").and_then(Value::as_u64) != Some(u64::from(pid)) {
        return None;
    }
    let mut mon = mon;
    mon["slot"] = json!(slot);
    Some(mon)
}

/// What to call a recovered mon in the error text.
fn mon_name(mon: Option<&Value>) -> String {
    let Some(mon) = mon else {
        return "the Pokémon you gave".to_string();
    };
    if let Some(name) = mon.get("nickname").and_then(Value::as_str)
        && !name.trim().is_empty()
    {
        return name.to_string();
    }
    if let Some(name) = mon.get("name").and_then(Value::as_str)
        && !name.trim().is_empty()
    {
        return name.to_string();
    }
    if let Some(species) = mon.get("species") {
        if let Some(text) = species.as_str()
            && !text.trim().is_empty()
        {
            return text.to_string();
        }
        if let Some(number) = species.as_u64() {
            return format!("#{number}");
        }
    }
    "the Pokémon you gave".to_string()
}

/// The `trade` objects the Binder shows again for the non-saved journal entries of this save.
/// Entries whose given PID is no longer anywhere in the party are published as `failed` with an
/// `error` asking the player to put the Pokémon back.
#[must_use]
pub fn recovery_trades(
    entries: &[Entry],
    identity: &SaveIdentity,
    party_pids: &[u32],
    tables: Option<&Value>,
) -> Vec<Value> {
    entries_for_save(entries, identity)
        .into_iter()
        .filter(|entry| entry.phase != JournalPhase::Saved)
        .map(|entry| {
            let has_given = party_pids.contains(&entry.given_pid);
            let has_received = party_pids.contains(&entry.received_pid);
            let give = mon_from_hex(&entry.given_bytes, entry.given_pid, entry.slot, tables);
            let get = mon_from_hex(
                &entry.received_bytes,
                entry.received_pid,
                entry.received_slot,
                tables,
            );
            let role = if entry.role == "partner" {
                "partner"
            } else {
                "proposer"
            };
            let mut trade = json!({
                "id": entry.id,
                "role": role,
                "partner": entry.partner,
                "phase": "written",
                "give": give,
                "get": get,
            });
            if !has_given && !has_received {
                trade["phase"] = json!("failed");
                trade["error"] = json!(format!(
                    "Put {} back in your party to finish the trade.",
                    mon_name(trade.get("give"))
                ));
            }
            trade
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trade::hex_encode;
    use crate::trade::journal::JournalPhase;
    use crate::trade::test_support::slot_bytes;

    fn entry(id: &str, save: SaveIdentity) -> Entry {
        Entry {
            id: id.to_string(),
            partner: "ana".into(),
            slot: 0,
            given_pid: 0x1111,
            given_bytes: hex_encode(&slot_bytes(0x1111, 25)),
            received_pid: 0x2222,
            received_bytes: hex_encode(&slot_bytes(0x2222, 25)),
            phase: JournalPhase::Prepared,
            received_slot: 2,
            role: "partner".into(),
            save,
        }
    }

    fn identity() -> SaveIdentity {
        SaveIdentity {
            path: "/games/copy.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        }
    }

    #[test]
    fn a_non_saved_entry_reminds_the_player_to_save() {
        let entries = vec![entry("t1", identity())];
        let trades = recovery_trades(&entries, &identity(), &[0x2222, 0x3333], None);
        assert_eq!(trades.len(), 1);
        let trade = &trades[0];
        assert_eq!(trade["id"], "t1");
        assert_eq!(trade["role"], "partner");
        assert_eq!(trade["phase"], "written");
        assert!(trade.get("error").is_none());
        assert_eq!(trade["give"]["slot"], 0);
        assert_eq!(trade["give"]["nickname"], "PIKA");
        assert_eq!(trade["get"]["slot"], 2);
    }

    #[test]
    fn a_missing_given_pid_asks_the_player_to_put_it_back() {
        let entries = vec![entry("t1", identity())];
        let trades = recovery_trades(&entries, &identity(), &[0x3333], None);
        let trade = &trades[0];
        assert_eq!(trade["phase"], "failed");
        let error = trade["error"].as_str().expect("error text");
        assert!(error.contains("Put PIKA back in your party"), "{error}");
    }

    #[test]
    fn saved_entries_and_other_saves_are_not_published() {
        let mut saved = entry("saved", identity());
        saved.phase = JournalPhase::Saved;
        let other = SaveIdentity {
            path: "/games/other.sav".into(),
            tid: 7,
            sid: 9,
            name: "Kaehre".into(),
        };
        let entries = vec![saved, entry("other", other)];
        assert!(recovery_trades(&entries, &identity(), &[0x2222], None).is_empty());
    }
}
