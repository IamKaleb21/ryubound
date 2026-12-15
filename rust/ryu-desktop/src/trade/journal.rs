//! The trade journal: an append-only JSONL record bound to one save, fsynced after every append.
//! A trade is durably `prepared` before its data is acknowledged and `committed` before any RAM
//! write; entries are parsed line by line from bytes so a torn UTF-8 tail never hides earlier lines.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::identity::SaveIdentity;
use super::protocol::WriteJob;

fn default_role() -> String {
    "proposer".to_string()
}

/// The journal's own phases: `pending` (legacy), `prepared` (I durably hold the partner's data),
/// `committed` (the partner acked my data, so it is prepared too; the only phase a RAM write or
/// enforcement may act on), `aborted` (the partner was not prepared), `written` (RAM verified),
/// `saved` (the battery save persisted it and settled).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JournalPhase {
    Pending,
    Prepared,
    Committed,
    Aborted,
    Written,
    Saved,
}

/// One journal line: the trade with this player's local slot, both records and its save identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub partner: String,
    /// This player's local slot that holds the given PID.
    pub slot: u8,
    pub given_pid: u32,
    /// Lowercase hex of the 220-byte raw slot given away.
    pub given_bytes: String,
    pub received_pid: u32,
    /// Lowercase hex of the 220-byte raw slot received.
    pub received_bytes: String,
    pub phase: JournalPhase,
    /// The partner's slot the received record came from (for display only).
    #[serde(default)]
    pub received_slot: u8,
    /// `proposer` or `partner`: this player's role in the trade.
    #[serde(default = "default_role")]
    pub role: String,
    /// The save this entry belongs to; enforcement only touches entries of the running save.
    #[serde(default)]
    pub save: SaveIdentity,
}

impl Entry {
    /// The legacy pending line for a write job (test helper).
    #[cfg(test)]
    pub fn pending(job: &WriteJob) -> Entry {
        Entry {
            id: job.id.clone(),
            partner: job.partner.clone(),
            slot: job.slot,
            given_pid: job.given_pid,
            given_bytes: super::hex_encode(&job.given_bytes),
            received_pid: job.received_pid,
            received_bytes: super::hex_encode(&job.received_bytes),
            phase: JournalPhase::Pending,
            received_slot: job.received_slot,
            role: job.role.as_str().to_string(),
            save: SaveIdentity::default(),
        }
    }

    /// The durable prepared line for a trade whose data has been received but not yet acknowledged.
    pub fn prepared(job: &WriteJob, save: SaveIdentity) -> Entry {
        Entry {
            id: job.id.clone(),
            partner: job.partner.clone(),
            slot: job.slot,
            given_pid: job.given_pid,
            given_bytes: super::hex_encode(&job.given_bytes),
            received_pid: job.received_pid,
            received_bytes: super::hex_encode(&job.received_bytes),
            phase: JournalPhase::Prepared,
            received_slot: job.received_slot,
            role: job.role.as_str().to_string(),
            save,
        }
    }

    /// An aborted line for a trade that never reached `prepared` on this side (the partner checked
    /// it and it was not prepared on both sides).
    pub fn aborted(job: &WriteJob, save: SaveIdentity) -> Entry {
        Entry {
            id: job.id.clone(),
            partner: job.partner.clone(),
            slot: job.slot,
            given_pid: job.given_pid,
            given_bytes: super::hex_encode(&job.given_bytes),
            received_pid: job.received_pid,
            received_bytes: super::hex_encode(&job.received_bytes),
            phase: JournalPhase::Aborted,
            received_slot: job.received_slot,
            role: job.role.as_str().to_string(),
            save,
        }
    }

    fn same_trade(&self, other: &Entry) -> bool {
        self.id == other.id
            && self.partner == other.partner
            && self.slot == other.slot
            && self.given_pid == other.given_pid
            && self.given_bytes == other.given_bytes
            && self.received_pid == other.received_pid
            && self.received_bytes == other.received_bytes
            && self.received_slot == other.received_slot
            && self.role == other.role
            && self.save == other.save
    }
}

