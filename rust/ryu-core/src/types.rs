//! A Gen 5 game's species types and catch rates, read from its own personal data.
//!
//! Ported from souldew's `shared/live/romtypes.mjs` (`dsPersonal`, `byNational`, `catchRatesBy`, the
//! Gen 5 branch of `dsTypes`): the personal data lives in the NARC `a/0/1/6`, one entry per species
//! by the *game's* number, the two type ids at +6/+7 of an entry and the catch rate at +8
//! (PKHeX PersonalInfo5). A hack numbers its own Pokémon its own way, so the types are re-keyed
//! through the species table (`names::species_table`, souldew's `sp5`) to the National Dex numbers
//! the party and the battle readers report.
//!
//! The type ids are the game's: [`TYPES5`], in the games' order. A Gen 5 hack's Fairy type is id 17:
//! when some species really has it, the id keeps its name and [`SpeciesTypes::has_fairy`] says so (the
//! type chart needs it); when no species has it, a species that names it gets no types at all rather
//! than a guessed one. Boundless Black 2 does have it (checked on the real ROM, `#[ignore]`).
//!
//! What is deliberately not read:
//! - the *forms*' own entries (souldew's `personalForms`/`namedForms`: type ids in the entries after
//!   the species'): a regional form's types are its species' here. The contract has no form field,
//!   and the battle reader does not read the foe's form, so a Galarian or Paldean form would be the
//!   wrong types either way – an open issue, not a guess;
//! - the running game's own type chart (only its Fairy type, above).

use std::collections::HashMap;

use serde_json::Value;

use crate::names;

/// The archive Gen 5 keeps the personal data in (`a/0/1/6`).
const PERSONAL_NARC: &str = "a/0/1/6";
/// Gen 5 stores the National Dex numbers 1–649 in the Pokémon's data.
const RETAIL_MAX: usize = 649;
/// The number a Pokémon the National Dex does not name gets (souldew's `FAKEMON`).
pub const FAKEMON: u16 = 20000;
/// The types of a Gen 5 game, by the game's type id (souldew's `TYPES5`), Fairy last.
pub const TYPES5: [&str; 18] = [
    "Normal", "Fighting", "Flying", "Poison", "Ground", "Rock", "Bug", "Ghost", "Steel", "Fire",
    "Water", "Grass", "Electric", "Psychic", "Ice", "Dragon", "Dark", "Fairy",
];
/// The type id a Gen 5 hack's Fairy type sits at.
const FAIRY_ID: u8 = 17;

/// One game's species types and catch rates, by National Dex number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeciesTypes {
    /// The game's type ids → their names (`None` for an id the game has no name for).
    keys: Vec<Option<&'static str>>,
    species: HashMap<u16, Vec<&'static str>>,
    rates: Option<HashMap<u16, u8>>,
    fairy: bool,
}

impl SpeciesTypes {
    /// Read the types out of a Gen 5 ROM (`a/0/1/6`), re-keyed by `sp5` (`names::species_table`).
    pub fn from_rom(rom: &[u8], sp5: &Value) -> Result<Self, String> {
        let narc = names::nds_file(rom, PERSONAL_NARC)?
            .ok_or_else(|| format!("no {PERSONAL_NARC} in the ROM"))?;
        let parts = names::narc_files(narc)?;
        Self::from_parts(&parts, sp5)
    }

