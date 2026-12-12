//! The player's team and its deaths, read from the Gen 5 PartyCore in DS main RAM.
//!
//! Decoding and faint confirmation come from the gated `party5-rs` port of souldew
//! (`readPartyCore` and `confirmFaints`); this module only adds the Nuzlocke rule that a confirmed
//! death stays a death, even after a Pokémon Center heals the Pokémon.

use std::collections::BTreeSet;

use serde_json::{Value, json};

/// Size of one encrypted Gen 5 party Pokémon.
pub const PK5_LEN: usize = 220;
/// PartyCore: `u32` capacity, `u32` count, then six Pokémon.
pub const CORE_LEN: usize = 8 + 6 * PK5_LEN;
/// Bus address of the first byte of DS main RAM.
pub const DS_RAM_START: u32 = 0x0200_0000;

/// One team member as the relay page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mon {
    /// Stable identity across reads (PID and trainer), from the port.
    pub key: String,
    pub species: u16,
    pub nickname: String,
    pub level: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub is_egg: bool,
    /// Held item's name from the ROM (`sp5.items`), if any.
    pub item: Option<String>,
    /// Fainted for good (Nuzlocke): set once a faint is confirmed and never cleared.
    pub dead: bool,
}

/// The PartyCore window behind the save-block pointer `ptr`, out of `ram` (which starts at
/// 0x02000000). `slots_offset` is where the first Pokémon sits behind `ptr`.
pub fn core_window(ram: &[u8], ptr: u32, slots_offset: u32) -> Option<&[u8]> {
    let start = ptr
        .checked_sub(DS_RAM_START)?
        .checked_add(slots_offset)?
        .checked_sub(8)? as usize;
    ram.get(start..start.checked_add(CORE_LEN)?)
}

/// Keeps what must survive between reads: the clone memory, the faint confirmation state and the dead.
#[derive(Debug)]
pub struct PartyTracker {
    tables: Option<Value>,
    /// `keyClones`'s state (`clones` / `clonesPending`, souldew's reader state).
    clones: Value,
    /// `settled`'s state (`dsStats` / `dsPending`): the last level/max HP readings and a change waiting
    /// for a second read.
    settled: Value,
    faints: Value,
    dead: BTreeSet<String>,
}

impl Default for PartyTracker {
    fn default() -> Self {
        Self::new(None)
    }
}

impl PartyTracker {
    /// `species` is a hack's species table (souldew's `sp5`: game number → National Dex). Without
    /// one only retail numbers (1..=649) read as Pokémon, so a hack's team would read as no team.
    pub fn new(species: Option<Value>) -> Self {
        Self {
            tables: species.map(|sp5| json!({ "sp5": items_by_number(sp5) })),
            clones: json!({ "clones": {}, "clonesPending": {} }),
            settled: json!({ "stats": null, "pending": null }),
            faints: json!({ "hp": {}, "zero": [] }),
            dead: BTreeSet::new(),
        }
    }

    /// Read the team out of a PartyCore window. `None` when the window holds no valid team, or while
    /// a clone new in the team waits one poll (souldew's `{ torn: true }`).
    pub fn update(&mut self, core: &[u8]) -> Result<Option<Vec<Mon>>, String> {
        let Some(party) = party5_rs::port::read_party5(hex(core), self.tables.clone())? else {
            return Ok(None);
        };
        // A clone in the team is two Pokémon from then on: key them apart before any faint is
        // confirmed, the order souldew's reader uses (`keyClones` inside `readLiveParty`, then
        // `confirmFaints` in the live loop).
        let keyed = party5_rs::port::key_clones(party, std::mem::take(&mut self.clones))?;
        self.clones = json!({
            "clones": keyed["clones"],
            "clonesPending": keyed["clonesPending"],
        });
        let Some(party) = keyed["party"].as_array().cloned() else {
            return Ok(None);
        };
        // A known mon's level or max HP counts once two reads agree (souldew's `settled`, parse.mjs:1617:
        // `readLiveParty` calls it right after `keyClones`, before the faint check). Until then the read is
        // torn and the caller keeps the team it showed – a read torn in a way the checks above miss must not
        // reach a partner as the mon's level.
        let settled = party5_rs::port::settled(party.clone(), std::mem::take(&mut self.settled))?;
        self.settled = json!({ "stats": settled["stats"], "pending": settled["pending"] });
        if settled["settled"] != json!(true) {
            return Ok(None);
        }
        let prev = std::mem::take(&mut self.faints);
        let out = party5_rs::port::confirm_faints(party, prev, false)?;
        let team = out["party"]
            .as_array()
            .ok_or("confirmFaints returned no party")?
            .iter()
            .map(mon_from)
            .collect::<Result<Vec<_>, _>>()?;
        self.faints = json!({ "hp": out["hp"], "zero": out["zero"] });
        let team = team
            .into_iter()
            .map(|mut m| {
                if m.max_hp > 0 && m.hp == 0 {
                    self.dead.insert(m.key.clone());
                }
                m.dead = self.dead.contains(&m.key);
                m
            })
            .collect();
        Ok(Some(team))
    }

