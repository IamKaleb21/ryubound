//! Reading this player's state out of the core and the ROM, for the relay and the page.
//!
//! The team comes from the party block the save pointer points at (through [`ryu_core::party`]),
//! the zone and badges from the game's progress flags, the place name from the ROM's own zone table
//! and the in-battle flag from the code the ROM's overlays locate. Species names and held items come
//! from the ROM's text archives, so a hack reads with its own names.
//!
//! The reading is stateful ([`PartyTracker`] keeps the clone and faint state between reads), which
//! is why it lives behind [`Reporter`] instead of being a pure function, and why both front ends
//! share it: the window's own loop and ryu-desktop's emulator thread read the game exactly the same.

use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use retro_rs::Emulator;
use serde_json::{Value, json};

use crate::net;
use crate::{checked_zone, ram, ram_view, species, team_summary};

/// Reads this player's state every `every` frames, prints it, and hands it to whoever asks.
pub struct Reporter {
    /// Emulated frames between two reads (~2 s at the core's rate).
    every: u64,
    layout: ram::PartyLayout,
    tracker: ryu_core::party::PartyTracker,
    /// Reported species number → name.
    names: HashMap<u32, String>,
    places: Option<ryu_core::places::Places>,
    /// Where the game keeps its in-battle flag, found in the ROM's overlays.
    battle: Option<ryu_core::battle::BattleFlag>,
    game_code: Vec<u8>,
    /// The ROM's species types and catch rates: the foes' types and the wild catch chance.
    types: Option<ryu_core::types::SpeciesTypes>,
    /// The battle reader; it remembers what earlier polls saw (copies, orders, structs).
    fight: ryu_core::fight::FightReader,
    /// The last poll saw a battle: the first one that does not retires its copies.
    in_battle: bool,
    /// Print the raw party slots in hex on every read.
    hex: bool,
    /// The team last shown: a torn read (or one new clone waiting a read) keeps it, as souldew does.
    team: Option<Vec<ryu_core::party::Mon>>,
}

impl Reporter {
    /// Read the ROM once for everything a state needs, and print what was found.
    ///
    /// `fps` sets how often the game is read: about every two seconds of emulated frames.
    pub fn new(rom: &Path, fps: f64, hex: bool) -> Result<Reporter, String> {
        let code = game_code(rom)?;
        // The hack's species table and names, read from the ROM; without them only retail numbers
        // (1..=649) read as a team.
        let (table, names) = match (
            ryu_core::names::species_table(rom),
            ryu_core::names::species_names_from_file(rom),
        ) {
            (Ok(table), Ok(names)) => {
                eprintln!("species: {} names from the ROM", names.len());
                (Some(table), names)
            }
            (Err(err), _) | (_, Err(err)) => {
                eprintln!("species: cannot read the ROM's species ({err}); retail numbers only");
                (None, Vec::new())
            }
        };
        let names = species::by_species(table.as_ref().unwrap_or(&serde_json::Value::Null), &names);
        // The species types and catch rates the foes need, out of the ROM's own personal data.
        let types = table
            .as_ref()
            .and_then(|table| match species_types(rom, table) {
                Ok(types) => {
                    eprintln!(
                        "types: {} species from the ROM's personal data{}",
                        types.len(),
                        if types.has_fairy() { " (Fairy)" } else { "" }
                    );
                    Some(types)
                }
                Err(err) => {
                    eprintln!(
                        "types: cannot read the ROM's personal data ({err}); foes have no types"
                    );
                    None
                }
            });
        // Zone ids → the names the town signs show; also what tells a real zone from boot-time noise.
        let places = match ryu_core::places::Places::from_file(rom) {
            Ok(places) => {
                eprintln!("places: {} zones from the ROM", places.zones());
                Some(places)
            }
            Err(err) => {
                eprintln!("places: cannot read the ROM's zones ({err}); zone ids only");
                None
            }
        };
        let reporter = Reporter {
            every: ((fps * 2.0).round() as u64).max(1),
            layout: ram::layout_for_game_code(&code),
            tracker: ryu_core::party::PartyTracker::new(table.clone()).with_types(types.clone()),
            names,
            places,
            battle: battle_flag(rom),
            game_code: code,
            types,
            // The battle reader needs the hack's species table to tell its numbers from a copy's.
            fight: ryu_core::fight::FightReader::new(table),
            in_battle: false,
            hex,
            team: None,
        };
        eprintln!(
            "game code {:?}: party at ptr + 0x{:X}",
            String::from_utf8_lossy(&reporter.game_code),
            reporter.layout.slots_offset
        );
        Ok(reporter)
    }

