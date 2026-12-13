//! The battle in progress, as the Gen 5 game shows it: wild or trainer, the foe (species, level,
//! gender, shininess, HP, status, moves) and which of the player's team is out.
//!
//! The reading is souldew's Gen 5 path (`shared/live/parse.mjs`: the battle's own structs, the two
//! battle orders, the heap's party copies), ported in the gated `battle-g5-rs` crate. This module
//! only finds the RAM windows the port needs and turns its answer into the relay's `fight` object.
//!
//! What is deliberately not read:
//! - the foe's moves are **ids** (the copy's four move numbers): the moves table that names them is
//!   T1's (`moves.rs`);
//! - `types` is `null`: the Gen 5 battle struct holds no type ids, and species types come from the
//!   ROM's personal data (T1's `types.rs`). Never guessed from the species here.
//! - catch chance (`catch`) is T1's `catch.rs`;
//! - doubles: souldew's Gen 5 path reads one foe and one active slot per side (no `foes`/`actives`),
//!   so a double battle reads as its lead pair. Double battles are an open issue for S7.
//!
//! The species table is the hack's (`names::species_table`, souldew's `sp5`) so a Boundless number
//! maps to its National Dex id the same way the party reader does it.

use serde_json::{Value, json};

use crate::party::Mon;

/// Base of DS main RAM: the slice handed to [`read_fight`] starts here.
pub const DS_RAM_START: u32 = 0x0200_0000;
/// The battle's heap: where the battle structs and the pointer arrays live (souldew `BASE`).
const HEAP_START: u32 = 0x0220_0000;
/// `0x200000`: the heap window the battle reader scans.
const HEAP_LEN: usize = 0x20_0000;
/// One encrypted Gen 5 party Pokémon.
const PK5_LEN: usize = 220;
/// At most this many party-core candidates per read (souldew `scanStep`'s `.slice(0, 24)`).
const CANDIDATES: usize = 24;

/// `kind` of the battle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wild,
    Trainer,
}

/// One opponent as the contract's `foes[]` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foe {
    /// National Dex id, through the species table.
    pub species: u16,
    pub level: u8,
    /// `"M"`, `"F"` or `null` (`"-"`, genderless).
    pub gender: Option<String>,
    pub shiny: bool,
    pub hp: u16,
    pub max_hp: u16,
    /// `"PSN"`, `"TOX"`, `"PAR"`, `"SLP"`, `"BRN"`, `"FRZ"` or `None`.
    pub status: Option<String>,
    /// Move ids, in the copy's order (T1's moves table names them).
    pub moves: Vec<u16>,
}

/// One of the player's Pokémon that is out, as the battle's own structs see it.
///
/// The party struct lags behind while a battle runs (`research/live_ram.md` §5): it keeps the HP the
/// mon had when the battle started. souldew reads the live values out of the battle structs, and so
/// does this: the caller overlays them on the party member at [`Active::slot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    /// Index into the save party, the same numbering as [`Fight::active`].
    pub slot: usize,
    pub hp: u16,
    pub max_hp: u16,
    /// `"PSN"`, `"TOX"`, `"PAR"`, `"SLP"`, `"BRN"`, `"FRZ"` or `None`.
    pub status: Option<String>,
}

/// The battle as the relay forwards it (contract v2's `fight`, minus `catch`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fight {
    pub kind: Kind,
    /// Indexes into the save party of the Pokémon that are out (one for the Gen 5 path).
    pub active: Vec<usize>,
    /// The active members' live HP and status, from the battle structs (empty when unknown).
    pub ours: Vec<Active>,
    pub foes: Vec<Foe>,
}

impl Fight {
    /// The `fight` object of the relay message. `types` is `null` and the moves are ids: T1's
    /// types and moves tables fill them in (T4 wires it).
    pub fn to_json(&self) -> Value {
        json!({
            "kind": match self.kind { Kind::Wild => "wild", Kind::Trainer => "trainer" },
            "active": self.active,
            "foes": self.foes.iter().map(Foe::to_json).collect::<Vec<_>>(),
        })
    }