/// The journal file on disk.
#[derive(Clone, Debug)]
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    pub fn new(path: impl Into<PathBuf>) -> Journal {
        Journal { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Repair a non-newline-terminated tail: a valid final entry gets its newline back; a torn
    /// (invalid UTF-8 or unparseable) final line is dropped. Runs before every append.
    fn repair_torn_tail(&self) -> Result<(), String> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(format!("cannot read {}: {err}", self.path.display())),
        };
        if bytes.is_empty() || bytes.last() == Some(&b'\n') {
            return Ok(());
        }
        let tail_start = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        let tail = &bytes[tail_start..];
        let valid = std::str::from_utf8(tail)
            .ok()
            .map(str::trim)
            .is_some_and(|text| !text.is_empty() && serde_json::from_str::<Entry>(text).is_ok());
        let fixed = if valid {
            let mut fixed = bytes;
            fixed.push(b'\n');
            fixed
        } else {
            bytes[..tail_start].to_vec()
        };
        crate::emu::sram::write_atomic(&self.path, &fixed)
            .map_err(|err| format!("cannot repair {}: {err}", self.path.display()))
    }

    /// Append one entry line, flush it and fsync it to disk.
    pub fn append(&self, entry: &Entry) -> Result<(), String> {
        self.repair_torn_tail()?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
        let mut line = serde_json::to_string(entry)
            .map_err(|err| format!("cannot encode a trade journal entry: {err}"))?;
        line.push('\n');
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|err| format!("cannot open {}: {err}", self.path.display()))?;
        file.write_all(line.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|err| format!("cannot write {}: {err}", self.path.display()))
    }

    /// The latest line for each id, in first-seen order. Reads bytes line by line: a torn
    /// non-newline-terminated final line that is invalid UTF-8 or unparseable is dropped; any other
    /// bad line is reported and skipped without blocking the rest.
    pub fn entries(&self) -> Result<Vec<Entry>, String> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(format!("cannot read {}: {err}", self.path.display())),
        };
        let mut entries: Vec<Entry> = Vec::new();
        let mut start = 0usize;
        let mut line_no = 0usize;
        while start < bytes.len() {
            let newline = bytes[start..].iter().position(|byte| *byte == b'\n');
            let (end, terminated) = match newline {
                Some(pos) => (start + pos, true),
                None => (bytes.len(), false),
            };
            let segment = &bytes[start..end];
            let is_final_unterminated = !terminated;
            start = if terminated { end + 1 } else { bytes.len() };
            line_no += 1;
            if segment.is_empty() {
                continue;
            }
            let Ok(text) = std::str::from_utf8(segment) else {
                if is_final_unterminated {
                    eprintln!(
                        "trade journal {}:{}: dropped a torn final line (invalid UTF-8)",
                        self.path.display(),
                        line_no
                    );
                } else {
                    eprintln!(
                        "trade journal {}:{}: ignored a malformed line (invalid UTF-8)",
                        self.path.display(),
                        line_no
                    );
                }
                continue;
            };
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            match serde_json::from_str::<Entry>(text) {
                Ok(entry) => {
                    if let Some(existing) = entries.iter_mut().find(|e| e.id == entry.id) {
                        *existing = entry;
                    } else {
                        entries.push(entry);
                    }
                }
                Err(err) => {
                    if is_final_unterminated {
                        eprintln!(
                            "trade journal {}:{}: dropped a torn final line ({err})",
                            self.path.display(),
                            line_no
                        );
                    } else {
                        eprintln!(
                            "trade journal {}:{}: ignored a malformed line ({err})",
                            self.path.display(),
                            line_no
                        );
                    }
                }
            }
        }
        Ok(entries)
    }

    /// The latest line for one trade id, if any.
    pub fn latest(&self, id: &str) -> Result<Option<Entry>, String> {
        Ok(self.entries()?.into_iter().find(|entry| entry.id == id))
    }

    /// Append `entry` unless this id already has any line (test helper).
    #[cfg(test)]
    pub fn ensure(&self, entry: &Entry) -> Result<bool, String> {
        if self.entries()?.iter().any(|e| e.id == entry.id) {
            return Ok(false);
        }
        self.append(entry)?;
        Ok(true)
    }

    /// Record a prepared trade durably: append it unless the same id already holds the exact same
    /// content (idempotent), and refuse an id whose journaled content differs.
    pub fn ensure_prepared(&self, entry: &Entry) -> Result<bool, String> {
        if entry.phase != JournalPhase::Prepared {
            return Err("only a prepared entry can be recorded as prepared".to_string());
        }
        if let Some(existing) = self.latest(&entry.id)? {
            if existing.same_trade(entry) {
                return Ok(false);
            }
            return Err(format!(
                "the journal already holds trade {} with different contents",
                entry.id
            ));
        }
        self.append(entry)?;
        Ok(true)
    }

    /// Append a line with the same trade data and `phase`.
    pub fn mark(&self, id: &str, phase: JournalPhase) -> Result<(), String> {
        let mut entry = self
            .entries()?
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| format!("no trade journal entry for {id}"))?;
        entry.phase = phase;
        self.append(&entry)
    }

    /// Test-only journal primitive: mark every `written` entry `saved`. The runtime marks only the
    /// ids the save gate and party check allow (`Journal::mark`).
    #[cfg(test)]
    pub fn mark_written_saved(&self) -> Result<Vec<String>, String> {
        let written: Vec<Entry> = self
            .entries()?
            .into_iter()
            .filter(|e| e.phase == JournalPhase::Written)
            .collect();
        let mut ids = Vec::with_capacity(written.len());
        for mut entry in written {
            entry.phase = JournalPhase::Saved;
            self.append(&entry)?;
            ids.push(entry.id);
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;
    use crate::trade::protocol::{Role, WriteJob};
    use crate::trade::test_support::slot_bytes;

    fn job(id: &str) -> WriteJob {
        WriteJob {
            id: id.to_string(),
            partner: "ana".into(),
            slot: 1,
            given_pid: 0x1111,
            given_bytes: slot_bytes(0x1111, 25),
            received_pid: 0x2222,
            received_bytes: slot_bytes(0x2222, 25),
            received_slot: 2,
            role: Role::Proposer,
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
    fn an_entry_survives_append_and_read_back() {
        let dir = TempDir::new("journal-roundtrip");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let entry = Entry::pending(&job("t1"));
        journal.append(&entry).expect("append");
        assert_eq!(journal.entries().expect("entries"), vec![entry.clone()]);
        let text = std::fs::read_to_string(journal.path()).expect("read");
        assert_eq!(text.lines().count(), 1);
        let line: serde_json::Value = serde_json::from_str(text.trim()).expect("json line");
        assert_eq!(line["id"], "t1");
        assert_eq!(line["partner"], "ana");
        assert_eq!(line["slot"], 1);
        assert_eq!(line["given_pid"], 0x1111);
        assert_eq!(line["received_pid"], 0x2222);
        assert_eq!(line["phase"], "pending");
        assert_eq!(line["given_bytes"].as_str().map(str::len), Some(440));
    }

    #[test]
    fn later_lines_replace_the_phase_of_the_same_trade() {
        let dir = TempDir::new("journal-fold");
        let journal = Journal::new(dir.file("trades.jsonl"));
        journal.append(&Entry::pending(&job("t1"))).expect("pending");
        journal.append(&Entry::pending(&job("t2"))).expect("pending");
        journal.mark("t1", JournalPhase::Written).expect("written");
        let entries = journal.entries().expect("entries");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "t1");
        assert_eq!(entries[0].phase, JournalPhase::Written);
        assert_eq!(entries[1].phase, JournalPhase::Pending);
        assert_eq!(std::fs::read_to_string(journal.path()).unwrap().lines().count(), 3);
    }

    #[test]
    fn ensure_only_appends_once_per_trade() {
        let dir = TempDir::new("journal-ensure");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let entry = Entry::pending(&job("t1"));
        assert!(journal.ensure(&entry).expect("first"));
        assert!(!journal.ensure(&entry).expect("second"));
        assert_eq!(journal.entries().expect("entries").len(), 1);
    }

    #[test]
    fn a_torn_tail_is_repaired_before_the_next_append() {
        let dir = TempDir::new("journal-torn");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let first = serde_json::to_string(&Entry::pending(&job("t1"))).expect("json");
        std::fs::write(journal.path(), format!("{first}\n{{\"id\":\"torn\"")).expect("torn");
        journal.append(&Entry::pending(&job("t2"))).expect("append");

        let text = std::fs::read_to_string(journal.path()).expect("read");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        let ids: Vec<String> = lines
            .iter()
            .map(|line| {
                serde_json::from_str::<Entry>(line)
                    .expect("each line is a valid entry")
                    .id
            })
            .collect();
        assert_eq!(ids, vec!["t1".to_string(), "t2".to_string()]);
        assert_eq!(journal.entries().expect("entries").len(), 2);
    }

    #[test]
    fn a_torn_utf8_tail_still_recovers_earlier_entries_and_is_repaired() {
        let dir = TempDir::new("journal-torn-utf8");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let first = serde_json::to_string(&Entry::pending(&job("t1"))).expect("json");
        let mut bytes = format!("{first}\n").into_bytes();
        // A cut inside a multi-byte UTF-8 character, with no trailing newline.
        bytes.extend_from_slice(&[b'{', b'"', 0xC3]);
        std::fs::write(journal.path(), &bytes).expect("torn utf8");
        let entries = journal.entries().expect("earlier entries survive a torn UTF-8 tail");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "t1");

        journal.append(&Entry::pending(&job("t2"))).expect("append");
        let text = std::fs::read_to_string(journal.path()).expect("read");
        let ids: Vec<String> = text
            .lines()
            .map(|line| serde_json::from_str::<Entry>(line).expect("valid line").id)
            .collect();
        assert_eq!(ids, vec!["t1".to_string(), "t2".to_string()]);
    }

    #[test]
    fn a_malformed_middle_line_is_reported_and_skipped_without_blocking_the_rest() {
        let dir = TempDir::new("journal-middle");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let first = serde_json::to_string(&Entry::pending(&job("t1"))).expect("json");
        let last = serde_json::to_string(&Entry::pending(&job("t2"))).expect("json");
        let mut bytes = format!("{first}\n").into_bytes();
        bytes.extend_from_slice(&[b'n', b'o', b't', b' ', 0xC3, b'\n']);
        bytes.extend_from_slice(format!("{last}\n").as_bytes());
        std::fs::write(journal.path(), bytes).expect("middle");
        let entries = journal.entries().expect("rest recovers");
        let ids: Vec<String> = entries.into_iter().map(|entry| entry.id).collect();
        assert_eq!(ids, vec!["t1".to_string(), "t2".to_string()]);
    }

    #[test]
    fn a_prepared_entry_roundtrips_with_its_save_identity_and_refuses_other_contents() {
        let dir = TempDir::new("journal-prepared");
        let journal = Journal::new(dir.file("trades.jsonl"));
        let entry = Entry::prepared(&job("t1"), identity());
        assert!(journal.ensure_prepared(&entry).expect("first"));
        assert!(!journal.ensure_prepared(&entry).expect("idempotent"));
        assert_eq!(journal.latest("t1").expect("latest"), Some(entry.clone()));
        assert_eq!(entry.phase, JournalPhase::Prepared);
        assert_eq!(entry.save, identity());
        assert_eq!(entry.received_slot, 2);
        assert_eq!(entry.role, "proposer");

        let mut different = entry;
        different.given_pid = 0x9999;
        let error = journal
            .ensure_prepared(&different)
            .expect_err("different contents");
        assert!(error.contains("different contents"), "{error}");
    }

    #[test]
    fn a_missing_journal_is_empty() {
        let dir = TempDir::new("journal-missing");
        let journal = Journal::new(dir.file("trades.jsonl"));
        assert!(journal.entries().expect("entries").is_empty());
    }

    #[test]
    fn only_written_entries_are_marked_saved_by_a_save() {
        let dir = TempDir::new("journal-saved");
        let journal = Journal::new(dir.file("trades.jsonl"));
        journal.append(&Entry::pending(&job("pending"))).expect("pending");
        journal.append(&Entry::pending(&job("written"))).expect("written");
        journal.mark("written", JournalPhase::Written).expect("mark");
        journal.append(&Entry::pending(&job("saved"))).expect("saved");
        journal.mark("saved", JournalPhase::Written).expect("mark");
        journal.mark("saved", JournalPhase::Saved).expect("mark");

        let ids = journal.mark_written_saved().expect("save");
        assert_eq!(ids, vec!["written".to_string()]);
        let phases: Vec<(String, JournalPhase)> = journal
            .entries()
            .expect("entries")
            .into_iter()
            .map(|e| (e.id, e.phase))
            .collect();
        assert_eq!(
            phases,
            vec![
                ("pending".into(), JournalPhase::Pending),
                ("written".into(), JournalPhase::Saved),
                ("saved".into(), JournalPhase::Saved),
            ]
        );
    }
}
