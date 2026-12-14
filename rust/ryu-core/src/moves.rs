//! A move by its number: name, type, power and damage class, as a Gen 5 game has them.
//!
//! The data is embedded, generated from souldew's own table (`data/source/moves.json` and
//! `data/source/pokeapi.json`, both built from PokéAPI) by `data/gen-moves.mjs` into `data/moves.txt`
//! – 742 moves, the last one PokéAPI's. Type and power are the ones *Gen 5* uses (72 moves differ
//! from the newest data: Vine Whip is 35, not 45); the class is Gen 5's own per-move one.
//!
//! A power of 0 in the data – a status move, or a variable-power one like Seismic Toss – is `None`,
//! the contract's `power: null`: a made-up 0 would read as "no damage".
//!
//! A number the data does not hold (0, or past 742 – Boundless Black 2's own moves go to 919) is
//! unknown: [`info`] is `None` and [`json`] carries four nulls, never a guessed name or type.

use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::names;

/// The Gen 5 move data archive (`a/0/2/1`): one 36-byte entry per move number, the game's own powers
/// and types (a hack rebalances them: Boundless Black 2's Tackle is 40, its Vine Whip 45).
const MOVE_NARC: &str = "a/0/2/1";
/// One move's entry (PKHeX `BattleMove`, Gen 5): type id at +0, class at +2 (0 status, 1 physical,
/// 2 special) and power at +3.
const MOVE_ENTRY: usize = 36;

/// How a move deals its damage (Gen 4's own class per move, which Gen 5 keeps).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Physical,
    Special,
    Status,
}

impl Category {
    /// The contract's word for it: `"physical"`, `"special"` or `"status"`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Category::Physical => "physical",
            Category::Special => "special",
            Category::Status => "status",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "physical" => Some(Category::Physical),
            "special" => Some(Category::Special),
            "status" => Some(Category::Status),
            _ => None,
        }
    }
}

/// One move, as the app shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveInfo {
    /// The English name ("Vine Whip").
    pub name: &'static str,
    /// The type, capitalised as the contract carries it ("Grass").
    pub type_name: &'static str,
    /// The base power; `None` for a move the data gives no power (a status move, a variable one).
    pub power: Option<u16>,
    pub category: Category,
}

/// The generated table (`data/gen-moves.mjs`), embedded as `id|name|type|power|category` rows.
const MOVES: &str = include_str!("../data/moves.txt");

/// The ROM's own table, once a caller gave it one ([`install`]): the game's names and numbers win over
/// the embedded ones, which stay the fallback for a number the ROM does not name.
static ROM: OnceLock<Vec<Option<MoveInfo>>> = OnceLock::new();

/// The rows by move number, parsed once.
fn table() -> &'static [Option<MoveInfo>] {
    static TABLE: OnceLock<Vec<Option<MoveInfo>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut rows: Vec<Option<MoveInfo>> = Vec::new();
        for line in MOVES.lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let mut fields = line.split('|');
            let Some(id) = fields.next().and_then(|n| n.parse::<usize>().ok()) else {
                continue;
            };
            let (Some(name), Some(type_name), Some(power), Some(category)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Some(category) = Category::parse(category) else {
                continue;
            };
            let info = MoveInfo {
                name,
                type_name,
                power: power.parse::<u16>().ok().filter(|p| *p > 0),
                category,
            };
            if rows.len() <= id {
                rows.resize(id + 1, None);
            }
            rows[id] = Some(info);
        }
        rows
    })
}

/// The move with this number, or `None` when the game's data has none.
///
/// The ROM's own table is asked first (`install`), the embedded one after it: a move the game has but
/// its text does not name comes back with an empty name and the game's type, power and class.
#[must_use]
pub fn info(id: u16) -> Option<MoveInfo> {
    if let Some(Some(info)) = ROM.get().and_then(|rom| rom.get(usize::from(id))) {
        return Some(*info);
    }
    table().get(usize::from(id)).copied().flatten()
}

/// The move's English name, or `None` when unknown (a move the game's text does not name has none).
#[must_use]
pub fn name(id: u16) -> Option<&'static str> {
    info(id).map(|m| m.name).filter(|name| !name.is_empty())
}

/// One `moves[]` entry of the contract, by the number a party or battle read gives: `{ name, type,
/// power, category }`, a field the data does not hold is null (a move the game's text does not name has
/// `name: null` and the numbers its data holds).
#[must_use]
pub fn json(id: u16) -> Value {
    match info(id) {
        Some(m) => json!({
            "name": if m.name.is_empty() { Value::Null } else { Value::from(m.name) },
            "type": m.type_name,
            "power": m.power,
            "category": m.category.label(),
        }),
        None => json!({ "name": Value::Null, "type": Value::Null, "power": Value::Null,
                        "category": Value::Null }),
    }
}

