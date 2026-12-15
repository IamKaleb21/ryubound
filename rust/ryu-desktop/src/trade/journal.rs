//! The trade journal: an append-only JSONL record of every trade before RAM is touched, so a crash
//! or an unsaved quit can be reconciled at the next session start.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::protocol::WriteJob;

/// The journal's own phases: `pending` (recorded before the RAM write), `written` (RAM verified),
/// `saved` (the battery save containing it reached disk).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JournalPhase {
    Pending,
    Written,
    Saved,
}

/// One journal line: the trade with this player's local slot and both records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub partner: String,
    pub slot: u8,
    pub given_pid: u32,
    /// Lowercase hex of the 220-byte raw slot given away.
    pub given_bytes: String,
    pub received_pid: u32,
    /// Lowercase hex of the 220-byte raw slot received.
    pub received_bytes: String,
    pub phase: JournalPhase,
}

impl Entry {
    /// The pending line for a confirmed write job.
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
        }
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

    /// Append one entry line and flush it to disk.
    pub fn append(&self, entry: &Entry) -> Result<(), String> {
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

    /// The latest line for each id, in first-seen order.
    pub fn entries(&self) -> Result<Vec<Entry>, String> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(format!("cannot read {}: {err}", self.path.display())),
        };
        let mut entries: Vec<Entry> = Vec::new();
        for (line_no, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<Entry>(line) {
                Ok(entry) => {
                    if let Some(existing) = entries.iter_mut().find(|e| e.id == entry.id) {
                        *existing = entry;
                    } else {
                        entries.push(entry);
                    }
                }
                Err(err) => eprintln!(
                    "trade journal {}:{}: ignored a malformed line ({err})",
                    self.path.display(),
                    line_no + 1
                ),
            }
        }
        Ok(entries)
    }

    /// Append `entry` unless this id already has any line.
    pub fn ensure(&self, entry: &Entry) -> Result<bool, String> {
        if self.entries()?.iter().any(|e| e.id == entry.id) {
            return Ok(false);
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
    use crate::trade::protocol::WriteJob;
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
