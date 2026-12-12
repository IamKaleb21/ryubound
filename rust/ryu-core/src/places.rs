//! Zone (place) names read from the ROM, so a zone id can be shown as the place it is.
//!
//! Gen 5 keeps two tables apart: the zone headers (`a/0/1/2`, one 48-byte header per zone) hold a
//! place index at `+0x1A`, and the place names live in a text file of `a/0/0/2` (bank 109 in Black
//! 2/White 2, 89 in Black/White). A zone id is no place when it has no header, or when its header
//! names no place: the bytes the RAM holds before the game sets the field up read as garbage ids.
//!
//! Ported from souldew's `shared/live/romloc.mjs`: `gen5` (the `GEN5` bank by base game code),
//! `gen5ZoneLocations` (the header byte and its flag bits) and `gen5PlaceNames` (the names with the
//! empty ones at the end dropped), with the helpers of [`crate::names`] for the NDS/NARC reads.
//! Deliberate differences from the JS, all in what it *refuses*: the place index is a byte, so a
//! hack with more than 256 places is unsupported (a header whose flag bits are set names no place,
//! as in souldew); and a table that does not validate is an error rather than no data at all.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::names::{decode_gen5_text, narc_files, nds_file, nds_file_from_path};

/// The archive of the zone headers.
const ZONE_NARC: &str = "a/0/1/2";
/// The text archive the place names share with the species and item names.
const TEXT_NARC: &str = "a/0/0/2";
/// One zone header.
const ZONE_SIZE: usize = 48;
/// The header's place-name index.
const PLACE_INDEX: usize = 0x1a;
/// The byte after it: flag bits whose low two say the place index may go on past 255 (unsupported).
const PLACE_FLAGS: usize = 0x1b;
const PLACE_FLAG_MASK: u8 = 3;
/// The place-name bank of Black/White and of Black 2/White 2 (`GEN5` in souldew's romloc.mjs).
const BW_PLACES: usize = 89;
const B2W2_PLACES: usize = 109;
/// The game code's offset in the NDS header.
const GAME_CODE_AT: usize = 0x0c;
/// The smallest table taken as a zone table: a retail Gen 5 game has hundreds of zones.
const MIN_ZONES: usize = 50;
/// The smallest bank taken as place names, and how many of them must be named (souldew's fail-closed
/// checks: a bank that names only a few places is no place-name list).
const MIN_PLACES: usize = 50;
const MIN_NAMED: usize = 60;
/// And how many zones must name an entry of the bank (percent).
const MIN_IN_RANGE: usize = 95;

/// A Gen 5 ROM's zone id → place name table, read from its own bytes.
#[derive(Debug, Clone)]
pub struct Places {
    /// The name index of every zone header, in zone-id order; 0 names no place.
    locations: Vec<u16>,
    /// The place names of the ROM's language, index = the headers' place index.
    names: Vec<String>,
}

impl Places {
    /// The place names of a ROM already read into memory.
    pub fn from_bytes(rom: &[u8]) -> Result<Places, String> {
        let code = rom
            .get(GAME_CODE_AT..GAME_CODE_AT + 4)
            .ok_or("not a DS ROM: its header is cut off")?;
        let zones = nds_file(rom, ZONE_NARC)?
            .ok_or_else(|| format!("no {ZONE_NARC} in the ROM"))?;
        let texts = nds_file(rom, TEXT_NARC)?
            .ok_or_else(|| format!("no {TEXT_NARC} in the ROM"))?;
        from_archives(zones, texts, code)
    }

    /// [`Places::from_bytes`] reading only the header, the FNT, the FAT and the two archives out of
    /// a ROM file – a Gen 5 ROM is 512 MB, the tables a few MB.
    pub fn from_file(path: &Path) -> Result<Places, String> {
        let code = game_code_from_file(path)?;
        let zones = nds_file_from_path(path, ZONE_NARC)?;
        let texts = nds_file_from_path(path, TEXT_NARC)?;
        from_archives(&zones, &texts, &code)
    }

    /// The name of the place a zone is, or `None` when the ROM's table has no such zone or the
    /// place it names has no name (which is how a garbage zone id – a boot frame's, say – reads).
    pub fn name(&self, zone: u16) -> Option<&str> {
        let index = usize::from(*self.locations.get(usize::from(zone))?);
        let name = self.names.get(index)?;
        (!name.is_empty()).then_some(name.as_str())
    }

