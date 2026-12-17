//! Binder recovery events from the journal: at session start committed/written entries of this save
//! become `trade` events again (save reminder, or an error for a missing given PID / duplicate
//! received PID), and a prepared-but-uncommitted entry shows the waiting-for-partner error.
//! Entries superseded by a later committed/written/saved trade of what they received are not
//! republished.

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

fn base_trade(entry: &Entry, party_pids: &[u32], tables: Option<&Value>) -> Value {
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
    let _ = party_pids;
    json!({
        "id": entry.id,
        "role": role,
        "partner": entry.partner,
        "phase": "written",
        "give": give,
        "get": get,
    })
}

/// The `trade` objects the Binder shows again for the journal entries of this save: committed or
/// written entries give the save reminder (or an error when the given PID is missing or the
/// received PID is already in the party), a prepared-but-uncommitted entry waits for the partner,
/// and saved/aborted/pending entries are not shown.
#[must_use]
pub fn recovery_trades(
    entries: &[Entry],
    identity: &SaveIdentity,
    party_pids: &[u32],
    tables: Option<&Value>,
) -> Vec<Value> {
    entries_for_save(entries, identity)
        .into_iter()
        .filter_map(|entry| {
            if super::executor::is_superseded(entries, identity, &entry) {
                return None;
            }
            let has_given = party_pids.contains(&entry.given_pid);
            let has_received = party_pids.contains(&entry.received_pid);
            let mut trade = base_trade(&entry, party_pids, tables);
            match entry.phase {
                JournalPhase::Saved | JournalPhase::Aborted | JournalPhase::Pending => None,
                JournalPhase::Prepared => {
                    trade["phase"] = json!("failed");
                    trade["error"] = json!(format!(
                        "Waiting for {} to finish the trade",
                        entry.partner
                    ));
                    Some(trade)
                }
                JournalPhase::Committed => {
                    if has_received {
                        trade["phase"] = json!("failed");
                        trade["error"] = json!(super::executor::DUPLICATE_ERROR);
                    } else if !has_given {
                        trade["phase"] = json!("failed");
                        trade["error"] = json!(format!(
                            "Put {} back in your party to finish the trade.",
                            mon_name(trade.get("give"))
                        ));
                    }
                    Some(trade)
                }
                JournalPhase::Written => {
                    if !has_given && !has_received {
                        trade["phase"] = json!("failed");
                        trade["error"] = json!(format!(
                            "Put {} back in your party to finish the trade.",
                            mon_name(trade.get("give"))
                        ));
                    }
                    Some(trade)
                }
            }
        })
        .collect()
}

/// The page event for an aborted journal entry.
#[must_use]
pub fn aborted_trade(
    entry: &Entry,
    party_pids: &[u32],
    tables: Option<&Value>,
) -> Value {
    let mut trade = base_trade(entry, party_pids, tables);
    trade["phase"] = json!("failed");
    trade["error"] = json!("Trade aborted: the partner did not prepare it.");
    trade
}

/// The page event that closes a recovered trade's card once its save settled.
pub fn saved_trade(entry: &Entry, party_pids: &[u32], tables: Option<&Value>) -> Value {
    let mut trade = base_trade(entry, party_pids, tables);
    trade["phase"] = json!("saved");
    trade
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
            phase: JournalPhase::Committed,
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
        let trades = recovery_trades(&entries, &identity(), &[0x1111, 0x3333], None);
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
    fn a_recovered_entry_that_gets_saved_closes_its_card() {
        let mut saved = entry("t1", identity());
        saved.phase = JournalPhase::Saved;
        let trade = saved_trade(&saved, &[0x3333], None);
        assert_eq!(trade["id"], "t1");
        assert_eq!(trade["phase"], "saved");
        assert!(trade.get("error").is_none());
        assert_eq!(trade["get"]["slot"], 2, "the received Pokémon, where it sits now");
    }

    #[test]
    fn a_prepared_entry_waits_for_the_partner_instead_of_a_save_reminder() {
        let mut waiting = entry("t1", identity());
        waiting.phase = JournalPhase::Prepared;
        let trades = recovery_trades(&[waiting], &identity(), &[0x1111, 0x2222], None);
        let trade = &trades[0];
        assert_eq!(trade["phase"], "failed");
        assert_eq!(
            trade["error"],
            "Waiting for ana to finish the trade"
        );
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

    #[test]
    fn a_superseded_written_entry_is_not_republished_and_the_journal_is_untouched() {
        use crate::launcher::scratch::TempDir;
        use crate::trade::journal::Journal;

        let dir = TempDir::new("recovery-superseded");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let mut a = entry("a", identity());
        a.phase = JournalPhase::Written;
        let mut b = entry("b", identity());
        b.phase = JournalPhase::Written;
        b.given_pid = 0x2222;
        b.given_bytes = hex_encode(&slot_bytes(0x2222, 25));
        b.received_pid = 0x1111;
        b.received_bytes = hex_encode(&slot_bytes(0x1111, 25));
        journal.append(&a).expect("a");
        journal.append(&b).expect("b");

        let before = std::fs::read(journal.path()).expect("journal bytes");
        let entries = journal.entries().expect("entries");
        let trades = recovery_trades(&entries, &identity(), &[0x1111], None);
        let ids: Vec<&str> = trades
            .iter()
            .filter_map(|trade| trade["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["b"], "A was superseded by B and is not republished");
        assert_eq!(entries, vec![a, b], "the journal entries are untouched");
        assert_eq!(
            std::fs::read(journal.path()).expect("journal bytes"),
            before,
            "the journal file is untouched"
        );
    }

    #[test]
    fn trade_verifier_other_trainer_does_not_supersede_a_legacy_entry() {
        let active = identity();
        let mut legacy = active.clone();
        legacy.name.clear();
        let mut a = entry("a", legacy);
        a.phase = JournalPhase::Written;
        let mut b = entry("b", active.clone());
        b.phase = JournalPhase::Written;
        b.given_pid = a.received_pid;
        b.given_bytes = a.received_bytes.clone();
        b.received_pid = 0x3333;
        b.received_bytes = hex_encode(&slot_bytes(b.received_pid, 25));
        b.save.name = "Other".into();
        let cards = recovery_trades(&[a, b], &active, &[0x1111], None);
        assert_eq!(cards.iter().map(|c| c["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a"]);
    }
}
