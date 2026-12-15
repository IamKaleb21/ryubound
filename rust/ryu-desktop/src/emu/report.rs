//! Reading this player's state out of the core and the ROM, for the relay and the page.
//!
//! The team comes from the party block the save pointer points at (through [`ryu_core::party`]),
//! the zone and badges from the game's progress flags, the place name from the ROM's own zone table
//! and the in-battle flag from the code the ROM's overlays locate. Species names and held items come
//! from the ROM's text archives, so a hack reads with its own names.
//!
//! The reading is stateful ([`PartyTracker`] keeps the clone and faint state between reads), which
//! is why it lives behind [`Reporter`] instead of being a pure function, and why the page, the relay
//! and the control driver all read the game exactly the same.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::time::Instant;

use retro_rs::Emulator;
use serde_json::{Value, json};

use super::net;
use super::{ram, ram_view, species};

/// A zone id the ROM knows, with its place name. Without the ROM's table the id passes as is; with
/// it, ids the table does not name (boot-time noise, zones with no sign) are dropped.
fn checked_zone(
    zone: Option<u16>,
    places: Option<&ryu_core::places::Places>,
) -> (Option<u16>, Option<&str>) {
    match (zone, places) {
        (Some(z), Some(places)) => match places.name(z) {
            Some(name) => (Some(z), Some(name)),
            None => (None, None),
        },
        (zone, _) => (zone, None),
    }
}