    /// Emulated frames between two reads.
    #[must_use]
    pub fn every(&self) -> u64 {
        self.every
    }

    /// Read the game when this frame is due and return the state; `None` when it is not due or when
    /// no team has been read yet.
    ///
    /// The state borrows the place name from the ROM's table, so it is meant to be serialized (or
    /// sent) right away.
    pub fn poll<'a>(&'a mut self, emu: &Emulator, frame: u64) -> Option<net::State<'a>> {
        if !self.due(frame) {
            return None;
        }
        self.read(ram_view(emu), frame)
    }

    /// Whether `frame` is one this reporter reads on.
    #[must_use]
    pub fn due(&self, frame: u64) -> bool {
        frame.is_multiple_of(self.every)
    }

    /// A copy of DS main RAM (4 MB from 0x02000000) for `poll_ram`: a plain memory copy, cheap
    /// enough for the emulator thread, so the slow reading (the battle heap) can run elsewhere.
    #[must_use]
    pub fn snapshot(emu: &Emulator) -> Vec<u8> {
        let view = ram_view(emu);
        let len = view
            .data
            .len()
            .min((ram::DS_RAM_END - ram::DS_RAM_START) as usize);
        view.data[..len].to_vec()
    }

    /// `poll` on a RAM copy taken with `snapshot` at `frame` (the caller decides when it is due).
    pub fn poll_ram<'a>(&'a mut self, ram_copy: &[u8], frame: u64) -> Option<net::State<'a>> {
        self.read(
            ram::RamView::new(ram_copy, ram::RamSource::MemoryMap),
            frame,
        )
    }

    fn read<'a>(&'a mut self, view: ram::RamView<'_>, frame: u64) -> Option<net::State<'a>> {
        if self.hex {
            for line in ram::render_dump(&view, self.layout, &format!("[ram f{frame}]")) {
                println!("{line}");
            }
        }
        let core = view
            .party_ptr()
            .and_then(|ptr| ryu_core::party::core_window(view.data, ptr, self.layout.slots_offset));
        match core {
            Some(core) => match self.tracker.update(core) {
                Ok(Some(team)) => self.team = Some(team),
                Ok(None) => {}
                Err(err) => eprintln!("[team f{frame}] cannot read the team: {err}"),
            },
            None => println!("[team f{frame}] party pointer not readable"),
        }
        let Some(team) = self.team.as_ref() else {
            println!("[team f{frame}] no team");
            return None;
        };
        let badges = ryu_core::progress::badges(view.data, &self.game_code);
        let battle = self
            .battle
            .as_ref()
            .and_then(|flag| ryu_core::battle::in_battle(view.data, flag));
        let (zone, place) = checked_zone(
            ryu_core::progress::zone(view.data, &self.game_code),
            self.places.as_ref(),
        );
        println!(
            "[team f{frame}] zone {} badges {}{} | {}",
            zone.map_or("?".into(), |z| match place {
                Some(p) => format!("{z} ({p})"),
                None => z.to_string(),
            }),
            badges.map_or("?".into(), |b| b.to_string()),
            if battle == Some(true) {
                " [battle]"
            } else {
                ""
            },
            team_summary(team)
        );
        let mut party = ryu_core::party::party_json(team);
        for (member, mon) in party.as_array_mut().into_iter().flatten().zip(team) {
            // The page shows the species name; a number the ROM's table does not name stays null.
            member["name"] = self
                .names
                .get(&u32::from(mon.species))
                .map_or(serde_json::Value::Null, |name| {
                    serde_json::Value::from(name.as_str())
                });
        }
        let cap = cap_json(&self.game_code, badges);
        // The battle on screen, read at most once a poll and only while the game says there is one:
        // the reader hex-encodes the battle heap (~2 MB), so it is the one expensive read here.
        let fight = if battle == Some(true) {
            let started = Instant::now();
            let read = self.fight.update(view.data, team);
            let spent = started.elapsed();
            let fight = fight_json(read.as_ref(), self.types.as_ref(), &self.names);
            println!(
                "[fight f{frame}] {fight} in {:.1} ms",
                spent.as_secs_f64() * 1000.0
            );
            fight
        } else {
            if self.in_battle {
                // The battle ended: remember what its copies hold now, so a freed block of it cannot
                // pass for the next battle's opponent (souldew's `retireCopies`).
                self.fight.retire(view.data);
                eprintln!("[fight f{frame}] battle ended; its copies retired");
            }
            Value::Null
        };
        self.in_battle = battle == Some(true);
        Some(net::State {
            party,
            zone,
            place,
            badges,
            battle,
            cap,
            fight,
        })
    }
}