    /// How many zone headers the ROM's table has: the zone ids above it are no zone.
    pub fn zones(&self) -> usize {
        self.locations.len()
    }
}

/// The zone id → place name table out of the two archives, for a ROM with `game_code` in its header.
fn from_archives(zones_narc: &[u8], text_narc: &[u8], game_code: &[u8]) -> Result<Places, String> {
    let archives = narc_files(zones_narc).map_err(|e| format!("{ZONE_NARC}: {e}"))?;
    let zones = archives
        .first()
        .copied()
        .ok_or_else(|| format!("{ZONE_NARC} has no zone table"))?;
    if zones.len() < ZONE_SIZE * MIN_ZONES || !zones.len().is_multiple_of(ZONE_SIZE) {
        return Err(format!("{ZONE_NARC} is no zone table: {} bytes", zones.len()));
    }
    let bank = place_bank(game_code).ok_or_else(|| {
        format!(
            "not a Gen 5 game: the header's code is {:?}",
            String::from_utf8_lossy(game_code)
        )
    })?;
    let texts = narc_files(text_narc).map_err(|e| format!("{TEXT_NARC}: {e}"))?;
    let text = texts
        .get(bank)
        .copied()
        .ok_or_else(|| format!("{TEXT_NARC} has no place names (bank {bank})"))?;
    let mut names = decode_gen5_text(text);
    while names.last().is_some_and(String::is_empty) {
        names.pop();
    }
    let locations: Vec<u16> = zones
        .as_chunks::<ZONE_SIZE>()
        .0
        .iter()
        .map(|header| {
            if header[PLACE_FLAGS] & PLACE_FLAG_MASK != 0 {
                0 // the name index may be a number past 255: no place rather than the wrong one
            } else {
                u16::from(header[PLACE_INDEX])
            }
        })
        .collect();
    let named = names.iter().filter(|name| !name.is_empty()).count();
    let in_range = locations
        .iter()
        .filter(|&&index| usize::from(index) < names.len())
        .count();
    if names.len() < MIN_PLACES
        || named * 100 < names.len() * MIN_NAMED
        || in_range * 100 < locations.len() * MIN_IN_RANGE
    {
        return Err(format!("{TEXT_NARC}'s bank {bank} is no place-name list"));
    }
    Ok(Places { locations, names })
}

/// The place-name bank of a Gen 5 game, by the base game's code: a hack that changed its code
/// (Boundless Black 2's `IMWE`) reads as the game it was built on (`IREO`), as souldew does.
fn place_bank(game_code: &[u8]) -> Option<usize> {
    let code = if game_code == b"IMWE" {
        b"IREO".as_slice()
    } else {
        game_code
    };
    let family = code.get(..3)?;
    if matches!(family, b"IRA" | b"IRB") {
        Some(BW_PLACES)
    } else if matches!(family, b"IRE" | b"IRD") {
        Some(B2W2_PLACES)
    } else {
        None
    }
}