/// One line per read: `#1 BULBA Lv11 33/33, ...`, with `(dead)` on the fallen.
fn team_summary(team: &[ryu_core::party::Mon]) -> String {
    team.iter()
        .map(|m| {
            let name = if m.nickname.is_empty() {
                String::new()
            } else {
                format!(" {}", m.nickname)
            };
            let dead = if m.dead { " (dead)" } else { "" };
            format!(
                "#{}{name} Lv{} {}/{}{dead}",
                m.species, m.level, m.hp, m.max_hp
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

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
    /// The empty-active warning was already logged for this battle.
    warned_empty: bool,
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
        // The ROM's own move table and ability names: the game's text and move data, so a rebalanced
        // hack reads as the game shows it (its own move powers, its own renumbered abilities). Read
        // memory-mapped, once; the embedded PokéAPI tables stay the fallback when a bank isn't found.
        install_rom_tables(rom);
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
            warned_empty: false,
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

    /// Read the game now, whatever the frame: the control driver's `state` command asks on demand.
    pub fn read_now<'a>(&'a mut self, emu: &Emulator, frame: u64) -> Option<net::State<'a>> {
        self.read(ram_view(emu), frame)
    }

    /// Forget what earlier reads saw: a loaded state puts the game somewhere else, so the team kept
    /// for torn reads and the battle it saw no longer apply.
    pub fn forget(&mut self) {
        self.team = None;
        self.in_battle = false;
        self.warned_empty = false;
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
            // The party struct lags behind a battle: the active member's HP and status are the
            // battle's (souldew reads them from its structs; `research/live_ram.md` §5).
            if let Some(read) = read.as_ref() {
                overlay_battle_hp(&mut party, read);
            }
            let fight = fight_json(read.as_ref(), self.types.as_ref(), &self.names);
            match read.as_ref() {
                Some(read) if read.active.is_empty() => {
                    if !self.warned_empty {
                        self.warned_empty = true;
                        eprintln!(
                            "[fight f{frame}] active unreadable: the battle read has no active slot"
                        );
                    }
                }
                Some(_) => self.warned_empty = false,
                None => {}
            }
            println!(
                "[fight f{frame}] {fight} in {:.1} ms",
                spent.as_secs_f64() * 1000.0
            );
            fight
        } else {
            self.warned_empty = false;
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
pub(crate) fn battle_flag(rom: &Path) -> Option<ryu_core::battle::BattleFlag> {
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

/// The ROM's own move table and ability names, given to the core once (both are process-wide: the
/// tables are read from the ROM and kept, the game's text over the embedded PokéAPI data).
///
/// The ROM is memory-mapped like the battle flag: only the archives are read, not the whole cartridge.
fn install_rom_tables(rom: &Path) {
    let Ok(file) = std::fs::File::open(rom) else {
        eprintln!("moves: cannot open {}; the embedded table only", rom.display());
        return;
    };
    // SAFETY: the mapping is read-only and dropped before this function returns; ryu never writes the
    // ROM, and a file changed by another program meanwhile can only make a read fail, which both
    // installers report as an error.
    let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else {
        eprintln!("moves: cannot map {}; the embedded table only", rom.display());
        return;
    };
    match ryu_core::moves::install(&map) {
        Ok(count) => eprintln!("moves: {count} moves from the ROM"),
        Err(err) => eprintln!("moves: cannot read the ROM's moves ({err}); the embedded table"),
    }
    match ryu_core::party::install_ability_names(&map) {
        Ok(count) => eprintln!("abilities: {count} names from the ROM"),
        Err(err) => eprintln!("abilities: cannot read the ROM's names ({err}); the embedded table"),
    }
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
                .and_then(|types| types.types_form(foe.species, foe.form))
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

/// Put the battle's own HP and status of the player's Pokémon over the party's.
///
/// The party struct lags behind while a battle runs (`research/live_ram.md` §5): it keeps the HP the
/// mon had when the battle started, so a panel that showed it would show a healthy mon taking hits.
/// souldew reads the live values out of the battle structs; this does the same (`Fight::ours`).
fn overlay_battle_hp(party: &mut Value, fight: &ryu_core::fight::Fight) {
    let Some(members) = party.as_array_mut() else {
        return;
    };
    for ours in &fight.ours {
        let Some(member) = members.get_mut(ours.slot) else {
            continue;
        };
        member["hp"] = Value::from(ours.hp);
        member["status"] = ours.status.as_deref().map_or(Value::Null, Value::from);
    }
}

/// When a read is due, as a frame count.
///
/// `frame % every` is the trap this fixes: the emulator loop hands over the frame count **after**
/// stepping 1–4 frames per displayed frame (turbo), so when turbo is engaged on a frame that is not
/// a multiple of `every`, every later count keeps that offset and the multiple is never handed over
/// again — the reader then waits forever and the page freezes at its first state. Counting to the
/// next due frame instead reads on the first frame at or past it, whatever the step is.
#[derive(Debug, Clone, Copy)]
pub struct Due {
    every: u64,
    next: u64,
}

impl Due {
    /// A read on the first frame at or past every `every` frames.
    #[must_use]
    pub fn new(every: u64) -> Due {
        let every = every.max(1);
        Due { every, next: every }
    }

    /// Whether this frame is due; the following one is `every` frames later.
    pub fn due(&mut self, frame: u64) -> bool {
        if frame < self.next {
            return false;
        }
        self.next = frame + self.every;
        true
    }
}

/// Reads the game on its own thread: the emulator thread only copies RAM when a read is due (a ~1 ms
/// copy), and this thread turns the copy into the state (the battle heap read takes ~50 ms, which
/// would stall the game) and hands it to `sink`.
///
/// A read that panics is logged with its frame and the next one still runs: a single bad poll must
/// not stop the page from ever updating again.
pub struct AsyncReporter {
    due: Due,
    /// RAM copies for the reader; a copy is dropped while the reader is still busy with the last.
    /// The flag says the reader must forget its kept team and battle notes before this copy.
    copies: SyncSender<(Vec<u8>, u64, bool)>,
    /// Set once the reader thread was found gone, so the loop logs it once, not every two seconds.
    stopped: bool,
    /// A refresh was asked for: read as soon as possible even if the interval has not elapsed.
    force: bool,
    /// The next copy sent must make the reader call `Reporter::forget` first.
    forget: bool,
}

impl AsyncReporter {
    /// Start the reader thread for `reporter`, which the thread then owns.
    pub fn spawn<F>(mut reporter: Reporter, mut sink: F) -> Result<AsyncReporter, String>
    where
        F: FnMut(&net::State<'_>) + Send + 'static,
    {
        let (copies, copies_rx) = mpsc::sync_channel::<(Vec<u8>, u64, bool)>(1);
        let due = Due::new(reporter.every());
        std::thread::Builder::new()
            .name("ryu-reader".into())
            .spawn(move || {
                while let Ok((copy, frame, forget)) = copies_rx.recv() {
                    if forget {
                        reporter.forget();
                    }
                    // The state borrows the reporter, so the sink runs inside the guard: a panic in
                    // the read (or in the sink) is logged and the next copy still reads.
                    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if let Some(state) = reporter.poll_ram(&copy, frame) {
                            sink(&state);
                        }
                    }));
                    if let Err(panic) = read {
                        eprintln!(
                            "reader: the read at frame {frame} panicked ({}); the next one still runs",
                            panic_text(panic.as_ref())
                        );
                    }
                }
            })
            .map_err(|err| format!("cannot start the reader thread: {err}"))?;
        Ok(AsyncReporter {
            due,
            copies,
            stopped: false,
            force: false,
            forget: false,
        })
    }

    /// Send a RAM copy to the reader when this frame is due. Call it only after a frame was stepped,
    /// so a paused loop never re-reads the game.
    pub fn read(&mut self, emu: &Emulator, frame: u64) {
        let due = self.due.due(frame);
        if !due && !self.force {
            return;
        }
        let started = Instant::now();
        let copy = Reporter::snapshot(emu);
        let spent = started.elapsed();
        if spent.as_millis() >= 5 {
            eprintln!("reader: RAM copy took {:.1} ms", spent.as_secs_f64() * 1000.0);
        }
        match self.copies.try_send((copy, frame, self.forget)) {
            Ok(()) => {
                self.force = false;
                self.forget = false;
            }
            Err(TrySendError::Full(_)) => {
                // Keep the refresh request for the next call.
            }
            Err(TrySendError::Disconnected(_)) => {
                if !self.stopped {
                    self.stopped = true;
                    eprintln!("reader: the reader thread stopped; the page will not update");
                }
            }
        }
    }

    /// Make the reader forget its kept team and read the game at once (after a RAM write).
    pub fn forget(&mut self) {
        self.forget = true;
        self.force = true;
    }
}

/// A panic's payload as text, for the log.
fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|text| (*text).to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no text".to_string())
}

/// The 4-byte game code from the `.nds` header (offset 0x0C).
pub(crate) fn game_code(rom: &Path) -> Result<Vec<u8>, String> {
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
    use ryu_core::fight::{Active, Fight, Foe, Kind};
    use serde_json::json;

    #[test]
    fn a_panic_payload_becomes_the_line_the_log_gets() {
        let panic = std::panic::catch_unwind(|| panic!("boom")).expect_err("a panic");
        assert_eq!(panic_text(panic.as_ref()), "boom");
        let panic = std::panic::catch_unwind(|| panic!("{}", 42)).expect_err("a panic");
        assert_eq!(panic_text(panic.as_ref()), "42");
    }

    #[test]
    fn a_frame_count_that_jumps_reads_at_the_first_frame_past_the_interval() {
        // The emulator loop hands the count after stepping N frames: turbo 4× engaged at frame 2
        // makes every later count 2 mod 4, which `frame % 120 == 0` never matches again. The reader
        // froze at its first state in the user's session.
        let mut due = Due::new(120);
        let frames = (0..100).map(|tick| 2 + tick * 4).collect::<Vec<u64>>();
        let reads: Vec<u64> = frames.into_iter().filter(|frame| due.due(*frame)).collect();
        assert_eq!(
            reads,
            vec![122, 242, 362],
            "the first frame at or past each interval is read"
        );
    }

    #[test]
    fn one_frame_at_a_time_reads_on_every_interval_as_before() {
        let mut due = Due::new(120);
        let reads: Vec<u64> = (1..=600).filter(|frame| due.due(*frame)).collect();
        assert_eq!(reads, vec![120, 240, 360, 480, 600]);
    }

    #[test]
    fn a_jump_longer_than_an_interval_reads_once_and_starts_the_next() {
        let mut due = Due::new(120);
        assert!(due.due(1000), "a long jump is one read");
        assert!(!due.due(1010), "and the next interval starts from it");
        assert!(due.due(1120));
    }

    #[test]
    fn the_battle_overlays_the_active_mons_live_hp_and_status() {
        let fight = Fight {
            kind: Kind::Wild,
            active: vec![1],
            ours: vec![Active {
                slot: 1,
                hp: 18,
                max_hp: 35,
                status: Some("PAR".to_string()),
            }],
            foes: vec![foe(661, 3, 16, 16, None, &[45])],
        };
        let mut party = json!([
            { "hp": 33, "status": null },
            { "hp": 33, "status": null },
        ]);
        overlay_battle_hp(&mut party, &fight);
        assert_eq!(party[0]["hp"], json!(33), "the bench member is untouched");
        assert_eq!(party[1]["hp"], json!(18), "the active member's battle HP");
        assert_eq!(party[1]["status"], json!("PAR"));
    }

    #[test]
    fn an_active_slot_past_the_party_overlays_nothing() {
        let fight = Fight {
            kind: Kind::Wild,
            active: vec![9],
            ours: vec![Active {
                slot: 9,
                hp: 1,
                max_hp: 2,
                status: None,
            }],
            foes: vec![foe(661, 3, 16, 16, None, &[])],
        };
        let mut party = json!([{ "hp": 5, "status": "SLP" }]);
        overlay_battle_hp(&mut party, &fight);
        assert_eq!(party[0]["hp"], json!(5));
        assert_eq!(party[0]["status"], json!("SLP"));
    }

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
            form: 0,
            moves: moves.to_vec(),
        }
    }

    /// A ROM's `a/0/1/6` stand-in with one species' form entry (`FormStatsIndex` at +0x1C, count at
    /// +0x20): species 1's own types, and its form 1 (a regional form) in entry 651.
    fn rom_types_with_form() -> ryu_core::types::SpeciesTypes {
        let mut parts: Vec<Vec<u8>> = vec![Vec::new(); 700];
        let mut own = vec![0u8; 0x4c];
        own[6] = 0; // Normal
        own[7] = 0;
        own[8] = 255;
        own[0x1c..0x1e].copy_from_slice(&651u16.to_le_bytes());
        own[0x20] = 2;
        parts[1] = own;
        let mut form = vec![0u8; 0x4c];
        form[6] = 10; // Water: the regional form's own type
        form[7] = 10;
        parts[651] = form;
        let slices: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        ryu_core::types::SpeciesTypes::from_parts(&slices, &Value::Null).expect("types")
    }

    #[test]
    fn a_foes_regional_form_gets_its_forms_types() {
        let mut foe = foe(1, 5, 20, 20, None, &[33]);
        foe.form = 1;
        let fight = Fight {
            kind: Kind::Wild,
            active: vec![0],
            ours: vec![],
            foes: vec![foe],
        };
        let types = rom_types_with_form();
        let out = fight_json(Some(&fight), Some(&types), &names(&[(1, "FLETCHLING")]));
        assert_eq!(
            out["foes"][0]["types"],
            json!(["Water"]),
            "form 1's own types, not the species'"
        );
        let mut plain = self::foe(1, 5, 20, 20, None, &[33]);
        plain.form = 0;
        let fight = Fight { kind: Kind::Wild, active: vec![0], ours: vec![], foes: vec![plain] };
        let out = fight_json(Some(&fight), Some(&types), &names(&[]));
        assert_eq!(out["foes"][0]["types"], json!(["Normal"]), "form 0 is the species");
    }

    #[test]
    fn a_wild_fight_names_the_foe_and_turns_the_active_slot_one_based() {
        // The foe: #1, Lv5, 10/20 HP, asleep, with Tackle, Growl and a move number the data has not.
        let fight = Fight {
            kind: Kind::Wild,
            active: vec![2],
            ours: vec![],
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
            ours: vec![],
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
            ours: vec![],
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

    #[test]
    fn checked_zone_passes_ids_without_a_table() {
        assert_eq!(checked_zone(Some(443), None), (Some(443), None));
        assert_eq!(checked_zone(None, None), (None, None));
    }

    #[test]
    #[ignore = "needs the ROM: RYU_ROM=<Boundless Black 2.nds>"]
    fn checked_zone_drops_ids_the_rom_does_not_name() {
        let rom = std::env::var("RYU_ROM").expect("RYU_ROM");
        let places =
            ryu_core::places::Places::from_file(std::path::Path::new(&rom)).expect("places");
        assert_eq!(
            checked_zone(Some(443), Some(&places)),
            (Some(443), Some("Pueblo Ocre"))
        );
        assert_eq!(
            checked_zone(Some(37980), Some(&places)),
            (None, None),
            "boot-time noise"
        );
    }

    #[test]
    fn team_summary_marks_the_dead() {
        let mon = |species, nickname: &str, hp, dead| ryu_core::party::Mon {
            key: String::new(),
            species,
            nickname: nickname.into(),
            level: 7,
            hp,
            max_hp: 22,
            is_egg: false,
            item: None,
            dead,
            ..Default::default()
        };
        assert_eq!(
            team_summary(&[mon(1, "BULBA", 22, false), mon(887, "", 0, true)]),
            "#1 BULBA Lv7 22/22, #887 Lv7 0/22 (dead)"
        );
    }
}
