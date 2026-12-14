//! The battle in progress, as the Gen 5 game shows it: wild or trainer, the foe (species, level,
//! gender, shininess, HP, status, moves) and which of the player's team is out.
//!
//! The reading is souldew's Gen 5 path (`shared/live/parse.mjs`: the battle's own structs, the two
//! battle orders, the heap's party copies), ported in the `port::battle_g5` module. This module
//! finds the RAM windows the port needs, turns its answer into the relay's `fight` object, and reads
//! the battle's team-order pointer arrays itself too: the game moves the mon that switches in to the
//! front of one array (`address - 0x0C` pointers), so the active slot follows a mid-battle switch
//! even when the port's cached order is unreadable or still names the previous mon.
//!
//! What is deliberately not read:
//! - the foe's moves are **ids** (the copy's four move numbers): the moves table that names them is
//!   T1's (`moves.rs`);
//! - `types` is `null`: the Gen 5 battle struct holds no type ids, and species types come from the
//!   ROM's personal data (`types.rs`). Never guessed from the species here.
//! - catch chance (`catch`) is T1's `catch.rs`;
//! - doubles: souldew's Gen 5 path reads **one** foe and one active slot per side; its `foes` and
//!   `actives` lists are the Gen 4 (HeartGold/SoulSilver) shape. A Gen 5 battle struct is told by the
//!   PID its pointer leads to, not by a fixed battler slot, and the order arrays name the lead mon, so
//!   a double battle reads as its lead pair. No double battle is reachable from the Boundless save
//!   used to check this (0 badges; Route 20's Twins double battle and the dark grass are past the
//!   Hiker who blocks the east side until the Basic Badge), so both foes/second active stay unknown;
//!   the contract's `active` is a list for the day that changes and [`Fight::from_battle`] already
//!   takes an `actives` list if the port ever emits one.
//!
//! The species table is the hack's (`names::species_table`, souldew's `sp5`) so a Boundless number
//! maps to its National Dex id the same way the party reader does it.

use std::collections::HashMap;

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
    /// The form the copy holds (0 for a species' own, 1 for a regional form …): the foe's types follow
    /// it (`types::SpeciesTypes::types_form`). Not part of contract v2's `foes[]`.
    pub form: u8,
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

    /// One `port::battle_g5` battle answer as plain fields. `None` for an answer that is no battle.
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
        // Who is out: souldew's `actives` is the list of the player's battlers in a double battle (Gen 4
        // shape), `active` the single one Gen 3–5 emit. Both are read, so a port that learns doubles
        // needs no change here.
        let outs: Vec<Active> = if let Some(list) = v["actives"].as_array().filter(|l| !l.is_empty()) {
            list.iter().filter_map(Active::from_battle).collect()
        } else {
            match &v["active"] {
                Value::Array(list) => list.iter().filter_map(Active::from_battle).collect(),
                single => Active::from_battle(single).into_iter().collect(),
            }
        };
        let mut active: Vec<usize> = outs.iter().map(|out| out.slot).collect();
        active.dedup();
        let mut ours = outs;
        if active.is_empty()
            && let Some(index) = v["active"]["index"].as_u64()
        {
            // (an index without the HP: the game did not read the struct it belongs to)
            active = vec![index as usize];
            ours = vec![Active::from_battle(&v["active"])].into_iter().flatten().collect();
        }
        Some(Self {
            kind,
            active,
            ours,
            foes,
        })
    }
}

