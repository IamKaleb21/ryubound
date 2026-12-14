//! Species name lookup for the team the RAM reader returns.
//!
//! With a hack's species table (`sp5`), the reader reports National Dex numbers, and the hack's own
//! Pokémon (past the table's `max`) as `20000 + game number` (souldew's `FAKEMON`). The names come
//! from the ROM indexed by game number, so this inverts the table once.

use std::collections::HashMap;

use serde_json::Value;

/// souldew's offset for a hack's own species (`FAKEMON` in `ryu-core`'s `port/party5.rs`).
pub const FAKEMON: u32 = 20000;

/// Reported species number → name, from the `sp5` table and the ROM's names by game number.
pub fn by_species(table: &Value, names: &[String]) -> HashMap<u32, String> {
    let named = |n: usize| names.get(n).filter(|s| !s.is_empty()).cloned();
    let mut out = HashMap::new();
    let Some(map) = table["map"].as_array() else {
        // A retail game: the reported number is the game number.
        for n in 1..names.len() {
            if let Some(name) = named(n) {
                out.insert(n as u32, name);
            }
        }
        return out;
    };
    for (n, national) in map.iter().enumerate() {
        let Some(national) = national.as_u64().filter(|v| *v > 0) else {
            continue;
        };
        if let Some(name) = named(n) {
            out.entry(national as u32).or_insert(name);
        }
    }
    if let Some(fake) = table["fake"].as_object() {
        for key in fake.keys() {
            if let Some((n, name)) = key.parse::<usize>().ok().and_then(|n| Some((n, named(n)?))) {
                out.insert(FAKEMON + n as u32, name);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names() -> Vec<String> {
        [
            "",
            "Bulbasaur",
            "Ivysaur",
            "Fletchling",
            "Blipbug",
            "Fakemon",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn maps_national_numbers_and_the_hack_own() {
        let table = json!({ "map": [null, 1, 2, 661, 824], "fake": { "5": 1 }, "max": 4 });
        let got = by_species(&table, &names());
        assert_eq!(got.get(&1).map(String::as_str), Some("Bulbasaur"));
        assert_eq!(got.get(&661).map(String::as_str), Some("Fletchling"));
        assert_eq!(got.get(&824).map(String::as_str), Some("Blipbug"));
        assert_eq!(got.get(&(FAKEMON + 5)).map(String::as_str), Some("Fakemon"));
        assert_eq!(got.get(&0), None, "null and 0 have no name");
    }

    #[test]
    fn the_first_game_number_wins_for_a_national_number() {
        let table = json!({ "map": [null, 1, 1], "max": 2 });
        assert_eq!(
            by_species(&table, &names()).get(&1).map(String::as_str),
            Some("Bulbasaur")
        );
    }

    #[test]
    fn no_table_means_names_by_game_number() {
        let got = by_species(&Value::Null, &names());
        assert_eq!(got.get(&2).map(String::as_str), Some("Ivysaur"));
        assert_eq!(got.get(&0), None);
    }
}