/// Give [`info`] the ROM's own move table: its names from the text bank (`names::move_names`) and its
/// type, power and class from the move data archive. Called once, at startup, with the ROM in memory;
/// every name is leaked, so [`MoveInfo`] keeps its `&'static str` and the table is read without a copy.
/// Returns how many moves the ROM names or datas.
///
/// A ROM without the move archive (an older game, a hack that moved it) is an error: the caller keeps
/// the embedded table, as the app did before.
pub fn install(rom: &[u8]) -> Result<usize, String> {
    let table = rom_table(rom)?;
    let count = table.iter().filter(|info| info.is_some()).count();
    // (a second install keeps the first table: the ROM is read once per process)
    let _ = ROM.set(table);
    Ok(count)
}

/// The ROM's own move table, built from its move data archive (`a/0/2/1`) and name bank (`a/0/0/2`).
///
/// The names are leaked into `&'static str` (the contract's [`MoveInfo`] borrows them for the life of
/// the process, which is what a table read once at startup is).
pub fn rom_table(rom: &[u8]) -> Result<Vec<Option<MoveInfo>>, String> {
    let archive = names::nds_file(rom, MOVE_NARC)?.ok_or_else(|| format!("no {MOVE_NARC} in the ROM"))?;
    let entries = names::narc_files(archive)?;
    if entries.iter().any(|entry| entry.len() != MOVE_ENTRY) {
        return Err(format!(
            "{MOVE_NARC} is no move table: every entry must be {MOVE_ENTRY} bytes"
        ));
    }
    let names = names::move_names(rom, entries.len())?;
    Ok(merge(&names, &entries, |name| {
        // SAFETY: the leaked strings live for the rest of the process, exactly what `&'static str` says.
        Box::leak(name.into_boxed_str())
    }))
}

/// One move's type, power and class out of its entry (`None` for an empty slot: the game leaves a move
/// number it does not use all zero, its PP included).
fn data_of(entry: &[u8]) -> Option<(u8, Option<u16>, Category)> {
    let (type_id, category, power) = (entry.first()?, entry.get(2)?, entry.get(3)?);
    let pp = entry.get(4).copied().unwrap_or(0);
    // (a Normal status move – Growl – is type 0, class 0 and 0 power as well: only its PP tells it
    // from a number the game leaves empty)
    if *type_id == 0 && *category == 0 && *power == 0 && pp == 0 {
        return None; // no move at this number
    }
    let category = match category {
        0 => Category::Status,
        1 => Category::Physical,
        2 => Category::Special,
        _ => return None, // a class no Gen 5 game has
    };
    let power = (*power > 0).then_some(u16::from(*power));
    Some((*type_id, power, category))
}

