//! A move by its number: name, type, power and damage class, as a Gen 5 game has them.
//!
//! The data is embedded, generated from souldew's own table (`shared/data/moves.json` and
//! `shared/data/pokeapi.json`, both built from PokéAPI) by `data/gen-moves.mjs` into `data/moves.txt`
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
#[must_use]
pub fn info(id: u16) -> Option<MoveInfo> {
    table().get(usize::from(id)).copied().flatten()
}

/// The move's English name, or `None` when unknown.
#[must_use]
pub fn name(id: u16) -> Option<&'static str> {
    info(id).map(|m| m.name)
}

/// One `moves[]` entry of the contract, by the number a party or battle read gives: `{ name, type,
/// power, category }`, every field null when the data does not name the move.
#[must_use]
pub fn json(id: u16) -> Value {
    match info(id) {
        Some(m) => json!({
            "name": m.name,
            "type": m.type_name,
            "power": m.power,
            "category": m.category.label(),
        }),
        None => json!({ "name": Value::Null, "type": Value::Null, "power": Value::Null,
                        "category": Value::Null }),
    }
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
}