/// The in-battle flag of this ROM. The ROM is memory-mapped, so only the header, the overlay
/// table and the overlays are read from disk, not the whole cartridge.
fn battle_flag(rom: &Path) -> Option<ryu_core::battle::BattleFlag> {
    let file = std::fs::File::open(rom).ok()?;
    // SAFETY: the mapping is read-only and dropped before this function returns; ryu never writes
    // the ROM, and a file changed by another program meanwhile can only make the search fail,
    // which `from_rom` reports as `None`.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    let flag = ryu_core::battle::BattleFlag::from_rom(&map);
    match &flag {
        Some(_) => eprintln!("battle: in-battle flag found in the ROM's overlays"),
        None => eprintln!("battle: no in-battle flag in this ROM; battle state unknown"),
    }
    flag
}

/// The ROM's species types and catch rates (the personal data in `a/0/1/6`). Memory-mapped like
/// the battle flag: only the archive is read, not the whole cartridge.
fn species_types(rom: &Path, sp5: &Value) -> Result<ryu_core::types::SpeciesTypes, String> {
    let file =
        std::fs::File::open(rom).map_err(|err| format!("cannot open {}: {err}", rom.display()))?;
    // SAFETY: the mapping is read-only and dropped before this function returns; ryu never writes
    // the ROM, and a file changed by another program meanwhile can only make the read fail, which
    // `from_rom` reports as an error.
    let map = unsafe { memmap2::Mmap::map(&file) }
        .map_err(|err| format!("cannot map {}: {err}", rom.display()))?;
    ryu_core::types::SpeciesTypes::from_rom(&map, sp5)
}

/// Contract v2's `cap`: Boundless Black 2's next level cap for a run with `badges` badges, or `null`
/// when the ROM is not the hack (its caps are its trainers') or the badges were not read.
fn cap_json(code: &[u8], badges: Option<u8>) -> Value {
    let boundless = std::str::from_utf8(code).is_ok_and(ryu_core::caps::is_boundless);
    match badges {
        Some(badges) if boundless => ryu_core::caps::next_cap(badges).to_json(),
        _ => Value::Null,
    }
}

/// Contract v2's `fight`: the battle the reader returned, with the ROM's names and species types,
/// the moves table's cards and the wild catch chance filled in. `None` (no battle read) is `null`.
///
/// The reader counts the party's slots from 0 (`fight.rs`); contract v2's `active` is 1-based, which
/// is what the page's `activeIndexOf` reads.
fn fight_json(
    fight: Option<&ryu_core::fight::Fight>,
    types: Option<&ryu_core::types::SpeciesTypes>,
    names: &HashMap<u32, String>,
) -> Value {
    let Some(fight) = fight else {
        return Value::Null;
    };
    let foes: Vec<Value> = fight
        .foes
        .iter()
        .map(|foe| {
            let foe_types = types
                .and_then(|types| types.types(foe.species))
                .map_or(Value::Null, |list| Value::from(list.to_vec()));
            json!({
                "species": foe.species,
                "name": names
                    .get(&u32::from(foe.species))
                    .map_or(Value::Null, |name| Value::from(name.as_str())),
                "level": foe.level,
                "gender": foe.gender,
                "shiny": foe.shiny,
                "hp": foe.hp,
                "maxHp": foe.max_hp,
                "status": foe.status,
                "types": foe_types,
                "moves": foe.moves.iter().map(|&id| ryu_core::moves::json(id)).collect::<Vec<_>>(),
            })
        })
        .collect();
    // A wild Pokémon can be caught; a trainer's cannot, and neither can one whose rate or HP the
    // game did not give (the page shows "–" then).
    let catch = match (fight.kind, fight.foes.first()) {
        (ryu_core::fight::Kind::Wild, Some(foe)) => types
            .and_then(|types| types.catch_rate(foe.species))
            .and_then(|rate| {
                ryu_core::catch::catch_chance(
                    rate,
                    foe.hp,
                    foe.max_hp,
                    foe.status.as_deref(),
                    ryu_core::catch::Ball::Poke,
                )
            })
            .map_or(Value::Null, |chance| {
                Value::from(ryu_core::catch::percent(chance))
            }),
        _ => Value::Null,
    };
    json!({
        "kind": match fight.kind {
            ryu_core::fight::Kind::Wild => "wild",
            ryu_core::fight::Kind::Trainer => "trainer",
        },
        "active": fight.active.iter().map(|&slot| slot.saturating_add(1)).collect::<Vec<_>>(),
        "foes": foes,
        "catch": catch,
    })
}

