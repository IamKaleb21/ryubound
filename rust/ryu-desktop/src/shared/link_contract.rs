//! LOCAL DECLARATION of the in-game trade contract (odd/tasks/ryubound-link.md, L13).
//!
//! This module is a stand-in for the shared constants/reader that unit TS1 adds in
//! `ryu-core::world` (the ROM patch, the script id and the offer-record reader). Everything the
//! desktop side needs from the contract lives here so the merge only has to replace this module
//! with the shared ones:
//!
//! - `TRADE_SCRIPT_ID`, `TRADE_OFFER_INDEX`, `VAR_PICKED`, `VAR_SLOT`, `VAR_GO`;
//! - `ScriptWork` discovery by magic `0x0003643F` and the local-var address formula;
//! - the offer-record reader for `/a/1/6/3` records of `0x6C` bytes (species, trainer id).
//!
//! TS1 provides the real reader in `ryu-core::world`; keep these names/semantics in sync.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The global script id the patched ROM runs for an in-game trade (`10250`).
pub const TRADE_SCRIPT_ID: u16 = 10250;
/// The offer record in `/a/1/6/3` the trade script uses (Black 2 Calla's Petilil, index 24).
pub const TRADE_OFFER_INDEX: usize = 24;
/// Script local variables the trade script reads and writes.
pub const VAR_PICKED: u16 = 0x8010;
pub const VAR_SLOT: u16 = 0x8020;
pub const VAR_GO: u16 = 0x8021;
/// `ScriptWork` starts with this magic `u32` and carries the script id as `u16` at `+0x04`.
pub const SCRIPT_WORK_MAGIC: u32 = 0x0003_643F;
pub const SCRIPT_WORK_SCRIPT_ID_OFFSET: u32 = 0x04;
/// Local variables (`0x80xx`) start here in `ScriptWork`.
pub const SCRIPT_WORK_LOCALS_OFFSET: u32 = 0x7C;

/// The archive that holds the in-game trade offer records.
pub const OFFER_ARCHIVE_PATH: &str = "a/1/6/3";
/// One offer record: 27 little-endian `u32` (`FieldTradeOfferData`).
pub const OFFER_RECORD_LEN: usize = 0x6C;
const OFFER_SPECIES_OFFSET: usize = 0x04;
const OFFER_TRAINER_ID_OFFSET: usize = 13 * 4;

/// The fields of one offer record the received-Pokémon scan detects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferRecord {
    pub species: u16,
    pub trainer_id: u16,
}

fn read_u16_at(ram: &[u8], addr: u32) -> Option<u16> {
    let at = addr.checked_sub(crate::emu::ram::DS_RAM_START)? as usize;
    let bytes = ram.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// The active `ScriptWork` running the trade script, found by its magic and script id.
#[must_use]
pub fn find_trade_script_work(ram: &[u8]) -> Option<u32> {
    let magic = SCRIPT_WORK_MAGIC.to_le_bytes();
    let mut at = 0usize;
    while at + 4 <= ram.len() {
        if ram[at..at + 4] == magic {
            let base = crate::emu::ram::DS_RAM_START.checked_add(at as u32)?;
            if read_u16_at(ram, base.checked_add(SCRIPT_WORK_SCRIPT_ID_OFFSET)?)
                == Some(TRADE_SCRIPT_ID)
            {
                return Some(base);
            }
        }
        at += 4;
    }
    None
}

/// The address of local variable `id` (`0x8000..`) in the `ScriptWork` at `base`.
#[must_use]
pub fn local_var_addr(base: u32, id: u16) -> Option<u32> {
    let offset = id.checked_sub(0x8000)?;
    let addr = base.checked_add(SCRIPT_WORK_LOCALS_OFFSET)?.checked_add(u32::from(offset) * 2)?;
    let end = addr.checked_add(2)?;
    (end <= crate::emu::ram::DS_RAM_END).then_some(addr)
}

/// Read local variable `id` from `ScriptWork` at `base`.
#[must_use]
pub fn read_var(ram: &[u8], base: u32, id: u16) -> Option<u16> {
    read_u16_at(ram, local_var_addr(base, id)?)
}

/// Parse one `FieldTradeOfferData` record: species and trainer id (low 16 bits).
pub fn parse_offer_record(record: &[u8]) -> Result<OfferRecord, String> {
    if record.len() < OFFER_RECORD_LEN {
        return Err(format!(
            "an offer record is {OFFER_RECORD_LEN} bytes, not {}",
            record.len()
        ));
    }
    let u32_at = |at: usize| -> u32 {
        u32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]])
    };
    let species = u16::try_from(u32_at(OFFER_SPECIES_OFFSET))
        .map_err(|_| "the offer record species is out of range".to_string())?;
    let trainer_id = (u32_at(OFFER_TRAINER_ID_OFFSET) & 0xFFFF) as u16;
    Ok(OfferRecord { species, trainer_id })
}

fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Read record `index` out of a `/a/1/6/3` NARC archive.
pub fn read_offer_archive_record(archive: &[u8], index: usize) -> Result<OfferRecord, String> {
    if archive.get(0..4) != Some(b"NARC") {
        return Err(format!("{OFFER_ARCHIVE_PATH} is not a NARC archive"));
    }
    let header = usize::from(u16_le(archive, 0x0c).ok_or("damaged NARC: no header")?);
    let mut at = header;
    let (mut fat, mut image) = (None, None);
    while at + 8 <= archive.len() {
        let magic = archive.get(at..at + 4).unwrap_or_default();
        let size = u32_le(archive, at + 4).ok_or("damaged NARC: cut block")? as usize;
        match magic {
            b"BTAF" => fat = Some(at),
            b"GMIF" => image = Some(at),
            _ => {}
        }
        if size < 8 || at.checked_add(size).is_none_or(|end| end > archive.len()) {
            break;
        }
        at += size;
    }
    let fat = fat.ok_or("damaged NARC: no BTAF block")?;
    let image = image.ok_or("damaged NARC: no GMIF block")?;
    let count = u32_le(archive, fat + 8).ok_or("damaged NARC: no BTAF count")? as usize;
    if index >= count {
        return Err(format!(
            "{OFFER_ARCHIVE_PATH} has {count} records, no record {index}"
        ));
    }
    let entry = fat + 12 + index * 8;
    let from = u32_le(archive, entry).ok_or("damaged NARC: no record offset")? as usize;
    let to = u32_le(archive, entry + 4).ok_or("damaged NARC: no record end")? as usize;
    let base = image + 8;
    let start = base.checked_add(from).ok_or("damaged NARC: record overflows")?;
    let end = base.checked_add(to).ok_or("damaged NARC: record overflows")?;
    let record = archive
        .get(start..end)
        .ok_or("damaged NARC: the offer record runs past the archive")?;
    parse_offer_record(record)
}