    /// [`SpeciesTypes::from_rom`] over the NARC's subfiles (`names::narc_files`), each one species'
    /// personal entry in the game's numbering.
    pub fn from_parts(parts: &[&[u8]], sp5: &Value) -> Result<Self, String> {
        // The entries the game's species table names, and never fewer than the retail 1–649
        // (souldew's `dsPersonal`: `max(649, min(species count, parts − 1))`).
        let max = sp5["max"].as_u64().unwrap_or(0) as usize;
        let count = RETAIL_MAX.max(max.min(parts.len().saturating_sub(1)));
        if parts.len() < count {
            return Err(format!(
                "personal data too short: {} entries, {count} needed",
                parts.len()
            ));
        }
        // Fairy: a Gen 5 hack's type 17 that some species really has (`keys[17]` keeps no name else).
        let fairy = (1..=count).any(|i| {
            parts
                .get(i)
                .filter(|e| e.len() > 8)
                .is_some_and(|e| e[6] == FAIRY_ID || e[7] == FAIRY_ID)
        });
        let keys: Vec<Option<&'static str>> = TYPES5
            .iter()
            .enumerate()
            .map(|(id, name)| {
                if id == usize::from(FAIRY_ID) && !fairy {
                    None
                } else {
                    Some(*name)
                }
            })
            .collect();
        // The types by National Dex number, the first entry that names a species keeping it
        // (souldew's `byNational`: a hack's own number is never a key here).
        let mut species: HashMap<u16, Vec<&'static str>> = HashMap::new();
        for i in 1..=count {
            let Some(e) = parts.get(i).filter(|e| e.len() > 8) else {
                continue;
            };
            let id = national(sp5, i);
            let Ok(id) = u16::try_from(id) else {
                continue;
            };
            if id == 0 || species.contains_key(&id) {
                continue;
            }
            let mut named: Vec<&'static str> = Vec::with_capacity(2);
            let mut known = true;
            for type_id in [e[6], e[7]] {
                match keys.get(usize::from(type_id)).copied().flatten() {
                    Some(name) => {
                        if name != "???" && !named.contains(&name) {
                            named.push(name);
                        }
                    }
                    None => {
                        known = false;
                        break;
                    }
                }
            }
            if known {
                species.insert(id, named);
            }
        }
        // The catch rates of those species; a rate outside 1–255 is no rate, and a table that is
        // mostly made of them is not this field at all (souldew's `catchRatesBy`).
        let mut rates: HashMap<u16, u8> = HashMap::new();
        let (mut seen, mut bad) = (0usize, 0usize);
        for i in 1..=count {
            let id = national(sp5, i);
            let Ok(id) = u16::try_from(id) else {
                continue;
            };
            if id == 0 || !species.contains_key(&id) || rates.contains_key(&id) {
                continue;
            }
            seen += 1;
            let rate = parts.get(i).filter(|e| e.len() > 8).map_or(0, |e| e[8]);
            if rate > 0 {
                rates.insert(id, rate);
            } else {
                bad += 1;
            }
        }
        let rates = (seen > 0 && bad * 100 <= seen * 5).then_some(rates);
        Ok(Self {
            keys,
            species,
            rates,
            fairy,
        })
    }

    /// The types of a National Dex number, in the game's order ("Grass", "Poison"); `None` when the
    /// game's data has none for it, or names a type the game cannot name.
    #[must_use]
    pub fn types(&self, national: u16) -> Option<&[&'static str]> {
        self.species.get(&national).map(Vec::as_slice)
    }

    /// The species' catch rate (1–255), or `None` when the table's rates did not look like ones.
    #[must_use]
    pub fn catch_rate(&self, national: u16) -> Option<u8> {
        self.rates.as_ref()?.get(&national).copied()
    }

    /// Does this game have the Fairy type (some species really has id 17)?
    #[must_use]
    pub fn has_fairy(&self) -> bool {
        self.fairy
    }

    /// The name of one of the game's type ids: `key(17)` is `"Fairy"` only where the game has the
    /// type, and an id past the table has no name.
    #[must_use]
    pub fn key(&self, type_id: u8) -> Option<&'static str> {
        self.keys.get(usize::from(type_id)).copied().flatten()
    }

    /// How many National Dex numbers got types.
    #[must_use]
    pub fn len(&self) -> usize {
        self.species.len()
    }

    /// Whether no species got types (a ROM whose personal data was not read).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.species.is_empty()
    }
}