/// The 4-byte game code from the `.nds` header (offset 0x0C).
fn game_code(rom: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut header = [0u8; 0x10];
    std::fs::File::open(rom)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(|err| format!("cannot read the header of {}: {err}", rom.display()))?;
    Ok(header[0x0C..0x10].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ryu_core::catch::Ball;
    use ryu_core::fight::{Fight, Foe, Kind};
    use serde_json::json;

    /// A ROM's `a/0/1/6` stand-in: entry `at` holds its two type ids and its catch rate.
    fn rom_types(entries: &[(usize, u8, u8, u8)]) -> ryu_core::types::SpeciesTypes {
        let mut parts: Vec<Vec<u8>> = vec![Vec::new(); 700];
        for &(at, first, second, rate) in entries {
            let mut entry = vec![0u8; 0x4c];
            entry[6] = first;
            entry[7] = second;
            entry[8] = rate;
            parts[at] = entry;
        }
        let slices: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        ryu_core::types::SpeciesTypes::from_parts(&slices, &Value::Null).expect("types")
    }

    fn names(entries: &[(u32, &str)]) -> HashMap<u32, String> {
        entries
            .iter()
            .map(|(id, name)| (*id, (*name).to_string()))
            .collect()
    }

    fn foe(
        species: u16,
        level: u8,
        hp: u16,
        max_hp: u16,
        status: Option<&str>,
        moves: &[u16],
    ) -> Foe {
        Foe {
            species,
            level,
            gender: Some("F".to_string()),
            shiny: false,
            hp,
            max_hp,
            status: status.map(str::to_string),
            moves: moves.to_vec(),
        }
    }

    #[test]
    fn a_wild_fight_names_the_foe_and_turns_the_active_slot_one_based() {
        // The foe: #1, Lv5, 10/20 HP, asleep, with Tackle, Growl and a move number the data has not.
        let fight = Fight {
            kind: Kind::Wild,
            active: vec![2],
            foes: vec![foe(1, 5, 10, 20, Some("SLP"), &[33, 45, 919])],
        };
        let types = rom_types(&[(1, 11, 3, 45)]);
        let out = fight_json(Some(&fight), Some(&types), &names(&[(1, "BULBASAUR")]));

        assert_eq!(out["kind"], json!("wild"));
        // fight.rs counts from 0; contract v2's `active` is 1-based (the page's `activeIndexOf`).
        assert_eq!(out["active"], json!([3]));
        let foe = &out["foes"][0];
        assert_eq!(foe["species"], json!(1));
        assert_eq!(
            foe["name"],
            json!("BULBASAUR"),
            "the ROM's name, not a guess"
        );
        assert_eq!(foe["level"], json!(5));
        assert_eq!(foe["gender"], json!("F"));
        assert_eq!(foe["shiny"], json!(false));
        assert_eq!(
            (foe["hp"].clone(), foe["maxHp"].clone()),
            (json!(10), json!(20))
        );
        assert_eq!(foe["status"], json!("SLP"));
        assert_eq!(
            foe["types"],
            json!(["Grass", "Poison"]),
            "from the ROM's personal data"
        );
        assert_eq!(
            foe["moves"][0],
            json!({ "name": "Tackle", "type": "Normal", "power": 50, "category": "physical" })
        );
        assert_eq!(
            foe["moves"][1],
            json!({ "name": "Growl", "type": "Normal", "power": null, "category": "status" })
        );
        assert_eq!(
            foe["moves"][2],
            json!({ "name": null, "type": null, "power": null, "category": null }),
            "a number the data does not hold is unknown, never a made-up move"
        );
        // The wild catch chance of one Poké Ball, as the page's percentage.
        let chance =
            ryu_core::catch::catch_chance(45, 10, 20, Some("SLP"), Ball::Poke).expect("a chance");
        assert_eq!(out["catch"], json!(ryu_core::catch::percent(chance)));
        assert!(
            (1..=100).contains(&ryu_core::catch::percent(chance)),
            "a real percentage, not a null: {chance}"
        );
    }

    #[test]
    fn a_trainer_fight_has_no_catch_chance() {
        let fight = Fight {
            kind: Kind::Trainer,
            active: vec![0, 1],
            foes: vec![foe(25, 9, 30, 30, None, &[84])],
        };
        let types = rom_types(&[(25, 12, 12, 190)]);
        let out = fight_json(Some(&fight), Some(&types), &names(&[(25, "PIKACHU")]));
        assert_eq!(out["kind"], json!("trainer"));
        assert_eq!(out["active"], json!([1, 2]), "every slot, still 1-based");
        assert_eq!(out["foes"][0]["name"], json!("PIKACHU"));
        assert_eq!(out["foes"][0]["types"], json!(["Electric"]));
        assert_eq!(
            out["catch"],
            Value::Null,
            "a trainer's Pokémon cannot be caught"
        );
    }

    #[test]
    fn an_unknown_foe_field_stays_null_never_guessed() {
        // No types table at all: no types, no catch rate, and so no catch chance.
        let fight = Fight {
            kind: Kind::Wild,
            active: vec![],
            foes: vec![foe(906, 7, 20, 20, None, &[33])],
        };
        let out = fight_json(Some(&fight), None, &HashMap::new());
        assert_eq!(out["active"], json!([]));
        assert_eq!(
            out["foes"][0]["name"],
            Value::Null,
            "no name for the species"
        );
        assert_eq!(out["foes"][0]["types"], Value::Null);
        assert_eq!(out["foes"][0]["status"], Value::Null);
        assert_eq!(
            out["foes"][0]["moves"][0],
            json!({ "name": "Tackle", "type": "Normal", "power": 50, "category": "physical" }),
            "the moves table does not need the ROM"
        );
        assert_eq!(out["catch"], Value::Null, "no catch rate, no chance");
        // A species the ROM's table has no rate for: still no chance.
        let types = rom_types(&[(1, 11, 11, 45)]);
        assert_eq!(
            fight_json(Some(&fight), Some(&types), &HashMap::new())["catch"],
            Value::Null
        );
    }

    #[test]
    fn no_battle_read_is_null() {
        let types = rom_types(&[(1, 11, 3, 45)]);
        assert_eq!(fight_json(None, Some(&types), &HashMap::new()), Value::Null);
    }

    #[test]
    fn the_cap_is_the_hacks_next_one_only_where_the_rom_is_the_hack() {
        assert_eq!(
            cap_json(b"IMWE", Some(0)),
            json!({ "boss": "Cheren", "level": 15 })
        );
        assert_eq!(
            cap_json(b"IMWE", Some(3)),
            json!({ "boss": "Elesa", "level": 34 })
        );
        assert_eq!(
            cap_json(b"IMWE", Some(8)),
            json!({ "boss": "Champion", "level": 74 }),
            "past the eighth badge: the Champion's cap"
        );
        assert_eq!(
            cap_json(b"IREO", Some(3)),
            Value::Null,
            "retail Black 2: no cap the app knows, never the hack's"
        );
        assert_eq!(
            cap_json(b"IMWE", None),
            Value::Null,
            "badges unknown: no cap"
        );
        assert_eq!(
            cap_json(b"IMWE", Some(200)),
            json!({ "boss": "Champion", "level": 74 })
        );
    }
}