/// Read record `index` straight from the SOURCE ROM file (never the patched image).
pub fn read_offer_record_from_path(path: &Path, index: usize) -> Result<OfferRecord, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let len = file
        .metadata()
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?
        .len();
    let len = usize::try_from(len).map_err(|_| format!("{}: too big", path.display()))?;
    let header = read_at(&mut file, 0, len.min(0x50))
        .map_err(|err| format!("{}: {err}", path.display()))?;
    if header.len() < 0x50 {
        return Err(format!("{}: not a DS ROM", path.display()));
    }
    let fnt = (
        u32_le(&header, 0x40).ok_or("not a DS ROM")? as usize,
        u32_le(&header, 0x44).ok_or("not a DS ROM")? as usize,
    );
    let fat = (
        u32_le(&header, 0x48).ok_or("not a DS ROM")? as usize,
        u32_le(&header, 0x4c).ok_or("not a DS ROM")? as usize,
    );
    let inside = |(at, size): (usize, usize)| {
        at >= 0x200 && at.checked_add(size).is_some_and(|end| end <= len)
    };
    if !inside(fnt) || !inside(fat) || fnt.1 < 8 {
        return Err(format!("{}: not a DS file system", path.display()));
    }
    let fnt_bytes = read_at(&mut file, fnt.0, fnt.1).map_err(|err| format!("{}: {err}", path.display()))?;
    let fat_bytes = read_at(&mut file, fat.0, fat.1).map_err(|err| format!("{}: {err}", path.display()))?;
    let id = find_fnt_path(&fnt_bytes, OFFER_ARCHIVE_PATH)?
        .ok_or_else(|| format!("no {OFFER_ARCHIVE_PATH} in the ROM"))?;
    let entry = id
        .checked_mul(8)
        .ok_or_else(|| format!("{OFFER_ARCHIVE_PATH} is not in the FAT"))?;
    let start = u32_le(&fat_bytes, entry).ok_or_else(|| format!("{OFFER_ARCHIVE_PATH} is not in the FAT"))?
        as usize;
    let end = u32_le(&fat_bytes, entry + 4)
        .ok_or_else(|| format!("{OFFER_ARCHIVE_PATH} is not in the FAT"))? as usize;
    if end <= start || end > len {
        return Err(format!("{OFFER_ARCHIVE_PATH} runs past the ROM"));
    }
    let archive = read_at(&mut file, start, end - start)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    read_offer_archive_record(&archive, index)
}

fn read_at(file: &mut std::fs::File, at: usize, len: usize) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(at as u64))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

