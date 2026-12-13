//! Type effectiveness for a Gen 5 game, ported from souldew's `shared/typechart.mjs`.
//!
//! Types are named in English and capitalised, as the relay carries them ("Grass", "Poison"); they
//! are matched in any case. The chart is the two tables the JS keeps apart and picks from:
//!
//! - [`single`] with `fairy: false` is the built-in Gen 5 chart: no Fairy type, and Steel still
//!   resists Ghost and Dark.
//! - [`single`] with `fairy: true` is that chart with Fairy on top (`withFairy`): Fairy's six
//!   matchups, what it takes, Dragon doing nothing to it, and Steel taking Ghost and Dark normally.
//!   Boundless Black 2's own chart, read out of its ROM, is exactly this one – all 324 cells of its
//!   18×18 matrix agree (`chart_matches_the_roms_own_chart`, `#[ignore]`, needs `RYU_ROM`).
//!
//! A type the chart does not know – a ROM hack's own type name, `"???"` – is **unknown**, `None`,
//! never a guessed ×1: the page prints "?" instead of a made-up number.
//!
//! What is not read: a hack that *changed* matchups keeps its own chart in its ROM (souldew reads it
//! out of the ARM9 binary or a battle overlay). ryu uses these two tables, and reports the ROM's
//! Fairy type ([`crate::types::SpeciesTypes::has_fairy`]) to choose between them.

/// The attacking types, in the order a dex lists them (souldew's `TYPES`, plus `fairy`).
pub const TYPES: [&str; 18] = [
    "normal", "fighting", "flying", "poison", "ground", "rock", "bug", "ghost", "steel", "fire",
    "water", "grass", "electric", "psychic", "ice", "dragon", "dark", "fairy",
];

// attacker → defender → multiplier, only what isn't ×1 (`shared/typechart.mjs`'s `CHART`, Fairy
// rows included: the Gen 6 chart, which `fairy: false` turns back into Gen 5's).
const CHART: &[(&str, &[(&str, f64)])] = &[
    ("normal", &[("rock", 0.5), ("ghost", 0.0), ("steel", 0.5)]),
    (
        "fighting",
        &[
            ("normal", 2.0),
            ("flying", 0.5),
            ("poison", 0.5),
            ("rock", 2.0),
            ("bug", 0.5),
            ("ghost", 0.0),
            ("steel", 2.0),
            ("psychic", 0.5),
            ("ice", 2.0),
            ("dark", 2.0),
            ("fairy", 0.5),
        ],
    ),
    (
        "flying",
        &[
            ("fighting", 2.0),
            ("rock", 0.5),
            ("bug", 2.0),
            ("steel", 0.5),
            ("grass", 2.0),
            ("electric", 0.5),
        ],
    ),
    (
        "poison",
        &[
            ("poison", 0.5),
            ("ground", 0.5),
            ("rock", 0.5),
            ("ghost", 0.5),
            ("steel", 0.0),
            ("grass", 2.0),
            ("fairy", 2.0),
        ],
    ),
    (
        "ground",
        &[
            ("flying", 0.0),
            ("poison", 2.0),
            ("rock", 2.0),
            ("bug", 0.5),
            ("steel", 2.0),
            ("fire", 2.0),
            ("grass", 0.5),
            ("electric", 2.0),
        ],
    ),
    (
        "rock",
        &[
            ("fighting", 0.5),
            ("flying", 2.0),
            ("ground", 0.5),
            ("bug", 2.0),
            ("steel", 0.5),
            ("fire", 2.0),
            ("ice", 2.0),
        ],
    ),
    (
        "bug",
        &[
            ("fighting", 0.5),
            ("flying", 0.5),
            ("poison", 0.5),
            ("ghost", 0.5),
            ("steel", 0.5),
            ("fire", 0.5),
            ("grass", 2.0),
            ("psychic", 2.0),
            ("dark", 2.0),
            ("fairy", 0.5),
        ],
    ),
    (
        "ghost",
        &[("normal", 0.0), ("ghost", 2.0), ("psychic", 2.0), ("dark", 0.5)],
    ),
    (
        "steel",
        &[
            ("rock", 2.0),
            ("steel", 0.5),
            ("fire", 0.5),
            ("water", 0.5),
            ("electric", 0.5),
            ("ice", 2.0),
            ("fairy", 2.0),
        ],
    ),
    (
        "fire",
        &[
            ("rock", 0.5),
            ("bug", 2.0),
            ("steel", 2.0),
            ("fire", 0.5),
            ("water", 0.5),
            ("grass", 2.0),
            ("ice", 2.0),
            ("dragon", 0.5),
        ],
    ),
    (
        "water",
        &[
            ("ground", 2.0),
            ("rock", 2.0),
            ("fire", 2.0),
            ("water", 0.5),
            ("grass", 0.5),
            ("dragon", 0.5),
        ],
    ),
    (
        "grass",
        &[
            ("flying", 0.5),
            ("poison", 0.5),
            ("ground", 2.0),
            ("rock", 2.0),
            ("bug", 0.5),
            ("steel", 0.5),
            ("fire", 0.5),
            ("water", 2.0),
            ("grass", 0.5),
            ("dragon", 0.5),
        ],
    ),
    (
        "electric",
        &[
            ("flying", 2.0),
            ("ground", 0.0),
            ("water", 2.0),
            ("grass", 0.5),
            ("electric", 0.5),
            ("dragon", 0.5),
        ],
    ),
    (
        "psychic",
        &[("fighting", 2.0), ("poison", 2.0), ("steel", 0.5), ("psychic", 0.5), ("dark", 0.0)],
    ),
    (
        "ice",
        &[
            ("flying", 2.0),
            ("ground", 2.0),
            ("steel", 0.5),
            ("fire", 0.5),
            ("water", 0.5),
            ("grass", 2.0),
            ("ice", 0.5),
            ("dragon", 2.0),
        ],
    ),
    ("dragon", &[("steel", 0.5), ("dragon", 2.0), ("fairy", 0.0)]),
    (
        "dark",
        &[
            ("fighting", 0.5),
            ("ghost", 2.0),
            ("psychic", 2.0),
            ("dark", 0.5),
            ("fairy", 0.5),
        ],
    ),
    (
        "fairy",
        &[
            ("fighting", 2.0),
            ("poison", 0.5),
            ("steel", 0.5),
            ("fire", 0.5),
            ("dragon", 2.0),
            ("dark", 2.0),
        ],
    ),
];