impl Active {
    /// One `port::battle_g5` active entry (`{index, hp, maxHp, status}`) as plain fields; `None` when the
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
            form: v["form"]
                .as_u64()
                .and_then(|form| u8::try_from(form).ok())
                .unwrap_or(0),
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
    /// `{ "sp5": ... }`, the hack's species table for `port::party5` (`None` for retail numbers).
    tables: Option<Value>,
    /// The National Dex number → the number this game gives it (a hack numbers its own Pokémon its own
    /// way): the battle structs hold the *game's* number, the party and the battle's copies the National
    /// one, so the struct search has to be asked in the game's numbering (`game_numbers`).
    game_numbers: HashMap<u16, u16>,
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
        let game_numbers = species.as_ref().map_or_else(HashMap::new, national_to_game);
        Self {
            tables: species.map(|sp5| json!({ "sp5": sp5 })),
            game_numbers,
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
        let heap_bytes = heap_slice(ram)?;
        let heap = hex(heap_bytes);
        let party5 = party_json(party);
        let copies = self.copies(ram)?;
        let enemy = crate::port::battle_g5::battle5_enemy(
            party5.clone(),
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

        // gen5Structs reads both sides' mons: the battle copy's order does not matter, the PID does. The
        // species it compares against is the *game's* number, which is what the struct holds – for a
        // hack's own Pokémon that is not the National Dex number the party and the copies carry
        // (`game_numbers`). Passed as the National one, souldew's search finds no struct for those Pokémon
        // and their HP stays at the value their battle copy froze (a wild Fletchling read 16/16 after it
        // fainted, measured: fight-B on Route 19).
        let mut mons = struct_scan_mons(&foe, &self.game_numbers);
        mons.extend(struct_scan_mons(&party5, &self.game_numbers));
        let structs = crate::port::battle_g5::battle5_structs(
            heap.clone(),
            HEAP_START as f64,
            mons,
            copies.clone(),
            Some(self.structs.clone()),
            true,
        )
        .ok()?;
        self.structs = json!({ "byPid": structs["byPid"] });
        let structs_json = structs["structs"].as_array().cloned().unwrap_or_default();

        let battle = crate::port::battle_g5::battle5_fight(
            heap,
            HEAP_START as f64,
            party5,
            foe,
            mine.clone(),
            copies,
            structs_json.clone(),
            Some(self.orders.clone()),
            true,
        )
        .ok()?;
        self.orders = battle["orders"].clone();
        let mut fight = Fight::from_battle(&battle["fight"])?;
        self.apply_battle_order(&mut fight, heap_bytes, party, &structs_json, mine.as_deref());
        Some(fight)
    }

    /// Prefer the game's own team order when the port's answer is missing or stale.
    ///
    /// The battle keeps each side's team as pointer arrays of its battle structs (`gen5Orders`); a
    /// switched Pokémon moves to the front of one array, so it is the game's record of who is out.
    /// The port reads it with souldew's rules already; this reads the same arrays straight from the
    /// heap, so a cached or unreadable order in the port cannot leave the previous mon on the panel.
    fn apply_battle_order(
        &self,
        fight: &mut Fight,
        heap: &[u8],
        party: &[Mon],
        structs: &[Value],
        mine: Option<&[Value]>,
    ) {
        // (the port's contract already handles multiple actives; only a single/empty answer is
        // repaired here until doubles are read through the same arrays)
        if fight.active.len() > 1 {
            return;
        }
        let info = structs_by_pid(structs);
        let Some(members) = order_mons(party, &info) else {
            return;
        };
        let Some(slot) = active_from_order(heap, &members) else {
            return;
        };
        if fight.active.as_slice() == [slot] && fight.ours.iter().any(|out| out.slot == slot) {
            return;
        }
        fight.active = vec![slot];
        fight.ours = active_for_slot(party, &info, mine, slot).into_iter().collect();
    }

    /// A battle ended: remember what every copy in RAM holds now, so a freed block of this battle
    /// cannot pass for the next one's opponent or for a fresh copy of the player's (souldew's
    /// `retireCopies`). A caller that sees no battle calls this, then keeps using the reader.
    ///
    /// The player's copies are retired with the rest, as souldew does it: a leftover of this battle that
    /// still holds the team must not pass for the next battle's live copy (its old HP would hide a hit).
    /// Measured: ending a battle and starting the next one in the same session does not lose the copy
    /// either way (the heap hands out a fresh block), so the two behaviours cannot be told apart live.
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
    ///
    /// The whole 4 MB are scanned, as souldew's own scan does: a copy missed here leaves the reader
    /// without the player's side – no active slot, no battle structs, an opponent at the HP its frozen
    /// copy holds.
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
                    .and_then(|w| crate::port::party5::read_party5(hex(w), self.tables.clone()).ok())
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
/// PID is the key's first part (`<pid hex>-<tid>-<sid>` from `port::party5`); a key without one is
/// no party member, and that read claims nothing.
fn party_json(party: &[Mon]) -> Vec<Value> {
    party
        .iter()
        .filter_map(|m| {
            let pid = pid_of(m)?;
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

/// The PID of a party member, out of its key (`<pid hex>-<tid>-<sid>` from `port::party5`): the battle
/// reader tells a mon by it.
fn pid_of(m: &Mon) -> Option<u64> {
    u64::from_str_radix(m.key.split('-').next()?, 16).ok()
}

/// The hack's species table (souldew's `sp5`: `map[game number] = National Dex`, 0 for a slot with no
/// Pokémon) as National Dex → the game's own number, for the battle struct search.
///
/// Retail numbers keep themselves (a hack keeps 1–649 at their own numbers); the first game number that
/// names a National one wins, and a number the table maps nowhere is left out (no struct to look for).
fn national_to_game(sp5: &Value) -> HashMap<u16, u16> {
    let mut out: HashMap<u16, u16> = HashMap::new();
    for (game, national) in sp5["map"].as_array().into_iter().flatten().enumerate() {
        let (Ok(game), Some(national)) = (u16::try_from(game), national.as_u64()) else {
            continue;
        };
        let Ok(national) = u16::try_from(national) else {
            continue;
        };
        if game > 0 && national > 0 {
            out.entry(national).or_insert(game);
        }
    }
    out
}

/// A mon as the battle struct search needs it: the same PID and level, with the *game's* species number
/// in `species` (the struct holds that one). A mon whose number the table does not name keeps its own.
fn struct_scan_mons(mons: &[Value], game_numbers: &HashMap<u16, u16>) -> Vec<Value> {
    mons.iter()
        .map(|mon| {
            let mut mon = mon.clone();
            if let Some(species) = mon["species"]
                .as_u64()
                .and_then(|s| u16::try_from(s).ok())
            {
                let game = game_numbers.get(&species).copied().unwrap_or(species);
                mon["species"] = json!(game);
            }
            mon
        })
        .collect()
}

fn heap_slice(ram: &[u8]) -> Option<&[u8]> {
    let start = (HEAP_START - DS_RAM_START) as usize;
    let end = start.checked_add(HEAP_LEN)?;
    ram.get(start..end)
}



/// One battle struct as `battle5_structs` reports it: live HP, status bits and the addresses its
/// copies were found at (species addresses; the game's order arrays hold `address - 0x0C`).
#[derive(Clone, Debug, Default)]
struct Struct5Info {
    hp: u16,
    status: Option<i64>,
    addrs: Vec<u32>,
}

/// The port's struct list (`[pid, {hp, maxHp, status, addrs}]`) by PID.
fn structs_by_pid(list: &[Value]) -> HashMap<u64, Struct5Info> {
    let mut out = HashMap::new();
    for entry in list {
        let Some(pid) = entry.get(0).and_then(Value::as_u64) else {
            continue;
        };
        let Some(info) = entry.get(1) else {
            continue;
        };
        let mut s = Struct5Info {
            status: info["status"].as_i64(),
            ..Struct5Info::default()
        };
        if let Some(hp) = info["hp"].as_u64().and_then(|v| u16::try_from(v).ok()) {
            s.hp = hp;
        }
        s.addrs = info["addrs"]
            .as_array()
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_u64)
                    .filter_map(|a| u32::try_from(a).ok())
                    .collect()
            })
            .unwrap_or_default();
        out.insert(pid, s);
    }
    out
}

/// One of the player's party as the battle-order reader needs it.
#[derive(Clone, Debug)]
struct OrderMon {
    /// Index into the save party (what [`Fight::active`] carries).
    slot: usize,
    is_egg: bool,
    /// Battle-struct HP when known, else the save party's.
    hp: u16,
    /// Species addresses of its battle structs (`battle5_structs`'s `addrs`).
    addrs: Vec<u32>,
}

fn order_mons(party: &[Mon], info: &HashMap<u64, Struct5Info>) -> Option<Vec<OrderMon>> {
    let mut out = Vec::with_capacity(party.len());
    for (slot, m) in party.iter().enumerate() {
        let pid = pid_of(m)?;
        let s = info.get(&pid);
        out.push(OrderMon {
            slot,
            is_egg: m.is_egg,
            hp: s.map_or(m.hp, |s| s.hp.min(m.max_hp)),
            addrs: s.map(|s| s.addrs.clone()).unwrap_or_default(),
        });
    }
    Some(out)
}

/// The battle's team-order pointer arrays as member indexes (souldew `gen5Orders`): every array of
/// `members.len()` pointers covers each member's battle struct once. A pointer holds the struct's
/// `pp` word, `0x0C` before its species (`souldew`: `a - G5PTR`, `G5PTR = 0x0C`). At most 8 arrays.
fn team_orders(heap: &[u8], members: &[OrderMon]) -> Vec<Vec<usize>> {
    let n = members.len();
    if n == 0 {
        return Vec::new();
    }
    // The game's pointer arrays hold `struct address - 0x0C`; map each to its member.
    let mut ptrs: HashMap<u32, usize> = HashMap::new();
    for (i, m) in members.iter().enumerate() {
        for &a in &m.addrs {
            if let Some(ptr) = a.checked_sub(0x0c) {
                ptrs.insert(ptr, i);
            }
        }
    }
    // souldew needs every member's struct for an array to name the whole team.
    if members
        .iter()
        .enumerate()
        .any(|(i, m)| m.addrs.is_empty() || !ptrs.values().any(|&v| v == i))
    {
        return Vec::new();
    }
    let size = n * 4;
    let mut orders = Vec::new();
    let mut x = 0usize;
    while x + size <= heap.len() && orders.len() < 8 {
        if ptrs.contains_key(&u32_at(heap, x)) {
            let mut order = Vec::with_capacity(n);
            let mut seen = vec![false; n];
            let mut ok = true;
            for k in 0..n {
                match ptrs.get(&u32_at(heap, x + k * 4)) {
                    Some(&i) if !seen[i] => {
                        seen[i] = true;
                        order.push(i);
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                orders.push(order);
            }
        }
        x += 4;
    }
    orders
}

/// Who is out from the battle's team-order arrays: the first member of the array that is not the
/// party's own order, else the lead (the first member that can fight; `gen5Active`).
fn active_from_orders(members: &[OrderMon], orders: &[Vec<usize>]) -> Option<usize> {
    if members.is_empty() {
        return None;
    }
    if members.len() == 1 {
        return Some(members[0].slot);
    }
    let moved = orders
        .iter()
        .find(|order| order.iter().enumerate().any(|(k, &i)| i != k));
    let index = match moved {
        Some(order) => order[0],
        None => {
            let lead = members.iter().position(|m| !m.is_egg && m.hp > 0);
            if members[0].is_egg || members[0].hp == 0 {
                lead.unwrap_or(0)
            } else {
                0
            }
        }
    };
    members.get(index).map(|m| m.slot)
}

/// The active party slot from the heap's battle-order arrays; without them, when only one member
/// has a battle struct, that member is the one the game made a struct for (the one that is out).
fn active_from_order(heap: &[u8], members: &[OrderMon]) -> Option<usize> {
    let orders = team_orders(heap, members);
    if !orders.is_empty() {
        return active_from_orders(members, &orders);
    }
    if members.len() == 1 {
        return Some(members[0].slot);
    }
    let mut found = members.iter().filter(|m| !m.addrs.is_empty());
    let first = found.next()?;
    if found.next().is_none() && !first.is_egg {
        Some(first.slot)
    } else {
        None
    }
}

/// The battle's live HP, status and max HP for one party slot, as the battle structs see them.
fn active_for_slot(
    party: &[Mon],
    info: &HashMap<u64, Struct5Info>,
    mine: Option<&[Value]>,
    slot: usize,
) -> Option<Active> {
    let member = party.get(slot)?;
    let pid = pid_of(member)?;
    let copy = mine.and_then(|list| list.iter().find(|m| m["pid"].as_u64() == Some(pid)));
    let s = info.get(&pid);
    let hp = s.map_or_else(
        || copy.and_then(|m| u16_field(m, "hp")).unwrap_or(member.hp),
        |s| s.hp.min(member.max_hp),
    );
    let status = copy
        .and_then(|m| m["status"].as_i64())
        .or_else(|| s.and_then(|s| s.status))
        .and_then(status_label)
        .map(str::to_string);
    Some(Active {
        slot,
        hp,
        max_hp: member.max_hp,
        status,
    })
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
    fn the_struct_search_asks_in_the_games_own_numbering() {
        // The hack numbers Fletchling 713 (National 661) and keeps 1–649 at their own numbers: the
        // battle struct holds 713, the party and the battle's copies hold 661.
        let mut map = vec![json!(0); 1086];
        for (game, national) in [(1u16, 1u16), (713, 661), (887, 824)] {
            map[usize::from(game)] = json!(national);
        }
        let numbers = national_to_game(&json!({ "map": map, "max": 1085 }));
        assert_eq!(numbers.get(&661), Some(&713));
        assert_eq!(numbers.get(&824), Some(&887));
        assert_eq!(numbers.get(&1), Some(&1), "a retail number is its own");
        assert!(!numbers.contains_key(&0), "0 is no Pokémon");

        let mons = vec![
            json!({ "pid": 0xea55_de60u64, "species": 661, "level": 3, "hp": 16, "maxHp": 16 }),
            json!({ "pid": 1, "species": 1, "level": 12 }),
            json!({ "pid": 2, "species": 9999 }),
        ];
        let scan = struct_scan_mons(&mons, &numbers);
        assert_eq!(scan[0]["species"], json!(713), "the game's number, as the struct has it");
        assert_eq!(scan[0]["pid"], json!(0xea55_de60u64), "the PID is the one that counts");
        assert_eq!(scan[1]["species"], json!(1));
        assert_eq!(scan[2]["species"], json!(9999), "a number the table does not name keeps its own");
    }

    #[test]
    fn a_foes_form_comes_with_it_and_stays_out_of_the_contract() {
        let v = json!({
            "kind": "wild",
            "enemy": { "species": 264, "level": 5, "hp": 20, "maxHp": 20, "form": 1, "moves": [] },
            "active": { "index": 0, "hp": 20, "maxHp": 20, "status": 0 },
        });
        let fight = Fight::from_battle(&v).expect("a battle");
        assert_eq!(fight.foes[0].form, 1, "the copy's form: a Galarian form here");
        assert_eq!(fight.to_json()["foes"][0].get("form"), None, "contract v2 has no form");
        let plain = json!({
            "kind": "wild",
            "enemy": { "species": 263, "level": 5, "hp": 20, "maxHp": 20, "moves": [] },
            "active": Value::Null,
        });
        assert_eq!(Fight::from_battle(&plain).expect("a battle").foes[0].form, 0);
    }

    #[test]
    fn both_actives_of_a_double_battle_are_read_when_the_reader_lists_them() {
        // souldew's Gen 4 shape: `actives` lists both of the player's battlers beside the first `active`.
        let v = json!({
            "kind": "trainer",
            "enemy": { "species": 504, "level": 8, "hp": 12, "maxHp": 30, "moves": [] },
            "active": { "index": 0, "hp": 22, "maxHp": 40, "status": 0 },
            "actives": [
                { "index": 0, "hp": 22, "maxHp": 40, "status": 0 },
                { "index": 2, "hp": 31, "maxHp": 31, "status": 0 },
            ],
        });
        let fight = Fight::from_battle(&v).expect("a battle");
        assert_eq!(fight.active, vec![0, 2], "both slots that are out");
        assert_eq!(fight.ours.len(), 2);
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
        assert!(heap_slice(&ram_of(0x100)).is_none(), "no battle heap");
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

    // ------------------------------------------------ the battle's own team order

    fn team_mon(pid: u32, hp: u16, max_hp: u16) -> Mon {
        Mon {
            key: format!("{pid:08x}-1-1"),
            species: 1,
            nickname: format!("M{pid}"),
            level: 10,
            hp,
            max_hp,
            ..Default::default()
        }
    }

    /// A heap window with each mon's battle struct (`addrs`, species addresses) and the given
    /// pointer arrays (member indexes; each entry written as `address - 0x0C`, the game's `pp` word).
    fn order_heap(members: &[OrderMon], arrays: &[&[usize]]) -> Vec<u8> {
        let mut heap = vec![0u8; 0x1000];
        for (k, array) in arrays.iter().enumerate() {
            let at = 0x200 + k * 0x40;
            for (i, &member) in array.iter().enumerate() {
                let ptr = members[member].addrs[0] - 0x0c;
                heap[at + i * 4..at + i * 4 + 4].copy_from_slice(&ptr.to_le_bytes());
            }
        }
        heap
    }

    fn three_members() -> Vec<OrderMon> {
        vec![
            OrderMon { slot: 0, is_egg: false, hp: 18, addrs: vec![0x0220_0100] },
            OrderMon { slot: 1, is_egg: false, hp: 21, addrs: vec![0x0220_0200] },
            OrderMon { slot: 2, is_egg: false, hp: 27, addrs: vec![0x0220_0300] },
        ]
    }

    #[test]
    fn the_battle_order_array_names_the_switched_mon() {
        let members = three_members();
        // Both arrays the game keeps: one in the save party's order, one in battle order.
        let heap = order_heap(&members, &[&[0, 1, 2], &[1, 0, 2]]);
        assert_eq!(
            team_orders(&heap, &members),
            vec![vec![0, 1, 2], vec![1, 0, 2]]
        );
        assert_eq!(
            active_from_order(&heap, &members),
            Some(1),
            "the moved array puts the mon that switched in first"
        );
        // A battle still with its lead out has only the identity order: the lead is out.
        let heap = order_heap(&members, &[&[0, 1, 2]]);
        assert_eq!(active_from_order(&heap, &members), Some(0));
    }

    #[test]
    fn the_lead_falls_back_to_the_first_one_that_can_fight() {
        let mut members = three_members();
        members[0].is_egg = true;
        let heap = order_heap(&members, &[&[0, 1, 2]]);
        assert_eq!(active_from_order(&heap, &members), Some(1));
        let mut members = three_members();
        members[0].hp = 0;
        let heap = order_heap(&members, &[&[0, 1, 2]]);
        assert_eq!(
            active_from_order(&heap, &members),
            Some(1),
            "a fainted lead is skipped, as souldew's gen5Active does"
        );
        // Both the lead and the second can fight: the lead stays.
        let members = three_members();
        let heap = order_heap(&members, &[&[0, 1, 2]]);
        assert_eq!(active_from_order(&heap, &members), Some(0));
    }

    #[test]
    fn a_pointer_that_is_struct_plus_0x0c_is_not_an_order_array() {
        let members = three_members();
        let mut heap = vec![0u8; 0x1000];
        for (i, m) in members.iter().enumerate() {
            // The old sign error: +0x0C instead of -0x0C never matches the game's arrays.
            let ptr = m.addrs[0] + 0x0c;
            heap[0x200 + i * 4..0x204 + i * 4].copy_from_slice(&ptr.to_le_bytes());
        }
        assert!(team_orders(&heap, &members).is_empty());
        assert_eq!(
            active_from_order(&heap, &members),
            None,
            "with no array, the slot is unreadable rather than guessed"
        );
    }

    #[test]
    fn a_member_without_a_struct_makes_the_order_unreadable() {
        let mut members = three_members();
        members[2].addrs.clear();
        let heap = vec![0u8; 0x1000];
        assert!(team_orders(&heap, &members).is_empty());
        assert_eq!(active_from_order(&heap, &members), None);
        // Only one member has a struct: the game made one for the mon that is out.
        let mut members = three_members();
        members[1].addrs.clear();
        members[2].addrs.clear();
        assert_eq!(active_from_order(&heap, &members), Some(0));
    }

    #[test]
    fn the_reader_prefers_the_live_order_and_carries_its_live_hp() {
        let party = vec![
            team_mon(0xdcd0_4dac, 18, 35),
            team_mon(0x2ef9_3325, 24, 24),
            team_mon(0xe5c8_74e4, 27, 27),
        ];
        // The port's answer is stale (slot 0 still out) while the heap's order array says slot 1.
        let mut fight = Fight {
            kind: Kind::Wild,
            active: vec![0],
            ours: vec![Active {
                slot: 0,
                hp: 18,
                max_hp: 35,
                status: None,
            }],
            foes: vec![],
        };
        let heap = order_heap(&three_members(), &[&[0, 1, 2], &[1, 0, 2]]);
        let structs = json!([
            [0xdcd0_4dacu64, { "hp": 18, "maxHp": 35, "status": null, "addrs": [0x0220_0100u32] }],
            [0x2ef9_3325u64, { "hp": 21, "maxHp": 24, "status": 0, "addrs": [0x0220_0200u32] }],
            [0xe5c8_74e4u64, { "hp": 27, "maxHp": 27, "status": null, "addrs": [0x0220_0300u32] }],
        ]);
        let reader = FightReader::default();
        reader.apply_battle_order(
            &mut fight,
            &heap,
            &party,
            structs.as_array().expect("structs"),
            None,
        );
        assert_eq!(fight.active, vec![1], "the switched mon is out");
        assert_eq!(
            fight.ours,
            vec![Active {
                slot: 1,
                hp: 21,
                max_hp: 24,
                status: None
            }]
        );
        // A valid port answer is left as it is (its HP and status already came from the battle).
        let mut keep = Fight {
            kind: Kind::Wild,
            active: vec![1],
            ours: vec![Active {
                slot: 1,
                hp: 21,
                max_hp: 24,
                status: Some("PSN".to_string()),
            }],
            foes: vec![],
        };
        reader.apply_battle_order(
            &mut keep,
            &heap,
            &party,
            structs.as_array().expect("structs"),
            None,
        );
        assert_eq!(keep.ours[0].status.as_deref(), Some("PSN"));
        // An empty answer is filled too (the user saw `active: []`).
        let mut empty = Fight {
            kind: Kind::Wild,
            active: vec![],
            ours: vec![],
            foes: vec![],
        };
        reader.apply_battle_order(
            &mut empty,
            &heap,
            &party,
            structs.as_array().expect("structs"),
            None,
        );
        assert_eq!(empty.active, vec![1]);
    }

    #[test]
    fn a_double_answer_is_not_cut_down_to_one_active() {
        let party = vec![team_mon(1, 10, 10), team_mon(2, 10, 10)];
        let members = vec![
            OrderMon { slot: 0, is_egg: false, hp: 10, addrs: vec![0x0220_0100] },
            OrderMon { slot: 1, is_egg: false, hp: 10, addrs: vec![0x0220_0200] },
        ];
        let heap = order_heap(&members, &[&[0, 1]]);
        let structs = json!([
            [1u64, { "hp": 10, "maxHp": 10, "status": null, "addrs": [0x0220_0100u32] }],
            [2u64, { "hp": 10, "maxHp": 10, "status": null, "addrs": [0x0220_0200u32] }],
        ]);
        let mut fight = Fight {
            kind: Kind::Trainer,
            active: vec![0, 1],
            ours: vec![],
            foes: vec![],
        };
        FightReader::default().apply_battle_order(
            &mut fight,
            &heap,
            &party,
            structs.as_array().expect("structs"),
            None,
        );
        assert_eq!(fight.active, vec![0, 1]);
    }

    // ------------------------------------------------ a real dump

    /// A hack's own Pokémon on the battle screen: the bB2 dump recorded on Route 19 (fight-B's wild
    /// Fletchling, species 713 in the game's numbering / 661 in the National Dex, after it fainted).
    /// The battle struct search must be asked in the game's numbering: asked in the National one it
    /// found no struct for it and the panel kept the 16/16 its frozen copy held (measured at 36da3bb,
    /// and souldew's own reader does the same on the same dump).
    ///
    /// ```text
    /// RYU_RAM_DUMP=<the recorded dump> RYU_ROM="$HOME/Downloads/pokimon/Boundless Black 2.nds" \
    ///   cargo test fight_b_ -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "needs the recorded RAM dump in RYU_RAM_DUMP and the ROM in RYU_ROM (see the doc comment)"]
    fn fight_b_foe_of_a_hack_species_follows_its_hp() {
        let dump = std::env::var("RYU_RAM_DUMP").expect("RYU_RAM_DUMP: a frontend dump");
        let rom = std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read");
        let ram = std::fs::read(&dump).expect("dump");
        let sp5 = crate::names::species_table(std::path::Path::new(&rom)).expect("species table");
        let reader = FightReader::new(Some(sp5.clone()));
        let party = save_party(&reader, &ram).expect("the dump shows no save party");
        let fight = FightReader::new(Some(sp5))
            .update(&ram, &party)
            .expect("no battle read");
        let foe = &fight.foes[0];
        eprintln!("foe {} Lv{} {}/{}", foe.species, foe.level, foe.hp, foe.max_hp);
        assert_eq!(foe.species, 661, "the wild Fletchling, by its National Dex number");
        assert_eq!((foe.hp, foe.max_hp), (0, 16), "fainted on the screen: its struct says 0");
    }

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

    /// The real switch dumps made with the control driver: with Luke out, then after switching to
    /// webito (slot 1 of the save party), then after switching back. The game's team-order array
    /// moves the switched mon to the front; the reader must follow it.
    ///
    /// ```text
    /// RYU_RAM_BEFORE=/tmp/ryu-t2-XXXX/ram-before.bin \
    ///   RYU_RAM_AFTER=/tmp/ryu-t2-XXXX/ram-webito2.bin \
    ///   RYU_RAM_BACK=/tmp/ryu-t2-XXXX/ram-back2.bin \
    ///   RYU_ROM="$HOME/Downloads/pokimon/Boundless Black 2.nds" \
    ///   cargo test switch_dump -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "needs the recorded switch RAM dumps in RYU_RAM_BEFORE/RYU_RAM_AFTER (optional RYU_RAM_BACK) and the ROM in RYU_ROM"]
    fn switch_dump_follows_the_active_slot() {
        let before_path =
            std::env::var("RYU_RAM_BEFORE").expect("RYU_RAM_BEFORE: a dump with the lead out");
        let after_path =
            std::env::var("RYU_RAM_AFTER").expect("RYU_RAM_AFTER: a dump after switching");
        let rom = std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read");
        let sp5 = crate::names::species_table(std::path::Path::new(&rom)).expect("species table");
        let read = |path: &str| -> Fight {
            let ram = std::fs::read(path).expect("dump");
            let reader = FightReader::new(Some(sp5.clone()));
            let party = save_party(&reader, &ram).expect("the dump shows no save party");
            FightReader::new(Some(sp5.clone()))
                .update(&ram, &party)
                .expect("no battle read")
        };
        let before = read(&before_path);
        let after = read(&after_path);
        eprintln!("before active {:?} ours {:?}", before.active, before.ours);
        eprintln!("after active {:?} ours {:?}", after.active, after.ours);
        assert_eq!(before.active, vec![0], "Luke is out before the switch");
        assert_eq!(after.active, vec![1], "webito is out after the switch");
        assert_eq!(
            after.ours.iter().map(|out| out.slot).collect::<Vec<_>>(),
            vec![1],
            "the overlay is for the mon that switched in"
        );
        if let Ok(back_path) = std::env::var("RYU_RAM_BACK") {
            let back = read(&back_path);
            eprintln!("back active {:?} ours {:?}", back.active, back.ours);
            assert_eq!(back.active, vec![0], "switching back brings Luke out again");
        }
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
                    let owned = crate::port::party5::owned_copy5(hex(win), tables).ok()?;
                    if owned["owned"].as_bool() == Some(true)
                        && let Some(mons) = ram
                            .get(o..o + 8 + PK5_LEN * count as usize)
                            .and_then(|w| {
                                crate::port::party5::read_party5(hex(w), reader.tables.clone()).ok()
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