/// Walk the NDS name table for `want` (the same directory walk as `ryu_core::names`, kept local
/// until TS1's shared reader replaces this module).
fn find_fnt_path(fnt: &[u8], want: &str) -> Result<Option<usize>, String> {
    struct Walk {
        seen: Vec<usize>,
        entries: usize,
        found: Option<usize>,
        want: String,
    }
    fn walk(fnt: &[u8], dir_id: usize, prefix: &str, depth: usize, state: &mut Walk) {
        let slot = (dir_id & 0xfff) * 8;
        if depth > 32 || state.seen.contains(&dir_id) || slot + 8 > fnt.len() {
            return;
        }
        state.seen.push(dir_id);
        let Some(mut at) = u32_le(fnt, slot).map(|v| v as usize) else {
            return;
        };
        let mut file_id = usize::from(u16_le(fnt, slot + 4).unwrap_or(0));
        while at < fnt.len() && state.entries < 65536 {
            state.entries += 1;
            let len = fnt[at];
            at += 1;
            if len == 0 {
                break;
            }
            let is_dir = len & 0x80 != 0;
            let name_len = usize::from(len & 0x7f);
            if at + name_len + if is_dir { 2 } else { 0 } > fnt.len() {
                break;
            }
            let mut path = String::with_capacity(prefix.len() + name_len + 1);
            path.push_str(prefix);
            path.extend(fnt[at..at + name_len].iter().map(|&b| char::from(b)));
            at += name_len;
            if is_dir {
                let Some(sub) = u16_le(fnt, at).map(usize::from) else {
                    return;
                };
                at += 2;
                path.push('/');
                if state.want.starts_with(&path) {
                    walk(fnt, sub, &path, depth + 1, state);
                }
            } else if path == state.want {
                state.found = Some(file_id);
                return;
            } else {
                file_id += 1;
            }
        }
    }
    if fnt.len() < 8 {
        return Err("not a DS file system".to_string());
    }
    let mut state = Walk {
        seen: Vec::new(),
        entries: 0,
        found: None,
        want: want.to_string(),
    };
    walk(fnt, 0xf000, "", 0, &mut state);
    Ok(state.found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::ram::DS_RAM_START;

    fn put16(ram: &mut [u8], addr: u32, value: u16) {
        let at = (addr - DS_RAM_START) as usize;
        ram[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(ram: &mut [u8], addr: u32, value: u32) {
        let at = (addr - DS_RAM_START) as usize;
        ram[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn the_trade_script_work_is_found_by_magic_and_script_id() {
        let mut ram = vec![0u8; 0x0040_0000];
        // A code literal that happens to hold the magic: not our ScriptWork (its `+4` is not 10250).
        put32(&mut ram, DS_RAM_START + 0x153E64, SCRIPT_WORK_MAGIC);
        put16(&mut ram, DS_RAM_START + 0x153E68, 1);
        // The real ScriptWork.
        let base = 0x0228_CB4C;
        put32(&mut ram, base, SCRIPT_WORK_MAGIC);
        put16(&mut ram, base + 4, TRADE_SCRIPT_ID);
        assert_eq!(find_trade_script_work(&ram), Some(base));

        // Another active script (the Name Rater, 2225) is not our trade script.
        put16(&mut ram, base + 4, 2225);
        assert_eq!(find_trade_script_work(&ram), None, "script id must be 10250");
        // A zeroed ScriptWork is not found.
        let empty = vec![0u8; 0x0040_0000];
        assert_eq!(find_trade_script_work(&empty), None);
        let _ = ram;
    }

    #[test]
    fn local_var_addresses_are_base_plus_0x7c_plus_twice_the_offset() {
        let base = 0x0228_CB4C;
        assert_eq!(local_var_addr(base, VAR_PICKED), Some(base + 0x9C));
        assert_eq!(local_var_addr(base, VAR_SLOT), Some(base + 0xBC));
        assert_eq!(local_var_addr(base, VAR_GO), Some(base + 0xBE));
        assert_eq!(local_var_addr(base, 0x7FFF), None, "not a local var");

        let mut ram = vec![0u8; 0x0040_0000];
        put32(&mut ram, base, SCRIPT_WORK_MAGIC);
        put16(&mut ram, base + 4, TRADE_SCRIPT_ID);
        put16(&mut ram, base + 0x9C, 1);
        put16(&mut ram, base + 0xBC, 2);
        put16(&mut ram, base + 0xBE, 0);
        assert_eq!(read_var(&ram, base, VAR_PICKED), Some(1));
        assert_eq!(read_var(&ram, base, VAR_SLOT), Some(2));
        assert_eq!(read_var(&ram, base, VAR_GO), Some(0));
    }

    fn offer_record_fields(species: u32, trainer_id: u32) -> Vec<u8> {
        let mut fields = vec![0u32; 27];
        fields[0] = 24;
        fields[1] = species;
        fields[13] = trainer_id;
        fields
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    fn narc(records: &[Vec<u8>]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut entries = Vec::new();
        for record in records {
            let start = data.len() as u32;
            data.extend_from_slice(record);
            entries.push((start, data.len() as u32));
        }
        let btaf_size = 12 + entries.len() as u32 * 8;
        let btaf_at = 0x10usize;
        let gmif_at = btaf_at + btaf_size as usize;
        let total = gmif_at + 8 + data.len();
        let mut out = vec![0u8; total];
        out[0..4].copy_from_slice(b"NARC");
        out[4..8].copy_from_slice(&0xFEFFu32.to_le_bytes());
        out[8..12].copy_from_slice(&(total as u32).to_le_bytes());
        out[0x0c..0x0e].copy_from_slice(&0x10u16.to_le_bytes());
        out[0x0e..0x10].copy_from_slice(&0x10u16.to_le_bytes());
        out[btaf_at..btaf_at + 4].copy_from_slice(b"BTAF");
        out[btaf_at + 4..btaf_at + 8].copy_from_slice(&btaf_size.to_le_bytes());
        out[btaf_at + 8..btaf_at + 12].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        for (i, (start, end)) in entries.iter().enumerate() {
            let at = btaf_at + 12 + i * 8;
            out[at..at + 4].copy_from_slice(&start.to_le_bytes());
            out[at + 4..at + 8].copy_from_slice(&end.to_le_bytes());
        }
        out[gmif_at..gmif_at + 4].copy_from_slice(b"GMIF");
        out[gmif_at + 4..gmif_at + 8]
            .copy_from_slice(&((8 + data.len()) as u32).to_le_bytes());
        out[gmif_at + 8..].copy_from_slice(&data);
        out
    }

    fn synthetic_rom(archive: &[u8]) -> Vec<u8> {
        let mut rom = vec![0u8; 0x800 + archive.len()];
        let fnt_at = 0x200usize;
        let fat_at = 0x400usize;
        // NDS header: FNT/FAT spans.
        rom[0x40..0x44].copy_from_slice(&(fnt_at as u32).to_le_bytes());
        rom[0x44..0x48].copy_from_slice(&0x80u32.to_le_bytes());
        rom[0x48..0x4c].copy_from_slice(&(fat_at as u32).to_le_bytes());
        rom[0x4c..0x50].copy_from_slice(&8u32.to_le_bytes());
        // Directory table slots for 0xF000..0xF003: subtable offsets and first file id.
        for (dir, subtable, first_file) in
            [(0xF000usize, 0x40u32, 0u16), (0xF001, 0x50, 0), (0xF002, 0x60, 0), (0xF003, 0x70, 0)]
        {
            let slot = fnt_at + (dir & 0xfff) * 8;
            rom[slot..slot + 4].copy_from_slice(&subtable.to_le_bytes());
            rom[slot + 4..slot + 6].copy_from_slice(&first_file.to_le_bytes());
        }
        // root: dir "a"
        let mut at = fnt_at + 0x40;
        rom[at] = 0x81;
        rom[at + 1] = b'a';
        rom[at + 2..at + 4].copy_from_slice(&0xF001u16.to_le_bytes());
        rom[at + 4] = 0;
        // a/1
        at = fnt_at + 0x50;
        rom[at] = 0x81;
        rom[at + 1] = b'1';
        rom[at + 2..at + 4].copy_from_slice(&0xF002u16.to_le_bytes());
        rom[at + 4] = 0;
        // a/1/6
        at = fnt_at + 0x60;
        rom[at] = 0x81;
        rom[at + 1] = b'6';
        rom[at + 2..at + 4].copy_from_slice(&0xF003u16.to_le_bytes());
        rom[at + 4] = 0;
        // a/1/6/3
        at = fnt_at + 0x70;
        rom[at] = 1;
        rom[at + 1] = b'3';
        rom[at + 2] = 0;
        // FAT entry for file id 0.
        let start = 0x800u32;
        let end = start + archive.len() as u32;
        rom[fat_at..fat_at + 4].copy_from_slice(&start.to_le_bytes());
        rom[fat_at + 4..fat_at + 8].copy_from_slice(&end.to_le_bytes());
        rom[0x800..].copy_from_slice(archive);
        rom
    }

    #[test]
    fn an_offer_record_reads_species_and_low16_trainer_id() {
        let record = offer_record_fields(548, 65217);
        assert_eq!(
            parse_offer_record(&record),
            Ok(OfferRecord {
                species: 548,
                trainer_id: 0xFEC1
            })
        );
        assert!(parse_offer_record(&record[..0x20]).is_err());
        assert!(parse_offer_record(&[]).is_err());
    }

    #[test]
    fn the_offer_archive_and_the_nds_path_reader_find_record_24() {
        let mut records = vec![vec![0u8; OFFER_RECORD_LEN]; 35];
        records[24] = offer_record_fields(548, 65217);
        records[25] = offer_record_fields(546, 71256);
        let archive = narc(&records);
        assert_eq!(
            read_offer_archive_record(&archive, TRADE_OFFER_INDEX),
            Ok(OfferRecord {
                species: 548,
                trainer_id: 0xFEC1
            })
        );
        assert!(read_offer_archive_record(&archive, 35).is_err());
        assert!(read_offer_archive_record(b"not a narc", 24).is_err());

        let rom = synthetic_rom(&archive);
        let dir = crate::launcher::scratch::TempDir::new("link-contract-rom");
        let path = dir.file("source.nds");
        std::fs::write(&path, &rom).expect("write synthetic ROM");
        assert_eq!(
            read_offer_record_from_path(&path, TRADE_OFFER_INDEX),
            Ok(OfferRecord {
                species: 548,
                trainer_id: 0xFEC1
            })
        );
        assert!(read_offer_record_from_path(&dir.file("missing.nds"), 24).is_err());
    }
}