/// The attacking types of a game: 18 with the Fairy type, 17 without (souldew's `typesOfGen`).
#[must_use]
pub fn types(fairy: bool) -> &'static [&'static str] {
    if fairy { &TYPES } else { &TYPES[..17] }
}

/// The key of a type name in any case, or `None` for a type the chart does not know.
fn key(name: &str) -> Option<&'static str> {
    let name = name.trim();
    TYPES.into_iter().find(|t| t.eq_ignore_ascii_case(name))
}

/// One attacking type against one defending type: ×0, ×0.5, ×1 or ×2. `None` when either name is
/// no type, or when the game has no Fairy type and one side is Fairy.
#[must_use]
pub fn single(attacker: &str, defender: &str, fairy: bool) -> Option<f64> {
    let atk = key(attacker)?;
    let def = key(defender)?;
    if !fairy && (atk == "fairy" || def == "fairy") {
        return None;
    }
    // Steel stops resisting Ghost and Dark in a game with Fairy (`withFairy`).
    if !fairy && def == "steel" && (atk == "ghost" || atk == "dark") {
        return Some(0.5);
    }
    let row = CHART.iter().find(|(a, _)| *a == atk)?.1;
    Some(row.iter().find(|(d, _)| *d == def).map_or(1.0, |(_, m)| *m))
}