/// The table of `names` (by move number) and the move data's entries, paired: a move the game datas but
/// its text does not name keeps an empty name, and a number either does not hold stays unknown.
fn merge(
    names: &[String],
    entries: &[&[u8]],
    intern: impl Fn(String) -> &'static str,
) -> Vec<Option<MoveInfo>> {
    let mut table: Vec<Option<MoveInfo>> = vec![None; entries.len().max(names.len())];
    for (id, entry) in entries.iter().enumerate() {
        let Some((type_id, power, category)) = data_of(entry) else {
            continue;
        };
        let Some(type_name) = crate::types::TYPES5.get(usize::from(type_id)) else {
            continue; // a type id the games do not have: no card rather than a guessed type
        };
        let name = names.get(id).map_or("", String::as_str);
        let name = if names::is_placeholder(name) {
            ""
        } else {
            intern(name.to_string())
        };
        table[id] = Some(MoveInfo {
            name,
            type_name,
            power,
            category,
        });
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_move_comes_with_its_gen_5_numbers() {
        assert_eq!(
            info(33),
            Some(MoveInfo {
                name: "Tackle",
                type_name: "Normal",
                power: Some(50),
                category: Category::Physical,
            })
        );
        assert_eq!(info(22).map(|m| m.power), Some(Some(35)), "Vine Whip as Gen 5 has it");
        assert_eq!(info(85).map(|m| m.power), Some(Some(95)), "Thunderbolt as Gen 5 has it");
        assert_eq!(info(85).map(|m| m.category), Some(Category::Special));
        assert_eq!(info(605).map(|m| (m.type_name, m.category)), Some(("Fairy", Category::Special)));
        assert_eq!(info(1).map(|m| m.name), Some("Pound"));
    }

    #[test]
    fn a_move_without_a_power_has_none_not_zero() {
        assert_eq!(
            info(45),
            Some(MoveInfo {
                name: "Growl",
                type_name: "Normal",
                power: None,
                category: Category::Status,
            })
        );
        assert_eq!(info(14).map(|m| (m.category, m.power)), Some((Category::Status, None)));
    }

    #[test]
    fn a_number_the_data_does_not_hold_is_unknown() {
        assert_eq!(info(0), None, "no move 0");
        assert_eq!(info(743), None, "past PokeAPI's last move (Boundless' own go to 919)");
        assert_eq!(info(919), None);
        assert_eq!(info(u16::MAX), None);
        assert_eq!(name(919), None);
    }

    #[test]
    fn the_contract_object_of_a_move() {
        assert_eq!(
            json(33),
            json!({ "name": "Tackle", "type": "Normal", "power": 50, "category": "physical" })
        );
        assert_eq!(
            json(45),
            json!({ "name": "Growl", "type": "Normal", "power": null, "category": "status" })
        );
        assert_eq!(
            json(743),
            json!({ "name": null, "type": null, "power": null, "category": null })
        );
    }

    #[test]
    fn the_whole_table_is_embedded() {
        let known = (1..=742).filter(|id| info(*id).is_some()).count();
        assert!(known >= 740, "{known} of 742 moves read from the table");
        for id in 1..=742 {
            let m = info(id).expect("every move 1..=742 is in the data");
            assert!(!m.name.is_empty() && !m.name.contains('|'));
            assert!(crate::chart::types(true).contains(&m.type_name.to_ascii_lowercase().as_str()),
                "move {id} ({}) has a type the chart knows", m.name);
        }
    }

    /// One 36-byte move entry of `a/0/2/1`: type id, class, power and PP where the game keeps them.
    fn entry(type_id: u8, category: u8, power: u8) -> [u8; MOVE_ENTRY] {
        let mut e = [0u8; MOVE_ENTRY];
        e[0] = type_id;
        e[2] = category;
        e[3] = power;
        e[4] = 20; // PP: a move slot the game fills always has some
        e
    }

    fn intern(name: String) -> &'static str {
        Box::leak(name.into_boxed_str())
    }

    #[test]
    fn a_move_entry_gives_its_type_class_and_power() {
        // Tackle and Vine Whip as Boundless has them: Gen 6's powers, not Gen 5's (50 and 35)
        let tackle = [entry(0, 1, 40), entry(11, 1, 45), entry(12, 2, 90), entry(0, 0, 0)];
        assert_eq!(data_of(&tackle[0]), Some((0, Some(40), Category::Physical)));
        assert_eq!(data_of(&tackle[1]), Some((11, Some(45), Category::Physical)));
        assert_eq!(data_of(&tackle[2]), Some((12, Some(90), Category::Special)));
        assert_eq!(
            data_of(&tackle[3]),
            Some((0, None, Category::Status)),
            "a status move has no power, not a zero"
        );
        assert_eq!(data_of(&[0u8; MOVE_ENTRY]), None, "an unused number holds no move");
        assert_eq!(data_of(&entry(0, 3, 40)), None, "a class no Gen 5 game has");
        // Growl: Normal, status, 0 power – told from an empty slot by its PP
        let mut growl = entry(0, 0, 0);
        assert_eq!(data_of(&growl), Some((0, None, Category::Status)));
        growl[4] = 0;
        assert_eq!(data_of(&growl), None, "no PP: the game left the number empty");
    }

    #[test]
    fn the_rom_table_pairs_the_names_with_the_data() {
        let names: Vec<String> = ["-----", "Destructor", "-----", "Golpe Karate"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let entries = [
            [0u8; MOVE_ENTRY], // no move 0
            entry(0, 1, 40), // 1: Destructor, Normal, physical, 40
            entry(11, 1, 45), // 2: the game datas it but its text does not name it
            entry(1, 1, 50),  // 3: Golpe Karate
        ];
        let slices: Vec<&[u8]> = entries.iter().map(|e| e.as_slice()).collect();
        let table = merge(&names, &slices, intern);
        assert_eq!(table[0], None);
        assert_eq!(
            table[1],
            Some(MoveInfo {
                name: "Destructor",
                type_name: "Normal",
                power: Some(40),
                category: Category::Physical,
            })
        );
        assert_eq!(
            table[2],
            Some(MoveInfo {
                name: "",
                type_name: "Grass",
                power: Some(45),
                category: Category::Physical,
            }),
            "a placeholder name is no name; the game's numbers are still its own"
        );
        assert_eq!(table[3].map(|m| (m.name, m.type_name)), Some(("Golpe Karate", "Fighting")));
        // a type id the games do not have: no card rather than a guessed type
        let unknown = [entry(30, 1, 40)];
        let slices: Vec<&[u8]> = unknown.iter().map(|e| e.as_slice()).collect();
        assert_eq!(merge(&names[..1], &slices, intern)[0], None);
    }

    #[test]
    fn a_move_the_game_datas_but_does_not_name_has_a_null_name() {
        // The contract's card of such a move: the numbers, no name.
        let names: Vec<String> = ["-----", "-----"].iter().map(|s| (*s).to_string()).collect();
        let e = [entry(0, 1, 40), entry(0, 1, 40)];
        let slices: Vec<&[u8]> = e.iter().map(|e| e.as_slice()).collect();
        let table = merge(&names, &slices, intern);
        let info = table[1].expect("the game datas the move");
        assert!(info.name.is_empty());
        assert_eq!(info.power, Some(40));
    }

    #[test]
    #[ignore = "reads the ROM named by RYU_ROM"]
    fn the_roms_own_move_table() {
        let rom = std::fs::read(std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read"))
            .expect("the ROM");
        let table = rom_table(&rom).expect("the move table");
        assert_eq!(table.len(), 920, "Boundless Black 2's move data");
        let m = table[33].expect("Tackle");
        assert_eq!(m.name, "Placaje");
        assert_eq!((m.type_name, m.power, m.category), ("Normal", Some(40), Category::Physical));
        let m = table[22].expect("Vine Whip");
        assert_eq!(
            (m.name, m.type_name, m.power),
            ("Látigo Cepa", "Grass", Some(45)),
            "the hack's own power, not the Gen 5 one"
        );
        let m = table[45].expect("Growl");
        assert_eq!((m.category, m.power), (Category::Status, None));
        let m = table[919].expect("the hack's last move");
        assert_eq!(
            (m.name, m.type_name, m.power, m.category),
            ("Cadena Virul.", "Poison", Some(100), Category::Special)
        );
        // The hack's own moves (743–919) have real data, not four nulls: 52 of its numbers carry one
        // (the rest are the game's unused slots – all zero, PP included).
        let known = (743..=919).filter(|id| table[*id].is_some()).count();
        assert_eq!(known, 52, "the hack's own moves with data");
        let m = table[800].expect("a hack move");
        assert_eq!((m.name, m.type_name, m.power), ("Rayo Meteórico", "Rock", Some(120)));
        assert_eq!(table[0], None, "no move 0");
    }

    #[test]
    #[ignore = "reads RYU_ROM and the souldew oracle in RYU_S4_ORACLE"]
    fn boundless_moves_match_the_roms_banks() {
        let rom = std::fs::read(std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read"))
            .expect("the ROM");
        let path = std::env::var("RYU_S4_ORACLE").expect("RYU_S4_ORACLE: the JSON s4-oracle.mjs wrote");
        let oracle: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("the oracle")).expect("JSON");
        let names: Vec<String> = oracle["moveNames"]
            .as_array()
            .expect("moveNames")
            .iter()
            .map(|n| n.as_str().unwrap_or_default().to_string())
            .collect();
        let data = oracle["moveData"].as_array().expect("moveData");
        let table = rom_table(&rom).expect("the ROM's move table");
        assert_eq!(table.len(), names.len(), "the table covers every move number");

        let mut compared = 0usize;
        let mut differ: Vec<String> = Vec::new();
        for id in 0..names.len() {
            let want_name = if names::is_placeholder(&names[id]) { "" } else { names[id].as_str() };
            let entry = data.get(id).and_then(Value::as_array);
            let want = entry.and_then(|e| {
                let type_id = e.first()?.as_u64()?;
                let class = e.get(1)?.as_u64()?;
                let power = e.get(2)?.as_u64()?;
                let pp = e.get(3)?.as_u64()?;
                if type_id == 0 && class == 0 && power == 0 && pp == 0 {
                    return Some(None);
                }
                let category = match class {
                    0 => Category::Status,
                    1 => Category::Physical,
                    _ => Category::Special,
                };
                Some(Some((type_id, (power > 0).then_some(power), category)))
            });
            let Some(want) = want else { continue };
            compared += 1;
            match (table[id], want) {
                (None, None) => {}
                (Some(info), Some((type_id, power, category))) => {
                    let want_type = crate::types::TYPES5[type_id as usize];
                    if info.name != want_name
                        || info.type_name != want_type
                        || usize::from(info.power.unwrap_or(0)) != power.unwrap_or(0) as usize
                        || info.category != category
                    {
                        differ.push(format!("move {id}: ryu {info:?}, souldew {want_name}/{want_type}/{power:?}/{category:?}"));
                    }
                }
                (got, want) => differ.push(format!("move {id}: ryu {got:?}, souldew {want:?}")),
            }
        }
        assert_eq!(compared, 920, "every move number compared");
        println!("compared {compared} moves: {} differences", differ.len());
        assert!(differ.is_empty(), "{} differences:\n{}", differ.len(), differ.join("\n"));
    }
}