/// The National Dex number of the game's species `i`, or 0 (souldew's `national`: retail numbers keep
/// their own, a hack's own are mapped by name, and a name no Pokémon has is `20000 + i`).
fn national(sp5: &Value, i: usize) -> u32 {
    if i <= RETAIL_MAX {
        return i as u32;
    }
    let mapped = sp5["map"]
        .as_array()
        .and_then(|m| m.get(i))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if mapped != 0 {
        return u32::try_from(mapped).unwrap_or(0);
    }
    let fake = sp5["fake"]
        .as_object()
        .is_some_and(|o| o.contains_key(&i.to_string()));
    if fake {
        return u32::from(FAKEMON) + i as u32;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One personal entry: the two type ids at +6/+7 and the catch rate at +8 (PKHeX PersonalInfo5).
    fn entry(t1: u8, t2: u8, rate: u8) -> Vec<u8> {
        let mut e = vec![0u8; 0x4c];
        e[6] = t1;
        e[7] = t2;
        e[8] = rate;
        e
    }

    /// A personal archive with `n` empty entries and `set` filled in by the game's number.
    fn archive(n: usize, set: &[(usize, Vec<u8>)]) -> Vec<Vec<u8>> {
        let mut parts = vec![Vec::new(); n];
        for (at, e) in set {
            parts[*at] = e.clone();
        }
        parts
    }

    fn read(parts: &[Vec<u8>], sp5: &Value) -> SpeciesTypes {
        let slices: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        SpeciesTypes::from_parts(&slices, sp5).expect("types")
    }

    #[test]
    fn types_and_catch_rates_by_national_dex_number() {
        let parts = archive(
            700,
            &[
                (1, entry(11, 3, 45)),  // Grass / Poison
                (2, entry(11, 11, 45)), // one type, said twice
                (3, entry(0, 0, 255)),  // Normal / Normal: a real entry
                (649, entry(16, 16, 3)),
            ],
        );
        let t = read(&parts, &Value::Null);
        assert_eq!(t.types(1), Some(&["Grass", "Poison"][..]));
        assert_eq!(t.types(2), Some(&["Grass"][..]), "deduplicated");
        assert_eq!(t.types(3), Some(&["Normal"][..]), "one type, said twice");
        assert_eq!(t.types(649), Some(&["Dark"][..]));
        assert_eq!(t.catch_rate(1), Some(45));
        assert_eq!(t.catch_rate(3), Some(255));
        assert_eq!(t.catch_rate(649), Some(3));
        assert_eq!(t.types(650), None, "past the table");
        assert_eq!(t.len(), 4);
        assert!(!t.has_fairy());
    }

    #[test]
    fn an_unknown_type_id_gives_no_types_rather_than_a_guessed_one() {
        let parts = archive(700, &[(1, entry(20, 3, 45)), (2, entry(11, 3, 45))]);
        let t = read(&parts, &Value::Null);
        assert_eq!(t.types(1), None, "type id 20 has no name: the species is left out");
        assert_eq!(t.types(2), Some(&["Grass", "Poison"][..]));
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn fairy_is_the_games_twelfth_type_only_where_a_species_has_it() {
        let without = read(&archive(700, &[(1, entry(11, 3, 45))]), &Value::Null);
        assert!(!without.has_fairy());
        assert_eq!(without.key(17), None, "no species has it: the type has no name");
        assert_eq!(without.key(11), Some("Grass"));
        assert_eq!(without.key(18), None, "past the table");
        let with = read(
            &archive(700, &[(1, entry(11, 3, 45)), (2, entry(17, 17, 45))]),
            &Value::Null,
        );
        assert!(with.has_fairy());
        assert_eq!(with.types(2), Some(&["Fairy"][..]));
        assert_eq!(with.key(17), Some("Fairy"));
    }

    #[test]
    fn a_hacks_own_number_is_reported_as_its_national_number() {
        // the game's 887 is the National Dex's 906; 909 has a name no Pokémon has (a fakémon)
        let mut map = vec![json!(0); 950];
        map[887] = json!(906);
        let sp5 = json!({ "map": map, "max": 949, "fake": { "909": "Zorblax" } });
        let parts = archive(950, &[(887, entry(11, 11, 45)), (909, entry(6, 8, 45))]);
        let t = read(&parts, &sp5);
        assert_eq!(t.types(906), Some(&["Grass"][..]));
        assert_eq!(t.types(887), None, "never under the hack's own number");
        assert_eq!(t.types(FAKEMON + 909), Some(&["Bug", "Steel"][..]));
        assert_eq!(t.catch_rate(906), Some(45));
        // a number the table maps nowhere is left out entirely
        let parts = archive(950, &[(888, entry(11, 11, 45))]);
        assert_eq!(read(&parts, &sp5).types(888), None);
    }

    #[test]
    fn a_rate_table_that_is_mostly_no_rate_is_no_rate_table() {
        // 10 species with types, 1 of them at rate 0: 10 % not a rate, so no rates at all
        let mut set = vec![(1, entry(11, 11, 45))];
        set.push((2, entry(11, 11, 0)));
        for i in 3..10 {
            set.push((i, entry(11, 11, 45)));
        }
        assert_eq!(read(&archive(700, &set), &Value::Null).catch_rate(1), None);
        // 40 species with types, 1 of them at rate 0: 2.5 %, so the others keep theirs
        let mut set = vec![(1, entry(11, 11, 0))];
        for i in 2..40 {
            set.push((i, entry(11, 11, 45)));
        }
        let t = read(&archive(700, &set), &Value::Null);
        assert_eq!(t.catch_rate(1), None, "the one without a rate");
        assert_eq!(t.catch_rate(2), Some(45));
        assert_eq!(t.len(), 39);
    }

    #[test]
    fn a_short_archive_is_an_error_not_a_smaller_table() {
        let parts = archive(100, &[(1, entry(11, 3, 45))]);
        let slices: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        assert!(SpeciesTypes::from_parts(&slices, &Value::Null).is_err());
    }

    /// The ROM named by `RYU_ROM` and its species table, read only when a test needs them.
    fn rom_and_species() -> (Vec<u8>, Value) {
        let path = std::path::PathBuf::from(
            std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read"),
        );
        let sp5 = crate::names::species_table(&path).expect("the ROM's species table");
        let rom = std::fs::read(&path).expect("the ROM");
        (rom, sp5)
    }

    /// Boundless Black 2, read from the real ROM: the types souldew reports for the same numbers
    /// (`gen5Species` + `romTypes` with the species map, on the same file).
    #[test]
    #[ignore = "reads the ROM named by RYU_ROM"]
    fn boundless_types_come_from_the_roms_personal_data() {
        let (rom, sp5) = rom_and_species();
        let t = SpeciesTypes::from_rom(&rom, &sp5).expect("the personal data");
        assert_eq!(t.types(1), Some(&["Grass", "Poison"][..]), "Bulbasaur");
        assert_eq!(t.types(4), Some(&["Fire"][..]));
        assert_eq!(t.types(661), Some(&["Normal", "Flying"][..]), "Fletchling");
        assert_eq!(t.types(824), Some(&["Bug"][..]), "Blipbug");
        assert_eq!(t.catch_rate(1), Some(45));
        assert_eq!(t.catch_rate(661), Some(255));
        assert!(t.has_fairy(), "type 17 is a real type in this hack");
        assert_eq!(t.key(17), Some("Fairy"));
        assert_eq!(t.len(), 1062, "the species the hack's personal data types");
    }

    /// The whole table against souldew's: `RYU_TYPE_ORACLE` names the JSON `types-oracle.mjs` wrote
    /// (`romTypes` on the same ROM). Every species' types and catch rate, both ways, and the Fairy
    /// verdict.
    #[test]
    #[ignore = "reads RYU_ROM and the souldew oracle in RYU_TYPE_ORACLE"]
    fn boundless_types_and_rates_match_souldew() {
        let (rom, sp5) = rom_and_species();
        let path = std::env::var("RYU_TYPE_ORACLE")
            .expect("RYU_TYPE_ORACLE: the JSON souldew's romTypes wrote");
        let oracle: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("the oracle"))
            .expect("the oracle's JSON");
        let t = SpeciesTypes::from_rom(&rom, &sp5).expect("the personal data");
        assert_eq!(t.has_fairy(), oracle["fairy"].as_bool().expect("fairy"));

        let mut compared = 0usize;
        let mut differ: Vec<String> = Vec::new();
        for (key, want) in oracle["species"].as_object().expect("species") {
            let Ok(id) = key.parse::<u16>() else { continue };
            let want: Vec<String> = want
                .as_array()
                .expect("a type list")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_ascii_lowercase)
                .collect();
            let got: Vec<String> = t
                .types(id)
                .unwrap_or_default()
                .iter()
                .map(|name| name.to_ascii_lowercase())
                .collect();
            compared += 1;
            if got != want {
                differ.push(format!("types {id}: ryu {got:?}, souldew {want:?}"));
            }
        }
        // (the other way: a number ryu types and souldew does not)
        for id in 1..=22000u16 {
            if t.types(id).is_some() && oracle["species"].get(id.to_string()).is_none() {
                differ.push(format!("types {id}: ryu has them, souldew does not"));
            }
        }

        let mut rates = 0usize;
        for (key, want) in oracle["catchRates"].as_object().expect("catchRates") {
            let Ok(id) = key.parse::<u16>() else { continue };
            let want = want.as_u64().expect("a rate") as u8;
            let got = t.catch_rate(id);
            rates += 1;
            if got != Some(want) {
                differ.push(format!("rate {id}: ryu {got:?}, souldew {want}"));
            }
        }
        for id in 1..=22000u16 {
            if t.catch_rate(id).is_some() && oracle["catchRates"].get(id.to_string()).is_none() {
                differ.push(format!("rate {id}: ryu has one, souldew does not"));
            }
        }
        println!(
            "compared {compared} species' types, {rates} catch rates, fairy {}: {} differences",
            t.has_fairy(),
            differ.len()
        );
        assert!(differ.is_empty(), "{} differences:\n{}", differ.len(), differ.join("\n"));
    }
}