    /// One `battle-g5-rs` battle answer as plain fields. `None` for an answer that is no battle.
    fn from_battle(v: &Value) -> Option<Self> {
        let kind = match v["kind"].as_str()? {
            "wild" => Kind::Wild,
            "trainer" => Kind::Trainer,
            _ => return None,
        };
        let mut foes: Vec<Foe> = Vec::new();
        if let Some(list) = v["foes"].as_array().filter(|l| !l.is_empty()) {
            for foe in list {
                if let Some(f) = Foe::from_battle(foe) {
                    foes.push(f);
                }
            }
        } else if let Some(f) = Foe::from_battle(&v["enemy"]) {
            foes.push(f);
        }
        if foes.is_empty() {
            return None;
        }
        let active = v["active"]["index"]
            .as_u64()
            .map(|i| vec![i as usize])
            .unwrap_or_default();
        let ours = match &v["active"] {
            Value::Array(list) => list.iter().filter_map(Active::from_battle).collect(),
            single => Active::from_battle(single).into_iter().collect(),
        };
        Some(Self {
            kind,
            active,
            ours,
            foes,
        })
    }
}

impl Active {
    /// One `battle5-rs` active entry (`{index, hp, maxHp, status}`) as plain fields; `None` when the
    /// game did not give the HP (an unknown stays unknown, never a zero the page would draw).
    fn from_battle(v: &Value) -> Option<Self> {
        Some(Self {
            slot: usize::try_from(v["index"].as_u64()?).ok()?,
            hp: u16_field(v, "hp")?,
            max_hp: u16_field(v, "maxHp")?,
            status: v["status"].as_i64().and_then(status_label).map(str::to_string),
        })
    }
}

impl Foe {
    fn to_json(&self) -> Value {
        json!({
            "species": self.species,
            "name": Value::Null,
            "level": self.level,
            "gender": self.gender,
            "shiny": self.shiny,
            "hp": self.hp,
            "maxHp": self.max_hp,
            "status": self.status,
            "types": Value::Null,
            "moves": self.moves,
        })
    }

