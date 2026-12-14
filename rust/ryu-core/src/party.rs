//! The player's team and its deaths, read from the Gen 5 PartyCore in DS main RAM.
//!
//! Decoding and faint confirmation come from the `port::party5` module (souldew's port)
//! (`readPartyCore` and `confirmFaints`); this module only adds the Nuzlocke rule that a confirmed
//! death stays a death, even after a Pokémon Center heals the Pokémon.
//!
//! A member carries the fields the relay's page shows (contract v2): what the port already decodes –
//! gender, shininess, status condition, and the ability and nature numbers, named from the data
//! souldew bundles – plus its four move numbers, and the species' types from the ROM's personal data
//! once [`PartyTracker::with_types`] is given them. A field the game does not give is `None`: never
//! guessed.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::moves;

/// Size of one encrypted Gen 5 party Pokémon.
pub const PK5_LEN: usize = 220;
/// PartyCore: `u32` capacity, `u32` count, then six Pokémon.
pub const CORE_LEN: usize = 8 + 6 * PK5_LEN;
/// Bus address of the first byte of DS main RAM.
pub const DS_RAM_START: u32 = 0x0200_0000;

/// The member's gender, as the contract carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gender {
    Male,
    Female,
}

impl Gender {
    /// `"M"` or `"F"`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Gender::Male => "M",
            Gender::Female => "F",
        }
    }
}

/// A status condition, as the contract carries it. Gen 5 keeps a status *number* in the party, which
/// the port turns into the Gen 3/4 bits this reads (souldew's `gen5Status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Psn,
    Tox,
    Par,
    Slp,
    Brn,
    Frz,
}

impl Status {
    /// `"PSN"`, `"TOX"`, `"PAR"`, `"SLP"`, `"BRN"` or `"FRZ"`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Status::Psn => "PSN",
            Status::Tox => "TOX",
            Status::Par => "PAR",
            Status::Slp => "SLP",
            Status::Brn => "BRN",
            Status::Frz => "FRZ",
        }
    }

    /// The Gen 3/4 status bits as a condition: sleep in bits 0–2, `0x40` paralysis, `0x20` freeze,
    /// `0x10` burn, `0x08` poison, and bad poison as poison with bit 7 (`0x88`).
    fn from_bits(bits: i64) -> Option<Self> {
        match bits {
            0 => None,
            1..=7 => Some(Status::Slp),
            0x40 => Some(Status::Par),
            0x20 => Some(Status::Frz),
            0x10 => Some(Status::Brn),
            0x08 => Some(Status::Psn),
            0x88 => Some(Status::Tox),
            _ => None,
        }
    }
}

/// One team member as the relay page shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// `"M"`, `"F"`, or `None` for a Pokémon with no gender to show.
    pub gender: Option<Gender>,
    /// The PID and trainer IDs' XOR under the game's odds.
    pub shiny: bool,
    /// The status condition, or `None` when it has none.
    pub status: Option<Status>,
    /// The ability's name from the games' numbering, if the game's data names it.
    pub ability: Option<&'static str>,
    /// The nature's name from the games' numbering (0 Hardy … 24 Quirky).
    pub nature: Option<&'static str>,
    /// The four move numbers the party holds, in slot order.
    pub moves: Vec<u16>,
    /// The mon's form number (PK5 +0x40 bits 3–7: 0 for none, 1 for a Galarian/Alolan form …), from the
    /// port; [`types`](Mon::types) already follow it.
    pub form: u8,
    /// The species' types from the ROM's personal data, in the game's order; empty when unknown.
    pub types: Vec<&'static str>,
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

/// The ROM's ability-bank size (`names::ability_names`), once [`install_ability_names`] read it:
/// the hack ability cap [`PartyTracker::new`] hands the party port (its highest ability id).
static ROM_ABILITY_BANK_SIZE: OnceLock<usize> = OnceLock::new();

/// The party port's tables for a hack's `sp5`: the ability cap is the ROM bank's highest id
/// (`size - 1`), omitted when no ROM bank was read (the port's 298 default, souldew's cap).
fn party_tables(sp5: Value, ability_bank: Option<usize>) -> Value {
    let mut tables = json!({ "sp5": sp5 });
    if let Some(max) = ability_bank.and_then(|size| size.checked_sub(1)) {
        tables["maxAbility"] = json!(max);
    }
    tables
}

