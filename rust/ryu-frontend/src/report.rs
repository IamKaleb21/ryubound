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

use retro_rs::Emulator;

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
            tracker: ryu_core::party::PartyTracker::new(table),
            names,
            places,
            battle: battle_flag(rom),
            game_code: code,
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
        if !frame.is_multiple_of(self.every) {
            return None;
        }
        let view = ram_view(emu);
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
        Some(net::State {
            party,
            zone,
            place,
            badges,
            battle,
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

/// The 4-byte game code from the `.nds` header (offset 0x0C).
fn game_code(rom: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut header = [0u8; 0x10];
    std::fs::File::open(rom)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(|err| format!("cannot read the header of {}: {err}", rom.display()))?;
    Ok(header[0x0C..0x10].to_vec())
}