    fn from_battle(v: &Value) -> Option<Self> {
        Some(Self {
            species: u16_field(v, "species")?,
            level: u8_field(v, "level")?,
            gender: match v["gender"].as_str() {
                Some("M") => Some("M".to_string()),
                Some("F") => Some("F".to_string()),
                _ => None,
            },
            shiny: v["shiny"].as_bool().unwrap_or(false),
            hp: u16_field(v, "hp")?,
            max_hp: u16_field(v, "maxHp")?,
            status: v["status"].as_i64().and_then(status_label).map(str::to_string),
            moves: v["moves"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(Value::as_u64)
                        .map(|m| m as u16)
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

/// Gen 3/4 status bits (`gen5Status`) as the contract's labels: sleep bits 0–2, `0x40` paralysis,
/// `0x20` freeze, `0x10` burn, `0x08` poison, toxic with `0x80`. Anything else is unknown.
fn status_label(bits: i64) -> Option<&'static str> {
    match bits {
        0 => None,
        1..=7 => Some("SLP"),
        0x40 => Some("PAR"),
        0x20 => Some("FRZ"),
        0x10 => Some("BRN"),
        0x08 => Some("PSN"),
        0x88 => Some("TOX"),
        _ => None,
    }
}

fn u16_field(v: &Value, name: &str) -> Option<u16> {
    let n = v[name].as_u64()?;
    u16::try_from(n).ok()
}

fn u8_field(v: &Value, name: &str) -> Option<u8> {
    let n = v[name].as_u64()?;
    u8::try_from(n).ok()
}

/// Keeps what souldew's per-session reader keeps between polls: the copies seen, the ones retired
/// when a battle ended, the struct cache and the two battle orders. [`read_fight`] is the pure
/// one-shot; a caller that polls should keep a reader instead.
#[derive(Debug)]
pub struct FightReader {
    /// `{ "sp5": ... }`, the hack's species table for `party5-rs` (`None` for retail numbers).
    tables: Option<Value>,
    /// `state.seenCopies`: `[address, copyKey]` pairs.
    seen: Value,
    /// `state.staleCopies`: copy keys left over from an earlier battle.
    stale: Value,
    /// `state.g5mons`: `{ byPid: [[pid, [address, ...]], ...] }`.
    structs: Value,
    /// `state.g5order` / `state.g5foeOrder`.
    orders: Value,
}

impl Default for FightReader {
    fn default() -> Self {
        Self::new(None)
    }
}

impl FightReader {
    /// `species` is a hack's species table (souldew's `sp5`: game number → National Dex). Without
    /// one, only retail numbers read, exactly as the party reader treats it.
    pub fn new(species: Option<Value>) -> Self {
        Self {
            tables: species.map(|sp5| json!({ "sp5": sp5 })),
            seen: json!([]),
            stale: json!([]),
            structs: json!({ "byPid": [] }),
            orders: Value::Null,
        }
    }

    /// Read the battle out of this main-RAM slice (`ram` starts at [`DS_RAM_START`]) and the save
    /// party. `None` outside a battle, for a catching demo (not the player's battle), and when the
    /// RAM read is too short to hold the battle heap.
    pub fn update(&mut self, ram: &[u8], party: &[Mon]) -> Option<Fight> {
        if party.is_empty() {
            return None;
        }
        let heap = heap_hex(ram)?;
        let party = party_json(party);
        let copies = self.copies(ram)?;
        let enemy = battle_g5_rs::port::battle5_enemy(
            party.clone(),
            copies.clone(),
            Some(json!({ "seen": self.seen, "stale": self.stale })),
            true,
        )
        .ok()?;
        // (the copies seen and retired are the session's memory, whatever this read decides)
        self.seen = enemy["seen"].clone();
        self.stale = enemy["stale"].clone();
        if !enemy["demo"].is_null() {
            return None; // a catching demo: an NPC's battle, never the player's
        }
        let foe = enemy["enemy"]["mons"].as_array().cloned()?;
        if foe.is_empty() {
            return None;
        }
        let mine = enemy["mine"]["mons"].as_array().cloned();
        let copies = enemy["copies"].as_array().cloned()?;

        // gen5Structs reads both sides' mons: the battle copy's order does not matter, the PID does.
        let mut mons = foe.clone();
        mons.extend(party.iter().cloned());
        let structs = battle_g5_rs::port::battle5_structs(
            heap.clone(),
            HEAP_START as f64,
            mons,
            copies.clone(),
            Some(self.structs.clone()),
            true,
        )
        .ok()?;
        self.structs = json!({ "byPid": structs["byPid"] });

        let battle = battle_g5_rs::port::battle5_fight(
            heap,
            HEAP_START as f64,
            party,
            foe,
            mine,
            copies,
            structs["structs"].as_array().cloned().unwrap_or_default(),
            Some(self.orders.clone()),
            true,
        )
        .ok()?;
        self.orders = battle["orders"].clone();
        Fight::from_battle(&battle["fight"])
    }

    /// A battle ended: remember what every copy in RAM holds now, so a freed block of this battle
    /// cannot pass for the next one's opponent or for a fresh copy of the player's (souldew's
    /// `retireCopies`). A caller that sees no battle calls this, then keeps using the reader.
    pub fn retire(&mut self, ram: &[u8]) {
        let mut stale: Vec<String> = self
            .stale
            .as_array()
            .map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        for copy in self.copies(ram).unwrap_or_default() {
            let Some(addr) = copy["addr"].as_u64() else {
                continue;
            };
            let Some(mons) = copy["mons"].as_array() else {
                continue;
            };
            let body: Vec<String> = mons
                .iter()
                .map(|m| {
                    format!(
                        "{}:{}",
                        m["pid"].as_u64().unwrap_or(0),
                        m["hp"].as_u64().unwrap_or(0)
                    )
                })
                .collect();
            let key = format!("{addr}#{}", body.join(","));
            if !stale.contains(&key) {
                stale.push(key);
            }
        }
        while stale.len() > 64 {
            stale.remove(0);
        }
        self.stale = json!(stale);
        self.seen = json!([]);
    }

    /// Every party core in main RAM, decoded (souldew `scanPartyCore` + `readPartyCore`).
    fn copies(&self, ram: &[u8]) -> Option<Vec<Value>> {
        let mut out: Vec<Value> = Vec::new();
        let mut o = 0usize;
        while o + 8 + PK5_LEN <= ram.len() && out.len() < CANDIDATES {
            let cap = u32_at(ram, o);
            let count = u32_at(ram, o + 4);
            if (cap == 6 || cap == 0) && (1..=6).contains(&count) {
                let end = o + 8 + PK5_LEN * count as usize;
                if let Some(mons) = ram
                    .get(o..end)
                    .and_then(|w| party5_rs::port::read_party5(hex(w), self.tables.clone()).ok())
                    .flatten()
                {
                    out.push(json!({ "addr": DS_RAM_START + o as u32, "mons": mons }));
                }
            }
            o += 4;
        }
        Some(out)
    }
}

/// A one-shot read: the battle this RAM slice shows, with no memory of an earlier poll. A caller
/// that polls should keep a [`FightReader`] (this is `FightReader::default().update(..)`).
pub fn read_fight(ram: &[u8], species: Option<Value>, party: &[Mon]) -> Option<Fight> {
    FightReader::new(species).update(ram, party)
}

/// The save party as the port's `Mon5` needs it (the fields the battle reader looks at). The
/// PID is the key's first part (`<pid hex>-<tid>-<sid>` from `party5-rs`); a key without one is
/// no party member, and that read claims nothing.
fn party_json(party: &[Mon]) -> Vec<Value> {
    party
        .iter()
        .filter_map(|m| {
            let pid = m.key.split('-').next()?;
            let pid = u64::from_str_radix(pid, 16).ok()?;
            Some(json!({
                "key": m.key,
                "pid": pid,
                "species": m.species,
                "level": m.level,
                "hp": m.hp,
                "maxHp": m.max_hp,
                "status": 0,
                "isEgg": m.is_egg,
                "shiny": false,
                "moves": [],
                "gender": Value::Null,
            }))
        })
        .collect()
}

fn heap_hex(ram: &[u8]) -> Option<String> {
    let start = (HEAP_START - DS_RAM_START) as usize;
    let end = start.checked_add(HEAP_LEN)?;
    ram.get(start..end).map(hex)
}

/// Lowercase hex, the adapter's crossing for bytes (pre-sized: the window is 2 MB every poll).
fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

/// A little-endian `u32`; a read past the end is 0 (as `u32le` on a short `Uint8Array`).
fn u32_at(b: &[u8], o: usize) -> u32 {
    match b.get(o..o + 4) {
        Some(x) => u32::from_le_bytes([x[0], x[1], x[2], x[3]]),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ram_of(len: usize) -> Vec<u8> {
        vec![0u8; len]
    }

    #[test]
    fn status_bits_become_the_contract_labels() {
        assert_eq!(status_label(0), None);
        assert_eq!(status_label(1), Some("SLP"));
        assert_eq!(status_label(0x40), Some("PAR"));
        assert_eq!(status_label(0x20), Some("FRZ"));
        assert_eq!(status_label(0x10), Some("BRN"));
        assert_eq!(status_label(0x08), Some("PSN"));
        assert_eq!(status_label(0x88), Some("TOX"));
        assert_eq!(status_label(0x03), Some("SLP"), "sleep turns");
        assert_eq!(status_label(0x100), None, "no status bit anyone knows");
    }

    #[test]
    fn a_battle_answer_maps_to_the_contract() {
        let v = json!({
            "kind": "wild",
            "enemy": { "species": 504, "level": 8, "gender": "-", "shiny": false,
                       "hp": 12, "maxHp": 30, "status": 64, "moves": [33, 45] },
            "active": { "index": 1, "hp": 22, "maxHp": 40, "status": 0 },
            "party": [],
        });
        let fight = Fight::from_battle(&v).expect("a battle");
        assert_eq!(fight.kind, Kind::Wild);
        assert_eq!(fight.active, vec![1]);
        assert_eq!(fight.foes.len(), 1);
        let foe = &fight.foes[0];
        assert_eq!((foe.species, foe.level, foe.hp, foe.max_hp), (504, 8, 12, 30));
        assert_eq!(foe.status.as_deref(), Some("PAR"));
        assert_eq!(foe.gender, None);
        assert_eq!(foe.moves, vec![33, 45]);
        let out = fight.to_json();
        assert_eq!(out["kind"], json!("wild"));
        assert_eq!(out["active"], json!([1]));
        assert_eq!(out["foes"][0]["types"], Value::Null);
        assert_eq!(out["foes"][0]["name"], Value::Null);
    }

    #[test]
    fn the_active_mon_carries_its_live_hp_and_status_from_the_battle() {
        // The party struct still shows 33/33 while the battle struct has 22/40: souldew reads the
        // battle's own HP for the mon that is out (`research/live_ram.md` §5).
        let v = json!({
            "kind": "wild",
            "enemy": { "species": 504, "level": 8, "hp": 12, "maxHp": 30, "moves": [] },
            "active": { "index": 1, "hp": 22, "maxHp": 40, "status": 64 },
        });
        let fight = Fight::from_battle(&v).expect("a battle");
        assert_eq!(
            fight.ours,
            vec![Active {
                slot: 1,
                hp: 22,
                max_hp: 40,
                status: Some("PAR".to_string())
            }]
        );
        assert_eq!(fight.active, vec![1], "the contract's slot list is unchanged");
    }

    #[test]
    fn an_active_entry_without_hp_overlays_nothing() {
        for active in [json!(null), json!({ "index": 0 }), json!({ "index": 0, "hp": 5 })] {
            let v = json!({
                "kind": "wild",
                "enemy": { "species": 504, "level": 8, "hp": 12, "maxHp": 30, "moves": [] },
                "active": active,
            });
            let fight = Fight::from_battle(&v).expect("a battle");
            assert!(fight.ours.is_empty(), "{active}: never a guessed HP");
        }
    }

    #[test]
    fn no_enemy_is_no_battle() {
        let v = json!({ "kind": "wild", "enemy": Value::Null, "active": Value::Null });
        assert_eq!(Fight::from_battle(&v), None);
        let v = json!({ "kind": "wild", "enemy": { "species": 1 } });
        assert_eq!(Fight::from_battle(&v), None, "an enemy without HP is no answer");
    }

    #[test]
    fn a_short_or_foreign_read_is_no_battle() {
        assert!(heap_hex(&ram_of(0x100)).is_none(), "no battle heap");
        // Full main RAM, no party core anywhere: no battle.
        let mut reader = FightReader::default();
        assert!(reader.update(&ram_of(0x40_0000), &[]).is_none(), "no party, no battle");
        // One party member and no copy in RAM: nothing to tell the foe by.
        assert!(
            reader.update(&ram_of(0x40_0000), &[fake_mon()]).is_none(),
            "no copy to read"
        );
    }

    fn fake_mon() -> Mon {
        Mon {
            key: "2a000001-12345-54321".to_string(),
            species: 25,
            nickname: "PIKA".to_string(),
            level: 12,
            hp: 30,
            max_hp: 30,
            is_egg: false,
            item: None,
            dead: false,            ..Default::default()
        }
    }

    #[test]
    fn the_party_crosses_with_its_pid() {
        let mons = party_json(&[fake_mon()]);
        assert_eq!(mons.len(), 1);
        assert_eq!(mons[0]["pid"], json!(0x2a00_0001u64));
        assert_eq!(mons[0]["species"], json!(25));
        // A key without a PID claims nothing (no PID to tell a copy by).
        let mut m = fake_mon();
        m.key = "weird".to_string();
        m.key = String::new();
        assert_eq!(party_json(&[m]).len(), 0);
    }

    // ------------------------------------------------ a real dump

    /// The live check over a frontend dump (never committed):
    ///
    /// ```text
    /// RYU_RAM_DUMP=/tmp/ryu-fight-XXXX/dump.bin \
    ///   RYU_ROM="$HOME/Downloads/pokimon/Boundless Black 2.nds" \
    ///   cargo test live_dump -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "needs a real RAM dump in RYU_RAM_DUMP and the ROM in RYU_ROM (see the doc comment)"]
    fn live_dump_reads_the_battle() {
        let dump = std::env::var("RYU_RAM_DUMP").expect("RYU_RAM_DUMP=<a --dump-ram file>");
        let rom_path = std::env::var("RYU_ROM").expect("RYU_ROM=<the Boundless .nds>");
        let ram = std::fs::read(&dump).expect("the dump is not readable");
        let sp5 = crate::names::species_table(std::path::Path::new(&rom_path)).expect("species table");
        // The live loop normally hands the save party over; here the dump is scanned for the save's
        // own PartyCore (the trainer block behind it is the save's), as souldew's fallback does.
        let reader = FightReader::new(Some(sp5.clone()));
        let party = save_party(&reader, &ram).expect("the dump shows no save party");
        eprintln!("party: {} mons", party.len());
        for (i, m) in party.iter().enumerate() {
            eprintln!(
                "party[{i}] {} {} Lv{} {}/{} egg={}",
                m.key, m.nickname, m.level, m.hp, m.max_hp, m.is_egg
            );
        }
        let fight = FightReader::new(Some(sp5.clone())).update(&ram, &party);
        eprintln!("fight: {}", fight.as_ref().map(Fight::to_json).unwrap_or(Value::Null));
        eprintln!(
            "ours: {:?} party: {}",
            fight.as_ref().map(|f| f.ours.clone()),
            party
                .iter()
                .map(|m| format!("{} Lv{} {}/{}", m.nickname, m.level, m.hp, m.max_hp))
                .collect::<Vec<_>>()
                .join(", ")
        );
        assert!(fight.is_some(), "{dump}: no battle read; is the dump mid-battle?");
        // The battle ends: its copies are remembered so its leftovers cannot pass for the next
        // battle's opponent (souldew `retireCopies`).
        let mut finished = FightReader::new(Some(sp5));
        finished.retire(&ram);
        let retired = finished.stale.as_array().map(Vec::len).unwrap_or(0);
        eprintln!("retired copies: {retired}");
        assert!(retired > 0, "{dump}: no party core was retired");
    }

    #[test]
    #[ignore = "diagnostic: needs RYU_RAM_DUMP and RYU_ROM"]
    fn inspect_dump() {
        let dump = std::env::var("RYU_RAM_DUMP").expect("RYU_RAM_DUMP");
        let rom = std::env::var("RYU_ROM").expect("RYU_ROM");
        let ram = std::fs::read(&dump).expect("dump");
        let sp5 = crate::names::species_table(std::path::Path::new(&rom)).expect("species");
        let mut reader = FightReader::new(Some(sp5.clone()));
        let party = save_party(&reader, &ram).expect("party");
        let copies = reader.copies(&ram).expect("copies");
        for c in &copies {
            eprintln!(
                "copy {}: {}",
                c["addr"],
                c["mons"]
                    .as_array()
                    .map(|l| l
                        .iter()
                        .map(|m| format!(
                            "{} sp{} Lv{} {}/{}",
                            m["pid"], m["species"], m["level"], m["hp"], m["maxHp"]
                        ))
                        .collect::<Vec<_>>()
                        .join(", "))
                    .unwrap_or_default()
            );
        }
        let _ = reader.update(&ram, &party);
        eprintln!("byPid: {}", reader.structs);
    }

    /// The save's own PartyCore out of a dump (`ownedCopy5`: one mon's key carries the trainer
    /// block's TID-SID), as `party::Mon`s.
    fn save_party(reader: &FightReader, ram: &[u8]) -> Option<Vec<Mon>> {
        let mut o = 0usize;
        while o + 8 + PK5_LEN <= ram.len() {
            let cap = u32_at(ram, o);
            let count = u32_at(ram, o + 4);
            if (cap == 6 || cap == 0) && (1..=6).contains(&count) {
                let owned_end = o + 0x618;
                if let Some(win) = ram.get(o..owned_end.min(ram.len())) {
                    let tables = reader.tables.clone();
                    let owned = party5_rs::port::owned_copy5(hex(win), tables).ok()?;
                    if owned["owned"].as_bool() == Some(true)
                        && let Some(mons) = ram
                            .get(o..o + 8 + PK5_LEN * count as usize)
                            .and_then(|w| {
                                party5_rs::port::read_party5(hex(w), reader.tables.clone()).ok()
                            })
                            .flatten()
                    {
                        let party: Vec<Mon> = mons
                            .iter()
                            .map(|m| Mon {
                                key: m["key"].as_str().unwrap_or_default().to_string(),
                                species: m["species"].as_u64().unwrap_or(0) as u16,
                                nickname: m["nickname"].as_str().unwrap_or_default().to_string(),
                                level: m["level"].as_u64().unwrap_or(0) as u8,
                                hp: m["hp"].as_u64().unwrap_or(0) as u16,
                                max_hp: m["maxHp"].as_u64().unwrap_or(0) as u16,
                                is_egg: m["isEgg"].as_bool().unwrap_or(false),
                                item: None,
                                dead: false,                                ..Default::default()
                            })
                            .collect();
                        if !party.is_empty() {
                            return Some(party);
                        }
                    }
                }
            }
            o += 4;
        }
        None
    }
}