/// Keeps what must survive between reads: the clone memory, the faint confirmation state and the dead.
#[derive(Debug)]
pub struct PartyTracker {
    tables: Option<Value>,
    /// The ROM's species types, when the caller read them (`with_types`).
    types: Option<crate::types::SpeciesTypes>,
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
            tables: species.map(|sp5| {
                party_tables(sp5, ROM_ABILITY_BANK_SIZE.get().copied())
            }),
            types: None,
            clones: json!({ "clones": {}, "clonesPending": {} }),
            settled: json!({ "stats": null, "pending": null }),
            faints: json!({ "hp": {}, "zero": [] }),
            dead: BTreeSet::new(),
        }
    }

    /// Give the tracker the ROM's species types (`types::SpeciesTypes::from_rom`): every member's
    /// `types` then comes from its National Dex number, in the game's order. Without them a member
    /// has no types rather than a guessed pair.
    #[must_use]
    pub fn with_types(mut self, types: Option<crate::types::SpeciesTypes>) -> Self {
        self.types = types;
        self
    }

    /// Read the team out of a PartyCore window. `None` when the window holds no valid team, or while
    /// a clone new in the team waits one poll (souldew's `{ torn: true }`).
    pub fn update(&mut self, core: &[u8]) -> Result<Option<Vec<Mon>>, String> {
        let Some(party) = crate::port::party5::read_party5(hex(core), self.tables.clone())? else {
            return Ok(None);
        };
        // A clone in the team is two Pokémon from then on: key them apart before any faint is
        // confirmed, the order souldew's reader uses (`keyClones` inside `readLiveParty`, then
        // `confirmFaints` in the live loop).
        let keyed = crate::port::party5::key_clones(party, std::mem::take(&mut self.clones))?;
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
        let settled = crate::port::party5::settled(party.clone(), std::mem::take(&mut self.settled))?;
        self.settled = json!({ "stats": settled["stats"], "pending": settled["pending"] });
        if settled["settled"] != json!(true) {
            return Ok(None);
        }
        let prev = std::mem::take(&mut self.faints);
        let out = crate::port::party5::confirm_faints(party, prev, false)?;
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
                m.types = self
                    .types
                    .as_ref()
                    .and_then(|types| types.types_form(m.species, m.form))
                    .map(<[&'static str]>::to_vec)
                    .unwrap_or_default();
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

/// The JSON the relay forwards for one team (`party[]` as the page reads it, contract v2). A field
/// the game did not give is `null`; the moves are `{ name, type, power, category }` from
/// [`crate::moves`], four nulls for a number the data does not hold.
///
/// `name` – the species' name – is not in here: it needs the ROM's own name bank
/// (`names::species_names`), which the party reader does not hold. The caller that has it sets
/// `member["name"]` (`ryu-desktop`'s `emu/report.rs` does exactly that).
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
                "gender": m.gender.map(Gender::label),
                "shiny": m.shiny,
                "status": m.status.map(Status::label),
                "types": (!m.types.is_empty()).then_some(&m.types),
                "ability": m.ability,
                "nature": m.nature,
                "moves": m.moves.iter().map(|&id| moves::json(id)).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// The ability names of the games' numbering (`data/abilities.txt`, from souldew's `pokeapi.json`).
const ABILITIES: &str = include_str!("../data/abilities.txt");
/// The nature names of the games' numbering 0–24 (`data/natures.txt`).
const NATURES: &str = include_str!("../data/natures.txt");

/// The ROM's own ability names (`names::ability_names`), once a caller gave it them ([`install_ability`
/// _names]): the game's text wins over the embedded table, which stays the fallback for a ROM whose
/// ability bank cannot be found.
static ROM_ABILITIES: OnceLock<Vec<Option<&'static str>>> = OnceLock::new();

/// One of the generated `id|name` tables, by number.
fn parse_table(table: &'static str) -> Vec<Option<&'static str>> {
    let mut rows: Vec<Option<&'static str>> = Vec::new();
    for line in table.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let Some((id, name)) = line.split_once('|') else {
            continue;
        };
        let Ok(id) = id.parse::<usize>() else {
            continue;
        };
        if rows.len() <= id {
            rows.resize(id + 1, None);
        }
        rows[id] = Some(name);
    }
    rows
}

/// An ability's name by the games' number (PK5's ability id, `summary.ability`), or `None` when the
/// data does not name it – a hack's own past its bank has no name the app can show.
///
/// The ROM's own bank is asked first ([`install_ability_names`]): Boundless Black 2 renumbers its
/// abilities, so the National Dex numbering's names would be another Pokémon's ("Normalize" for
/// Bulbasaur's Overgrow). A ROM whose bank is not found falls back to the embedded table.
#[must_use]
pub fn ability_name(id: u16) -> Option<&'static str> {
    if let Some(rom) = ROM_ABILITIES.get() {
        // the ROM has spoken, a placeholder included: another numbering's name would be another
        // ability's (its id 279 is not PokeAPI's 279)
        return rom.get(usize::from(id)).copied().flatten();
    }
    static TABLE: OnceLock<Vec<Option<&'static str>>> = OnceLock::new();
    TABLE
        .get_or_init(|| parse_table(ABILITIES))
        .get(usize::from(id))
        .copied()
        .flatten()
}

/// Give [`ability_name`] the ROM's own ability names: its text bank (`names::ability_names`), as long as
/// the highest ability number its personal data uses. Called once, at startup, with the ROM in memory.
///
/// The names are leaked into `&'static str` for the same reason [`crate::moves::install`] leaks its own:
/// a table read once lives as long as the process. Returns how many abilities the ROM names.
pub fn install_ability_names(rom: &[u8]) -> Result<usize, String> {
    let need = crate::types::ability_ids(rom)?
        .last()
        .map_or(0, |highest| usize::from(*highest) + 1);
    let names = crate::names::ability_names(rom, need)?;
    // (the bank's size gives the highest ability id a hack's tagged ability can hold)
    let _ = ROM_ABILITY_BANK_SIZE.set(names.len());
    let table: Vec<Option<&'static str>> = names
        .into_iter()
        .enumerate()
        .map(|(id, name)| {
            (id > 0 && !name.is_empty() && !crate::names::is_placeholder(&name))
                // SAFETY: the leaked strings live for the rest of the process, as `&'static str` says.
                .then(|| Box::leak(name.into_boxed_str()) as &'static str)
        })
        .collect();
    let count = table.iter().filter(|name| name.is_some()).count();
    // (a second install keeps the first table: the ROM is read once per process)
    let _ = ROM_ABILITIES.set(table);
    Ok(count)
}

/// A nature's name by the games' number (0 Hardy … 24 Quirky), or `None` past the 25.
#[must_use]
pub fn nature_name(id: u16) -> Option<&'static str> {
    static TABLE: OnceLock<Vec<Option<&'static str>>> = OnceLock::new();
    TABLE
        .get_or_init(|| parse_table(NATURES))
        .get(usize::from(id))
        .copied()
        .flatten()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One `Mon5` object of the port, as plain fields. A number the game cannot hold is an error, not a
/// silently truncated one.
fn mon_from(v: &Value) -> Result<Mon, String> {
    let ability = v["summary"]["ability"]
        .as_u64()
        .and_then(|id| u16::try_from(id).ok())
        .and_then(ability_name);
    let nature = v["summary"]["nature"]
        .as_u64()
        .and_then(|id| u16::try_from(id).ok())
        .and_then(nature_name);
    let mut moves = Vec::new();
    for m in v["moves"].as_array().into_iter().flatten() {
        let id = m.as_u64().ok_or("party member with a move that is no number")?;
        moves.push(u16::try_from(id).map_err(|_| format!("party member move {id} too big"))?);
    }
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
        // ("-" is a Pokémon with no gender to show: the contract's null)
        gender: match v["gender"].as_str() {
            Some("M") => Some(Gender::Male),
            Some("F") => Some(Gender::Female),
            _ => None,
        },
        shiny: v["shiny"].as_bool().unwrap_or(false),
        status: v["status"].as_i64().and_then(Status::from_bits),
        ability,
        nature,
        moves,
        form: v["form"]
            .as_u64()
            .and_then(|form| u8::try_from(form).ok())
            .unwrap_or(0),
        types: Vec::new(),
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

    /// Test-only copy of `encryptPK4` (`port::party5` decrypts on its own, so the old Pk5 port
    /// is gone).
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
    fn the_port_reads_the_item_names_from_an_array_table() {
        // names::species_table gives `items` as a list (souldew's shape), indexed by item number.
        let mut map: Vec<Value> = (0..2).map(|n| json!(n)).collect();
        map[0] = Value::Null;
        let items = json!(["None", "Master Ball", "Ultra Ball", "Great Ball", "Poké Ball", "", null]);
        let tables = json!({ "sp5": { "map": map, "max": 1, "items": items } });
        let mut held = bulba(33);
        held[0x0A] = 4;
        let one = crate::port::party5::parse_mon5(hex(&encrypt(&held)), Some(tables.clone()))
            .expect("parse")
            .expect("one mon");
        assert_eq!(one["itemOwn"], json!(true));
        assert_eq!(one["itemName"], json!("Poké Ball"), "an array is indexed by item number");
        let party = crate::port::party5::read_party5(hex(&core(&[held])), Some(tables.clone()))
            .expect("read")
            .expect("party");
        assert_eq!(party[0]["itemName"], json!("Poké Ball"));
        // an empty-string name, a null hole, an index past the end and item 0 carry no name
        for item in [0u8, 5, 6, 7] {
            let mut m = bulba(33);
            m[0x0A] = item;
            let out = crate::port::party5::parse_mon5(hex(&encrypt(&m)), Some(tables.clone()))
                .expect("parse")
                .expect("mon");
            assert!(out.get("itemName").is_none(), "item {item} names nothing");
        }
    }

    #[test]
    fn the_ability_cap_is_a_table_input() {
        let mut map = vec![Value::Null; 2];
        map[1] = json!(1);
        let sp5 = json!({ "map": map, "max": 1 });
        let mut m = bulba(33);
        m[0x15] = 0x2b; // 43
        m[0x43] = 1; // high byte: 1 * 256 + 43 = 299
        m[0x44..0x48].copy_from_slice(&[0x42, 0x32, 0x41, 0x01]);
        let mon = hex(&encrypt(&m));
        // souldew's cap (298) when the table gives none: the hack's 299 is dropped
        let out = crate::port::party5::parse_mon5(mon.clone(), Some(json!({ "sp5": sp5 })))
            .expect("parse")
            .expect("mon");
        assert!(out["summary"].get("ability").is_none(), "default cap 298");
        // the ROM's ability-bank size lifts the cap past 298
        let out = crate::port::party5::parse_mon5(
            mon.clone(),
            Some(json!({ "sp5": sp5, "maxAbility": 413 })),
        )
        .expect("parse")
        .expect("mon");
        assert_eq!(out["summary"]["ability"], json!(299));
        // a table cap below the ability drops it again
        let out = crate::port::party5::parse_mon5(
            mon,
            Some(json!({ "sp5": sp5, "maxAbility": 298 })),
        )
        .expect("parse")
        .expect("mon");
        assert!(out["summary"].get("ability").is_none());
    }

    #[test]
    fn the_party_tables_carry_the_rom_ability_cap() {
        let sp5 = json!({ "map": [0, 1], "max": 1 });
        assert!(party_tables(sp5.clone(), None).get("maxAbility").is_none());
        let tables = party_tables(sp5, Some(414));
        assert_eq!(tables["maxAbility"], json!(413), "the bank's highest ability id");
    }

    #[test]
    #[ignore = "reads the ROM named by RYU_ROM"]
    fn the_rom_species_table_item_list_names_the_held_item_through_the_port() {
        let path = std::path::PathBuf::from(
            std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read"),
        );
        let table = crate::names::species_table(&path).expect("the ROM's species table");
        let items = table["items"].as_array().expect("the ROM's item list is an array");
        let item_id = (1..items.len())
            .find(|i| items[*i].as_str().is_some_and(|name| !name.is_empty()))
            .expect("a named item") as u8;
        let mut held = plain_mon(0x1111_2222, 1, 11, 33, 33, "BULBA");
        held[0x0A] = item_id;
        let mon = crate::port::party5::parse_mon5(
            hex(&encrypt(&held)),
            Some(json!({ "sp5": table })),
        )
        .expect("parse")
        .expect("mon");
        assert_eq!(mon["itemName"], items[usize::from(item_id)]);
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
    fn a_level_and_max_hp_change_settle_on_the_second_read() {
        // The user's session: webito grew Lv7 22/22 → Lv8 24/24 while the panel stayed at the old
        // reading. `settled` must store it on the second read that agrees, both fields changing.
        let mut t = PartyTracker::default();
        let start = t.update(&core(&[plain_mon(0x3333_4444, 504, 7, 22, 22, "webito")]));
        assert_eq!(start.expect("read").expect("team")[0].level, 7);
        let levelled = core(&[plain_mon(0x3333_4444, 504, 8, 24, 24, "webito")]);
        assert_eq!(t.update(&levelled).expect("read"), None, "the first read waits");
        let team = t.update(&levelled).expect("read").expect("team");
        assert_eq!((team[0].level, team[0].max_hp), (8, 24));
    }

    #[test]
    fn reads_that_keep_changing_settle_once_the_reading_stops() {
        // Three consecutive reads with new levels (7 → 8 → 9) must not leave the tracker unsettled
        // forever: the first read with a reading that matches the last one stores the team.
        let mut t = PartyTracker::default();
        let reads = [
            plain_mon(0x3333_4444, 504, 7, 22, 22, "webito"),
            plain_mon(0x3333_4444, 504, 8, 24, 24, "webito"),
            plain_mon(0x3333_4444, 504, 9, 27, 27, "webito"),
            plain_mon(0x3333_4444, 504, 9, 27, 27, "webito"),
        ];
        let cores: Vec<Vec<u8>> = reads.iter().map(|m| core(std::slice::from_ref(m))).collect();
        assert_eq!(t.update(&cores[0]).unwrap().expect("team")[0].level, 7);
        assert_eq!(t.update(&cores[1]).unwrap(), None, "Lv8 is one read");
        assert_eq!(t.update(&cores[2]).unwrap(), None, "Lv9 is one read");
        let team = t.update(&cores[3]).unwrap().expect("team");
        assert_eq!((team[0].level, team[0].max_hp), (9, 27), "the stable read settles");
    }

    #[test]
    #[ignore = "reads the ROM named by RYU_ROM (installs its ability names for this process)"]
    fn the_roms_own_ability_names_replace_the_embedded_table() {
        assert_eq!(ability_name(65), Some("Overgrow"), "the embedded table before the ROM's");
        let rom = std::fs::read(std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read"))
            .expect("the ROM");
        let count = install_ability_names(&rom).expect("the ROM's ability names");
        // the bank holds 414 entries, 88 of them the hack's placeholder ("--"): no name to show
        assert_eq!(count, 326, "the abilities Boundless names");
        assert_eq!(ability_name(65), Some("Espesura"), "Overgrow as the hack names it");
        assert_eq!(ability_name(34), Some("Clorofila"));
        assert_eq!(
            ability_name(173),
            Some("Mandíbula Fuerte"),
            "the hack's own id 173: Strong Jaw as the game writes it"
        );
        assert_eq!(ability_name(0), None, "no ability 0");
        assert_eq!(ability_name(279), None, "a placeholder in the bank is no name");
        assert_eq!(ability_name(5000), None, "past the bank");
        // the bank's size (414 entries, ids 0..=413) lifts the party port's ability cap past 298
        let high = (299..=413u16)
            .find(|&id| ability_name(id).is_some())
            .expect("a named ability past 298 in the hack's bank");
        let mut map = vec![Value::Null; 2];
        map[1] = json!(1);
        let mut m = bulba(33);
        m[0x15] = (high & 0xff) as u8;
        m[0x43] = (high >> 8) as u8;
        m[0x44..0x48].copy_from_slice(&[0x42, 0x32, 0x41, 0x01]);
        let mut t = PartyTracker::new(Some(json!({ "map": map, "max": 1 })));
        let team = t.update(&core(&[m])).expect("read").expect("team");
        assert_eq!(team[0].ability, ability_name(high), "ability {high} is named");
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
            gender: Some(Gender::Male),
            shiny: true,
            status: Some(Status::Psn),
            ability: Some("Overgrow"),
            nature: Some("Modest"),
            moves: vec![33, 45],
            form: 0,
            types: vec!["Grass", "Poison"],
        };
        assert_eq!(
            party_json(&[mon]),
            json!([{ "key": "k", "species": 1, "nickname": "BULBA", "level": 11, "hp": 0,
                     "maxHp": 33, "isEgg": false, "item": "Oran Berry", "dead": true,
                     "gender": "M", "shiny": true, "status": "PSN",
                     "types": ["Grass", "Poison"], "ability": "Overgrow", "nature": "Modest",
                     "moves": [
                         { "name": "Tackle", "type": "Normal", "power": 50, "category": "physical" },
                         { "name": "Growl", "type": "Normal", "power": null, "category": "status" },
                     ] }])
        );
    }

    #[test]
    fn an_unknown_own_field_stays_null_never_guessed() {
        let worst = Mon {
            gender: None,
            shiny: false,
            status: None,
            ability: None,
            nature: None,
            moves: Vec::new(),
            types: Vec::new(),
            ..Mon::default()
        };
        let out = party_json(&[worst]);
        assert_eq!(
            out,
            json!([{ "key": "", "species": 0, "nickname": "", "level": 0, "hp": 0, "maxHp": 0,
                     "isEgg": false, "item": null, "dead": false, "gender": null, "shiny": false,
                     "status": null, "types": null, "ability": null, "nature": null,
                     "moves": [] }])
        );
        // a move number the data does not hold is four nulls, not a made-up move
        let unknown = Mon {
            moves: vec![919],
            ..Mon::default()
        };
        assert_eq!(
            party_json(&[unknown])[0]["moves"],
            json!([{ "name": null, "type": null, "power": null, "category": null }])
        );
    }

    #[test]
    fn the_team_carries_gender_shininess_status_ability_nature_and_moves() {
        let mut m = bulba(33);
        m[0x40] = 0; // gender male (bits 1–2 = 0), form 0
        m[0x41] = 3; // nature 3, Adamant
        m[0x15] = 65; // ability 65, Overgrow
        m[0x88] = 1; // status 1: paralysed
        m[0x28..0x2A].copy_from_slice(&33u16.to_le_bytes());
        m[0x2A..0x2C].copy_from_slice(&45u16.to_le_bytes());
        let team = PartyTracker::default().update(&core(&[m])).expect("read").expect("team");
        assert_eq!(team[0].gender, Some(Gender::Male));
        assert_eq!(team[0].status, Some(Status::Par));
        assert_eq!(team[0].ability, Some("Overgrow"));
        assert_eq!(team[0].nature, Some("Adamant"));
        assert_eq!(team[0].moves, vec![33, 45]);
        assert!(!team[0].shiny);

        let mut f = bulba(33);
        f[0x40] = 2; // gender female
        f[0x88] = 5; // poison
        let team = PartyTracker::default().update(&core(&[f])).expect("read").expect("team");
        assert_eq!(team[0].gender, Some(Gender::Female));
        assert_eq!(team[0].status, Some(Status::Psn));

        // a shiny is the XOR of both ID halves under the odds (Gen 5: 8)
        let shiny = plain_mon(0xE40B_0000, 1, 11, 33, 33, "BULBA");
        let team = PartyTracker::default().update(&core(&[shiny])).expect("read").expect("team");
        assert!(team[0].shiny, "PID ^ trainer below 8");
    }

    #[test]
    fn an_unread_status_or_ability_is_unknown_not_a_guess() {
        let mut m = bulba(33);
        m[0x88] = 0;
        m[0x40] = 6; // gender bits 3: no gender to show
        let team = PartyTracker::default().update(&core(&[m])).expect("read").expect("team");
        assert_eq!(team[0].status, None);
        assert_eq!(team[0].gender, None);
        // an ability number past the game's is no ability
        let mut high = bulba(33);
        high[0x15] = 0; // ability 0
        let team = PartyTracker::default().update(&core(&[high])).expect("read").expect("team");
        assert_eq!(team[0].ability, None);
        assert_eq!(team[0].nature, Some("Hardy"), "nature 0 is Hardy, a real nature");
    }

    #[test]
    fn the_species_types_come_from_the_roms_personal_data() {
        // (the test-only stand-in for a ROM's a/0/1/6: entry n holds its two type ids and its rate)
        let mut parts: Vec<Vec<u8>> = vec![Vec::new(); 700];
        let mut entry = vec![0u8; 0x4c];
        entry[6] = 11; // Grass
        entry[7] = 3; // Poison
        entry[8] = 45;
        parts[1] = entry;
        let slices: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let types = crate::types::SpeciesTypes::from_parts(&slices, &Value::Null).expect("types");

        let mut without = PartyTracker::default();
        let team = without.update(&core(&[bulba(33)])).expect("read").expect("team");
        assert_eq!(
            team[0].types,
            Vec::<&str>::new(),
            "without the table: no types, never a guess"
        );

        let mut with = PartyTracker::default().with_types(Some(types));
        let team = with.update(&core(&[bulba(33)])).expect("read").expect("team");
        assert_eq!(team[0].types, vec!["Grass", "Poison"]);
    }
}