/// One attacking type against a defender's one or two types: 0, 0.25, 0.5, 1, 2 or 4 (souldew's
/// `effectiveness`). A repeated type counts once; an empty list is ×1; an unknown type is `None`.
#[must_use]
pub fn effectiveness(attacker: &str, defenders: &[&str], fairy: bool) -> Option<f64> {
    let mut seen: Vec<&'static str> = Vec::with_capacity(defenders.len());
    let mut out = 1.0;
    for defender in defenders.iter().filter(|d| !d.is_empty()) {
        let def = key(defender)?;
        if seen.contains(&def) {
            continue;
        }
        seen.push(def);
        out *= single(attacker, def, fairy)?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_attacking_type_against_one_defending_type() {
        assert_eq!(single("Fire", "Grass", true), Some(2.0));
        assert_eq!(single("Electric", "Ground", true), Some(0.0), "immune");
        assert_eq!(single("Ghost", "Normal", true), Some(0.0));
        assert_eq!(single("Normal", "Rock", true), Some(0.5));
        assert_eq!(single("Water", "Water", true), Some(0.5));
        assert_eq!(single("Bug", "Dark", true), Some(2.0));
        assert_eq!(single("Normal", "Normal", true), Some(1.0), "a matchup not in the table");
        assert_eq!(single("FightING", "normal", true), Some(2.0), "any case, as the page sends it");
    }

    #[test]
    fn fairy_is_gen_6_where_the_game_has_the_type() {
        assert_eq!(single("Fairy", "Dragon", true), Some(2.0));
        assert_eq!(single("Dragon", "Fairy", true), Some(0.0));
        assert_eq!(single("Fighting", "Fairy", true), Some(0.5));
        assert_eq!(single("Poison", "Fairy", true), Some(2.0));
        assert_eq!(single("Fairy", "Steel", true), Some(0.5));
        assert_eq!(single("Bug", "Fairy", true), Some(0.5));
        assert_eq!(single("Fire", "Fairy", true), Some(1.0), "neutral, and so not in the table");
        // (with the type, Steel takes Ghost and Dark normally, as souldew's withFairy does)
        assert_eq!(single("Ghost", "Steel", true), Some(1.0));
        assert_eq!(single("Dark", "Steel", true), Some(1.0));
    }

    #[test]
    fn a_game_without_fairy_has_no_fairy_and_gen_5_steel() {
        assert_eq!(single("Fairy", "Dragon", false), None, "no type to be effective with");
        assert_eq!(single("Dragon", "Fairy", false), None);
        assert_eq!(single("Bug", "Fairy", false), None);
        assert_eq!(single("Ghost", "Steel", false), Some(0.5), "Gen 5's Steel resists Ghost");
        assert_eq!(single("Dark", "Steel", false), Some(0.5));
        assert_eq!(single("Water", "Fire", false), Some(2.0));
        assert_eq!(single("Fighting", "Normal", false), Some(2.0));
    }

    #[test]
    fn a_type_the_chart_does_not_know_is_unknown_not_neutral() {
        assert_eq!(single("Monke", "Normal", true), None);
        assert_eq!(single("Normal", "???", true), None);
        assert_eq!(single("", "Normal", true), None);
        assert_eq!(effectiveness("Fire", &["Monke"], true), None);
    }

    #[test]
    fn a_defender_with_two_types_multiplies_and_a_repeated_one_counts_once() {
        assert_eq!(effectiveness("Fighting", &["Normal", "Rock"], true), Some(4.0));
        assert_eq!(effectiveness("Electric", &["Water", "Ground"], true), Some(0.0));
        assert_eq!(effectiveness("Fire", &["Grass", "Steel"], true), Some(4.0));
        assert_eq!(effectiveness("Grass", &["Grass", "Grass"], true), Some(0.5), "deduplicated");
        assert_eq!(effectiveness("Fire", &[], true), Some(1.0), "nothing to be effective against");
        assert_eq!(effectiveness("FightING", &["normal", "rock"], true), Some(4.0));
    }

    #[test]
    fn the_two_type_lists_are_the_same_eighteen() {
        assert_eq!(types(true).len(), 18);
        assert_eq!(types(false).len(), 17);
        assert!(!types(false).contains(&"fairy"));
        for (i, key) in types(true).iter().enumerate() {
            assert_eq!(*key, crate::types::TYPES5[i].to_ascii_lowercase(), "type {i}");
        }
    }

    /// The ROM's own chart, as souldew reads it (`romTypes().chart` on Boundless Black 2, all 324
    /// cells of its 18×18 matrix): `RYU_TYPE_ORACLE` names the JSON `types-oracle.mjs` wrote. The
    /// hack's chart is the Fairy one this module's `fairy: true` builds – every cell agrees.
    #[test]
    #[ignore = "reads the souldew chart oracle in RYU_TYPE_ORACLE"]
    fn the_chart_matches_the_roms_own_chart() {
        use serde_json::Value;

        let path = std::env::var("RYU_TYPE_ORACLE")
            .expect("RYU_TYPE_ORACLE: the JSON souldew's romTypes wrote");
        let oracle: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("the oracle"))
            .expect("the oracle's JSON");
        let chart = oracle["chart"].as_object().expect("a chart");
        let fairy = oracle["fairy"].as_bool().expect("fairy");
        let mut cells = 0usize;
        let mut differ: Vec<String> = Vec::new();
        for atk in types(fairy) {
            for def in types(fairy) {
                let want = chart
                    .get(*atk)
                    .and_then(|row| row.get(*def))
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0);
                let got = single(atk, def, fairy).expect("a known type pair");
                cells += 1;
                if got != want {
                    differ.push(format!("{atk} → {def}: ryu ×{got}, souldew ×{want}"));
                }
            }
        }
        println!("compared {cells} cells: {} differences", differ.len());
        assert_eq!(cells, 324, "18×18");
        assert!(differ.is_empty(), "{} differences:\n{}", differ.len(), differ.join("\n"));
    }
}