    /// Keys of every Pokémon that died so far.
    pub fn dead(&self) -> &BTreeSet<String> {
        &self.dead
    }
}

/// `names::species_table` lists item names (souldew's shape, `items[n]`); the party port looks them
/// up as an object keyed by number (`items["n"]`), which is the same lookup in JS. Turn the list
/// into that object so held items get their names.
fn items_by_number(mut sp5: Value) -> Value {
    if let Some(list) = sp5["items"].as_array() {
        let by_number: serde_json::Map<String, Value> = list
            .iter()
            .enumerate()
            .filter(|(_, name)| name.as_str().is_some_and(|n| !n.is_empty()))
            .map(|(n, name)| (n.to_string(), name.clone()))
            .collect();
        sp5["items"] = Value::Object(by_number);
    }
    sp5
}

/// The JSON the relay forwards for one team (`party[]` as the page reads it).
pub fn party_json(party: &[Mon]) -> Value {
    party
        .iter()
        .map(|m| {
            json!({
                "key": m.key,
                "species": m.species,
                "nickname": m.nickname,
                "level": m.level,
                "hp": m.hp,
                "maxHp": m.max_hp,
                "isEgg": m.is_egg,
                "item": m.item,
                "dead": m.dead,
            })
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One `Mon5` object of the port, as plain fields. A number the game cannot hold is an error, not a
/// silently truncated one.
fn mon_from(v: &Value) -> Result<Mon, String> {
    Ok(Mon {
        key: v["key"].as_str().ok_or("party member without a key")?.to_string(),
        species: int_field(v, "species", 65535.0)? as u16,
        // A nickname with a lone surrogate comes as a marker object: show it as unknown.
        nickname: v["nickname"].as_str().unwrap_or_default().to_string(),
        level: int_field(v, "level", 100.0)? as u8,
        hp: int_field(v, "hp", 65535.0)? as u16,
        max_hp: int_field(v, "maxHp", 65535.0)? as u16,
        is_egg: v["isEgg"].as_bool().unwrap_or(false),
        item: v["itemName"].as_str().map(str::to_string),
        dead: false,
    })
}

/// A whole number in `0..=max`, or the error naming the field and the value it got.
fn int_field(v: &Value, name: &str, max: f64) -> Result<u64, String> {
    let n = v[name]
        .as_f64()
        .ok_or_else(|| format!("party member without a numeric {name}"))?;
    if n.fract() != 0.0 || !(0.0..=max).contains(&n) {
        return Err(format!("party member has an invalid {name}: {n}"));
    }
    Ok(n as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test-only copy of `encryptPK4` (the gated port lives in `pk5-rs`; linking both napi crates
    /// here would clash on their global allocator).
    fn encrypt(plain: &[u8]) -> Vec<u8> {
        const ROWS: [[usize; 4]; 24] = [
            [0, 1, 2, 3], [0, 1, 3, 2], [0, 2, 1, 3], [0, 3, 1, 2], [0, 2, 3, 1], [0, 3, 2, 1],
            [1, 0, 2, 3], [1, 0, 3, 2], [2, 0, 1, 3], [3, 0, 1, 2], [2, 0, 3, 1], [3, 0, 2, 1],
            [1, 2, 0, 3], [1, 3, 0, 2], [2, 1, 0, 3], [3, 1, 0, 2], [2, 3, 0, 1], [3, 2, 0, 1],
            [1, 2, 3, 0], [1, 3, 2, 0], [2, 1, 3, 0], [3, 1, 2, 0], [2, 3, 1, 0], [3, 2, 1, 0],
        ];
        const INVERT: [usize; 24] =
            [0, 1, 2, 4, 3, 5, 6, 7, 12, 18, 13, 19, 8, 10, 14, 20, 16, 22, 9, 11, 15, 21, 17, 23];
        let u16_at = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let crypt = |b: &mut [u8], start: usize, end: usize, mut seed: u32| {
            for i in (start..end).step_by(2) {
                seed = seed.wrapping_mul(0x41c6_4e6d).wrapping_add(0x6073);
                let v = u16::from_le_bytes([b[i], b[i + 1]]) ^ (seed >> 16) as u16;
                b[i..i + 2].copy_from_slice(&v.to_le_bytes());
            }
        };
        let mut d = plain.to_vec();
        let pid = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        let sum = (8..136).step_by(2).fold(0u16, |s, i| s.wrapping_add(u16_at(&d, i)));
        d[6..8].copy_from_slice(&sum.to_le_bytes());
        let row = ROWS[INVERT[((pid >> 13) & 31) as usize % 24]];
        let mut out = d.clone();
        for (i, &from) in row.iter().enumerate() {
            out[8 + i * 32..8 + i * 32 + 32].copy_from_slice(&d[8 + from * 32..8 + from * 32 + 32]);
        }
        crypt(&mut out, 8, 136, u32::from(sum));
        let len = out.len();
        crypt(&mut out, 136, len, pid);
        out
    }

    /// A plain (decrypted) Gen 5 party Pokémon.
    fn plain_mon(pid: u32, species: u16, level: u8, hp: u16, max_hp: u16, nick: &str) -> Vec<u8> {
        let mut b = vec![0u8; PK5_LEN];
        b[0..4].copy_from_slice(&pid.to_le_bytes());
        b[0x08..0x0A].copy_from_slice(&species.to_le_bytes());
        b[0x0C..0x0E].copy_from_slice(&12345u16.to_le_bytes()); // TID
        b[0x0E..0x10].copy_from_slice(&54321u16.to_le_bytes()); // SID
        let mut units: Vec<u16> = nick.encode_utf16().collect();
        units.push(0xFFFF);
        for (i, u) in units.iter().enumerate() {
            b[0x48 + i * 2..0x4A + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        b[0x8C] = level;
        b[0x8E..0x90].copy_from_slice(&hp.to_le_bytes());
        b[0x90..0x92].copy_from_slice(&max_hp.to_le_bytes());
        for stat in 0..5 {
            let o = 0x92 + stat * 2;
            b[o..o + 2].copy_from_slice(&20u16.to_le_bytes());
        }
        b
    }

    fn core(mons: &[Vec<u8>]) -> Vec<u8> {
        let mut c = vec![0u8; CORE_LEN];
        c[0..4].copy_from_slice(&6u32.to_le_bytes());
        c[4..8].copy_from_slice(&(mons.len() as u32).to_le_bytes());
        for (i, m) in mons.iter().enumerate() {
            let enc = encrypt(m);
            c[8 + i * PK5_LEN..8 + (i + 1) * PK5_LEN].copy_from_slice(&enc);
        }
        c
    }

    fn bulba(hp: u16) -> Vec<u8> {
        plain_mon(0x1111_2222, 1, 11, hp, 33, "BULBA")
    }

    #[test]
    fn window_sits_8_bytes_before_the_first_slot() {
        let mut ram = vec![0u8; 0x1000];
        ram[0x100] = 0xAA; // capacity byte of the core: ptr + slots_offset - 8
        let ptr = DS_RAM_START + 0x80;
        let w = core_window(&ram, ptr, 0x88).expect("window");
        assert_eq!(w.len(), CORE_LEN);
        assert_eq!(w[0], 0xAA);
        assert!(core_window(&ram, ptr, 0xF00).is_none(), "runs past the RAM");
        assert!(core_window(&ram, 0x0100_0000, 0x88).is_none(), "pointer below main RAM");
    }

    #[test]
    fn a_hack_number_needs_the_species_table() {
        let team = core(&[plain_mon(0x3333_4444, 887, 7, 22, 22, "DREEPY")]);
        assert_eq!(PartyTracker::default().update(&team).expect("read"), None, "887 > 649");
        let mut map = vec![Value::Null; 900];
        map[887] = json!(887);
        let mut t = PartyTracker::new(Some(json!({ "map": map, "max": 899 })));
        assert_eq!(t.update(&team).expect("read").expect("team")[0].species, 887);
    }

    #[test]
    fn reads_the_team_fields() {
        let mut map: Vec<Value> = (0..900).map(|n| json!(n)).collect();
        map[0] = Value::Null;
        let items = json!({ "4": "Poké Ball" });
        let mut t = PartyTracker::new(Some(json!({ "map": map, "max": 899, "items": items })));
        let mut held = bulba(33);
        held[0x0A] = 4;
        let team = t
            .update(&core(&[held, plain_mon(0x3333_4444, 887, 7, 22, 22, "DREEPY")]))
            .expect("read")
            .expect("team");
        assert_eq!(team.len(), 2);
        assert_eq!((team[0].species, team[0].level, team[0].hp, team[0].max_hp), (1, 11, 33, 33));
        assert_eq!(team[0].nickname, "BULBA");
        assert_eq!(team[1].species, 887);
        assert!(!team[0].dead && !team[0].is_egg);
        assert_eq!(team[0].item.as_deref(), Some("Poké Ball"));
        assert_eq!(team[1].item, None, "no held item");
    }

    #[test]
    fn items_as_the_rom_table_lists_them_name_the_held_item() {
        // names::species_table gives `items` as a list (souldew's shape), indexed by item number.
        let mut map: Vec<Value> = (0..2).map(|n| json!(n)).collect();
        map[0] = Value::Null;
        let items = json!(["None", "Master Ball", "Ultra Ball", "Great Ball", "Poké Ball"]);
        let mut t = PartyTracker::new(Some(json!({ "map": map, "max": 1, "items": items })));
        let mut held = bulba(33);
        held[0x0A] = 4;
        let team = t.update(&core(&[held])).expect("read").expect("team");
        assert_eq!(team[0].item.as_deref(), Some("Poké Ball"));
    }

    #[test]
    fn an_empty_window_is_no_team() {
        let mut t = PartyTracker::default();
        assert_eq!(t.update(&vec![0u8; CORE_LEN]).expect("read"), None);
    }

    #[test]
    fn a_faint_counts_once_confirmed_and_stays_after_healing() {
        let mut t = PartyTracker::default();
        let alive = |team: Option<Vec<Mon>>| team.expect("team")[0].dead;
        assert!(!alive(t.update(&core(&[bulba(33)])).unwrap()));
        // First read at 0 HP: the port keeps the last HP until a second read confirms it.
        let first = t.update(&core(&[bulba(0)])).unwrap().expect("team");
        assert!(!first[0].dead, "one read at 0 HP is not a faint yet");
        assert!(t.update(&core(&[bulba(0)])).unwrap().expect("team")[0].dead, "confirmed");
        // Healed at a Pokémon Center: still dead for the Nuzlocke.
        assert!(alive(t.update(&core(&[bulba(33)])).unwrap()));
        assert_eq!(t.dead().len(), 1);
    }

    #[test]
    fn a_clone_does_not_inherit_the_other_clones_death() {
        let mut t = PartyTracker::default();
        t.update(&core(&[bulba(10)])).unwrap();
        let both = core(&[bulba(10), bulba(10)]);
        assert!(t.update(&both).unwrap().is_none());
        let team = t.update(&both).unwrap().unwrap();
        assert_ne!(team[0].key, team[1].key);
        let faint = core(&[bulba(0), bulba(10)]);
        t.update(&faint).unwrap();
        let team = t.update(&faint).unwrap().unwrap();
        assert!(team[0].dead);
        assert!(!team[1].dead);
    }

    #[test]
    fn a_level_up_counts_once_two_reads_agree() {
        let mut t = PartyTracker::default();
        let team = t.update(&core(&[bulba(33)])).unwrap().expect("team");
        assert_eq!(team[0].level, 11);
        // A new level is not the mon's level on the first read that shows it (`settled`, parse.mjs:1617):
        // a read torn in some way the checks miss must not reach the team, or a partner.
        let levelled = core(&[plain_mon(0x1111_2222, 1, 12, 33, 33, "BULBA")]);
        assert_eq!(t.update(&levelled).unwrap(), None, "the first read waits");
        let team = t.update(&levelled).unwrap().expect("team");
        assert_eq!(team[0].level, 12, "the second read that agrees stores it");
        // HP is not part of the signature: it shows at once.
        let hurt = core(&[plain_mon(0x1111_2222, 1, 12, 5, 33, "BULBA")]);
        assert_eq!(t.update(&hurt).unwrap().expect("team")[0].hp, 5);
    }

    #[test]
    fn party_json_has_the_page_fields() {
        let mon = Mon {
            key: "k".into(),
            species: 1,
            nickname: "BULBA".into(),
            level: 11,
            hp: 0,
            max_hp: 33,
            is_egg: false,
            item: Some("Oran Berry".into()),
            dead: true,
        };
        assert_eq!(
            party_json(&[mon]),
            json!([{ "key": "k", "species": 1, "nickname": "BULBA", "level": 11, "hp": 0,
                     "maxHp": 33, "isEgg": false, "item": "Oran Berry", "dead": true }])
        );
    }
}