/// The game code of the NDS header at `path`.
fn game_code_from_file(path: &Path) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut code = [0u8; 4];
    file.seek(SeekFrom::Start(GAME_CODE_AT as u64))
        .and_then(|_| file.read_exact(&mut code))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(code.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------- fixtures

    /// The words of one plain Gen 5 string (terminator included).
    fn plain(text: &str) -> Vec<u16> {
        let mut words: Vec<u16> = text.encode_utf16().collect();
        words.push(0xffff);
        words
    }

    /// Encrypts the words of one string: `C[j] = P[j] ^ key[j]`, the key chain seeded by `seed`
    /// (the last word of the file, which always decodes to `0xFFFF`).
    fn encrypt_words(seed: u16, plain: &[u16]) -> Vec<u16> {
        let len = plain.len();
        let mut keys = vec![0u16; len];
        keys[len - 1] = seed ^ 0xffff;
        for j in (1..len).rev() {
            keys[j - 1] = keys[j].rotate_right(3);
        }
        plain.iter().zip(&keys).map(|(p, k)| p ^ k).collect()
    }

    /// One Gen 5 message file (one section) whose entries decode to `entries`; an empty `Vec` is a
    /// zero-length entry, which is how the games store a blank string.
    fn gen5_text_file(entries: &[Vec<u16>]) -> Vec<u8> {
        let sec = 0x10usize;
        let data_at = 4 + entries.len() * 8; // relative to `sec`
        let mut data: Vec<u16> = Vec::new();
        let mut table: Vec<(usize, usize)> = Vec::new();
        for (i, words) in entries.iter().enumerate() {
            if words.is_empty() {
                table.push((0, 0));
                continue;
            }
            table.push((data_at + 2 * data.len(), words.len()));
            data.extend(&encrypt_words(0x1200 + i as u16, words));
        }
        let mut out = vec![0u8; sec];
        out[0..2].copy_from_slice(&1u16.to_le_bytes()); // sections
        out[2..4].copy_from_slice(&(entries.len() as u16).to_le_bytes());
        out[12..16].copy_from_slice(&(sec as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // the section's own header
        for (off, len) in table {
            out.extend_from_slice(&(off as u32).to_le_bytes());
            out.extend_from_slice(&(len as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        for w in data {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// A text file of plain strings.
    fn text_file(names: &[&str]) -> Vec<u8> {
        let entries: Vec<Vec<u16>> = names.iter().map(|name| plain(name)).collect();
        gen5_text_file(&entries)
    }

    /// A NARC holding `files`.
    fn narc(files: &[&[u8]]) -> Vec<u8> {
        let btaf_size = 12 + files.len() * 8;
        let data_len: usize = files.iter().map(|f| f.len()).sum();
        let mut out = vec![0u8; 0x10];
        out[0..4].copy_from_slice(&0x4352_414eu32.to_le_bytes()); // "NARC"
        out[4..6].copy_from_slice(&0xfffeu16.to_le_bytes());
        out[6..8].copy_from_slice(&0xfeffu16.to_le_bytes());
        out[8..10].copy_from_slice(&0x10u16.to_le_bytes()); // header size
        out[10..12].copy_from_slice(&3u16.to_le_bytes()); // BTAF, BTNF, GMIF
        out[12..14].copy_from_slice(&0x10u16.to_le_bytes()); // first block at 0x10
        out.extend_from_slice(&0x4641_5442u32.to_le_bytes()); // "BTAF"
        out.extend_from_slice(&(btaf_size as u32).to_le_bytes());
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        let mut at = 0usize;
        for f in files {
            out.extend_from_slice(&(at as u32).to_le_bytes());
            at += f.len();
            out.extend_from_slice(&(at as u32).to_le_bytes());
        }
        out.extend_from_slice(&0x464e_5442u32.to_le_bytes()); // "BTNF", empty
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&0x4649_4d47u32.to_le_bytes()); // "GMIF"
        out.extend_from_slice(&((8 + data_len) as u32).to_le_bytes());
        for f in files {
            out.extend_from_slice(f);
        }
        out
    }

    /// A `count`-zone header table where `place(zone)` is the byte at `+0x1A` and `flags(zone)` the
    /// one at `+0x1B`.
    fn zones(
        count: usize,
        place: impl Fn(usize) -> u8,
        flags: impl Fn(usize) -> u8,
    ) -> Vec<u8> {
        let mut out = vec![0u8; count * ZONE_SIZE];
        for zone in 0..count {
            out[zone * ZONE_SIZE + PLACE_INDEX] = place(zone);
            out[zone * ZONE_SIZE + PLACE_FLAGS] = flags(zone);
        }
        out
    }

    /// A minimal NDS ROM (code `code`) whose `a/0/0/2` is `texts` and whose `a/0/1/2` is `zone_file`.
    fn nds_rom(code: &[u8; 4], texts: &[u8], zone_file: &[u8]) -> Vec<u8> {
        // FNT: five directory slots (root, a, a/0, a/0/0, a/0/1), each pointing at its own entry
        // block, which ends with a zero-length entry.
        let mut fnt = vec![0u8; 40];
        fnt.extend_from_slice(&[0x81, b'a', 1, 0, 0]); // 40: root → dir "a" (1)
        fnt.extend_from_slice(&[0x81, b'0', 2, 0, 0]); // 45: a → dir "0" (2)
        fnt.extend_from_slice(&[0x81, b'0', 3, 0]); // 50: a/0 → dir "0" (3)…
        fnt.extend_from_slice(&[0x81, b'1', 4, 0]); // …and dir "1" (4)
        fnt.push(0); // 59: end of a/0's entries
        fnt.extend_from_slice(&[0x01, b'2', 0]); // 59: a/0/0 → file "2"
        fnt.extend_from_slice(&[0x01, b'2', 0]); // 62: a/0/1 → file "2"
        let fnt_size = fnt.len();

        // (slot, first entry block, first file id): the walk visits a/0/0/2 before a/0/1/2.
        for (slot, at, file_id) in [(0usize, 40usize, 0u16), (1, 45, 0), (2, 50, 0), (3, 59, 0), (4, 62, 1)] {
            fnt[slot * 8..slot * 8 + 4].copy_from_slice(&(at as u32).to_le_bytes());
            fnt[slot * 8 + 4..slot * 8 + 6].copy_from_slice(&file_id.to_le_bytes());
        }

        let fnt_at = 0x200usize;
        let fat_at = fnt_at + fnt_size;
        let data_at = 0x300usize;
        let mut out = vec![0u8; data_at];
        out[0x0c..0x10].copy_from_slice(code);
        out[0x40..0x44].copy_from_slice(&(fnt_at as u32).to_le_bytes());
        out[0x44..0x48].copy_from_slice(&(fnt_size as u32).to_le_bytes());
        out[0x48..0x4c].copy_from_slice(&(fat_at as u32).to_le_bytes());
        out[0x4c..0x50].copy_from_slice(&16u32.to_le_bytes()); // two FAT entries
        out[fnt_at..fnt_at + fnt_size].copy_from_slice(&fnt);
        out[fat_at..fat_at + 4].copy_from_slice(&(data_at as u32).to_le_bytes());
        out[fat_at + 4..fat_at + 8]
            .copy_from_slice(&((data_at + texts.len()) as u32).to_le_bytes());
        out[fat_at + 8..fat_at + 12]
            .copy_from_slice(&((data_at + texts.len()) as u32).to_le_bytes());
        out[fat_at + 12..fat_at + 16]
            .copy_from_slice(&((data_at + texts.len() + zone_file.len()) as u32).to_le_bytes());
        out.extend_from_slice(texts);
        out.extend_from_slice(zone_file);
        out
    }

    /// A text archive with `names` at the Black 2/White 2 place-name bank and one-entry banks
    /// everywhere else.
    fn texts_with(names: &[&str]) -> Vec<u8> {
        let mut banks: Vec<Vec<u8>> = (0..=B2W2_PLACES).map(|_| text_file(&[""])).collect();
        banks[B2W2_PLACES] = text_file(names);
        let refs: Vec<&[u8]> = banks.iter().map(Vec::as_slice).collect();
        narc(&refs)
    }

    /// A ROM whose 60 zones name `Place <zone>`.
    fn rom() -> Vec<u8> {
        let names: Vec<String> = (0..60).map(|zone| format!("Place {zone}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let texts = texts_with(&refs);
        let zones = narc(&[&zones(60, |zone| zone as u8, |_| 0)]);
        nds_rom(b"IREO", &texts, &zones)
    }

    /// A temporary file holding `bytes`, removed when dropped.
    struct TempRom(std::path::PathBuf);

    impl TempRom {
        fn new(bytes: &[u8]) -> TempRom {
            let path = std::env::temp_dir().join(format!(
                "ryu-places-{}-{}.nds",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::write(&path, bytes).expect("write the test ROM");
            TempRom(path)
        }
    }

    impl Drop for TempRom {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    // ---------------------------------------------------------------- the table

    #[test]
    fn places_names_a_zone_by_its_header() {
        let places = Places::from_bytes(&rom()).expect("places");
        assert_eq!(places.zones(), 60);
        assert_eq!(places.name(0), Some("Place 0"));
        assert_eq!(places.name(42), Some("Place 42"));
        assert_eq!(places.name(59), Some("Place 59"));
    }

    #[test]
    fn places_has_no_name_outside_its_table() {
        let places = Places::from_bytes(&rom()).expect("places");
        assert_eq!(places.name(60), None);
        assert_eq!(places.name(37980), None);
        assert_eq!(places.name(u16::MAX), None);
    }

    #[test]
    fn places_has_no_name_for_a_place_the_bank_does_not_have() {
        // A header naming an entry past the bank: no place, not the wrong one.
        let names: Vec<String> = (0..60).map(|zone| format!("Place {zone}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let texts = texts_with(&refs);
        let zones = narc(&[&zones(60, |zone| if zone == 7 { 200 } else { zone as u8 }, |_| 0)]);
        let places = Places::from_bytes(&nds_rom(b"IREO", &texts, &zones)).expect("places");
        assert_eq!(places.name(7), None);
        assert_eq!(places.name(8), Some("Place 8"));
    }

    #[test]
    fn places_has_no_name_for_an_empty_entry() {
        // names[0] is empty in the games: a header that names it names no place.
        let mut refs = vec!["Place 0"; 60];
        refs[0] = "";
        let texts = texts_with(&refs);
        let zones = narc(&[&zones(60, |zone| zone as u8, |_| 0)]);
        let places = Places::from_bytes(&nds_rom(b"IREO", &texts, &zones)).expect("places");
        assert_eq!(places.name(0), None, "an empty name is no place");
        assert_eq!(places.name(1), Some("Place 0"));
    }

    #[test]
    fn places_ignores_a_zone_whose_place_may_be_past_255() {
        // +0x1B holds flags: 4 and 12 set no low bit and keep the place, 1 and 2 do (souldew's rule).
        let mut refs = vec!["Place 0"; 60];
        refs[0] = ""; // the games' empty entry: a flagged header names it, so it is no place
        let texts = texts_with(&refs);
        let zones = narc(&[&zones(
            60,
            |zone| zone as u8,
            |zone| [1, 2, 4, 12, 0][zone % 5],
        )]);
        let places = Places::from_bytes(&nds_rom(b"IREO", &texts, &zones)).expect("places");
        assert_eq!(places.name(0), None, "flag 1: the low bits are set");
        assert_eq!(places.name(1), None, "flag 2: the low bits are set");
        assert_eq!(places.name(2), Some("Place 0"), "flags 4 keep the place");
        assert_eq!(places.name(3), Some("Place 0"), "flags 12 keep the place");
        assert_eq!(places.name(4), Some("Place 0"), "no flags");
    }

    #[test]
    fn places_reads_the_bank_of_its_game() {
        // Bank 89 (Black/White) and 109 (Black 2/White 2) both hold names: the game code picks one.
        let bw: Vec<String> = (0..60).map(|zone| format!("Black {zone}")).collect();
        let b2w2: Vec<String> = (0..60).map(|zone| format!("Black 2 {zone}")).collect();
        let mut banks: Vec<Vec<u8>> = (0..=B2W2_PLACES)
            .map(|_| text_file(&["Not a place"]))
            .collect();
        banks[BW_PLACES] = text_file(&bw.iter().map(String::as_str).collect::<Vec<_>>());
        banks[B2W2_PLACES] = text_file(&b2w2.iter().map(String::as_str).collect::<Vec<_>>());
        let refs: Vec<&[u8]> = banks.iter().map(Vec::as_slice).collect();
        let texts = narc(&refs);
        let zones = narc(&[&zones(60, |zone| zone as u8, |_| 0)]);
        let b2w2_rom = nds_rom(b"IREO", &texts, &zones);
        let bw_rom = nds_rom(b"IRAE", &texts, &zones);
        assert_eq!(Places::from_bytes(&b2w2_rom).expect("b2w2").name(0), Some("Black 2 0"));
        assert_eq!(Places::from_bytes(&bw_rom).expect("bw").name(0), Some("Black 0"));
        // A hack's own code reads as the game it was built on (Boundless Black 2: IMWE).
        let boundless = nds_rom(b"IMWE", &texts, &zones);
        assert_eq!(Places::from_bytes(&boundless).expect("boundless").name(0), Some("Black 2 0"));
        // Another engine's code has no place names.
        let other = nds_rom(b"IREO", &texts, &zones);
        let mut other = other;
        other[0x0c..0x10].copy_from_slice(b"IXWE");
        assert!(Places::from_bytes(&other).is_err());
    }

    #[test]
    fn places_from_file_reads_the_same_table() {
        let rom = rom();
        let path = TempRom::new(&rom);
        let from_file = Places::from_file(&path.0).expect("places from the file");
        let from_bytes = Places::from_bytes(&rom).expect("places from the bytes");
        assert_eq!(from_file.zones(), from_bytes.zones());
        for zone in 0..60 {
            assert_eq!(from_file.name(zone), from_bytes.name(zone), "zone {zone}");
        }
    }

    #[test]
    fn places_needs_the_two_archives() {
        assert!(Places::from_bytes(&vec![0u8; 0x400]).is_err(), "no file system");
        // A ROM without a/0/1/2 (its FAT entry is empty, which names no file).
        let texts = texts_with(&["Place 0"]);
        let rom = nds_rom(b"IREO", &texts, &[]);
        assert!(Places::from_bytes(&rom).is_err());
    }

    #[test]
    fn places_rejects_a_table_that_does_not_validate() {
        let texts = texts_with(&(0..60).map(|_| "Place").collect::<Vec<_>>());
        // Not a whole number of 48-byte headers.
        let not_headers = narc(&[&vec![0u8; ZONE_SIZE * 60 + 1]]);
        assert!(Places::from_bytes(&nds_rom(b"IREO", &texts, &not_headers)).is_err());
        // Too few zones.
        let few_zones = narc(&[&zones(10, |zone| zone as u8, |_| 0)]);
        assert!(Places::from_bytes(&nds_rom(b"IREO", &texts, &few_zones)).is_err());
        // Too few place names.
        let few_names = texts_with(&(0..40).map(|_| "Place").collect::<Vec<_>>());
        let headed = narc(&[&zones(60, |zone| zone as u8, |_| 0)]);
        assert!(Places::from_bytes(&nds_rom(b"IREO", &few_names, &headed)).is_err());
        // Most places have no name.
        let mut refs = vec![""; 60];
        for name in refs.iter_mut().take(10) {
            *name = "Place";
        }
        let unnamed = texts_with(&refs);
        assert!(Places::from_bytes(&nds_rom(b"IREO", &unnamed, &headed)).is_err());
    }

    // ---------------------------------------------------------------- the real ROM

    /// FNV-1a 64 of the zone names' JSON text, so the whole table can be compared against souldew's.
    fn fnv1a64(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    }

    /// The oracle: `node oracle.mjs <rom>` in souldew printed these (see the task's scratch dir) —
    /// `romLocations` (`gen5ZoneLocations` + `gen5PlaceNames`) for the real ROM.
    #[test]
    #[ignore = "needs the ROM: RYU_ROM=<path to a Gen 5 .nds> cargo test places -- --ignored"]
    fn reads_the_real_rom_like_souldew() {
        let Ok(rom) = std::env::var("RYU_ROM") else {
            eprintln!("RYU_ROM is not set: nothing to compare against");
            return;
        };
        let started = std::time::Instant::now();
        let places = Places::from_file(Path::new(&rom)).expect("places");
        let elapsed = started.elapsed();

        assert_eq!(places.zones(), 1268, "the zone headers the oracle read");
        // The live-checked zone of the Pokémon Center and the one outside it (T6/T10).
        assert_eq!(places.name(443), Some("Pueblo Ocre"));
        assert_eq!(places.name(439), Some("Pueblo Ocre"));
        // The garbage ids the boot frames read are no zone.
        assert_eq!(places.name(37980), None, "a boot frame's garbage id");
        assert_eq!(places.name(1268), None, "one past the table");
        assert_eq!(places.name(u16::MAX), None);
        // Every zone's name, as souldew's `mapLoc` → `names` reads them ("" for no place).
        let all: Vec<&str> = (0..places.zones())
            .map(|zone| places.name(zone as u16).unwrap_or(""))
            .collect();
        assert_eq!(
            fnv1a64(serde_json::to_string(&all).expect("names as JSON").as_bytes()),
            0x95bc_5716_226e_5e58,
            "zone names"
        );
        assert_eq!(
            all.iter().filter(|name| !name.is_empty()).count(),
            1021,
            "named zones"
        );
        eprintln!("read {} zones in {elapsed:?}", places.zones());
    }
}
