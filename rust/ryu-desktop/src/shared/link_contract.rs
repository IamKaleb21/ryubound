//! The in-game trade contract (odd/tasks/ryubound-link.md, L13), shared with the ROM patcher in
//! `ryu_core::world::link`: the script id, the offer record, the script variables and the
//! `ScriptWork` layout come from there; this module adds the RAM-side lookups the app needs.

use std::path::Path;

pub use ryu_core::world::link::{
    CHOICE_BATTLE, CHOICE_TRADE, SCRIPT_WORK_MAGIC, TRADE_SCRIPT_ID, VAR_CHOICE, VAR_GO,
    VAR_GO_CANCEL, VAR_GO_TRADE, VAR_PICKED, VAR_SLOT,
};

/// The offer record in `/a/1/6/3` the trade script uses (Black 2 Calla's Petilil, index 24).
pub const TRADE_OFFER_INDEX: usize = ryu_core::world::link::TRADE_OFFER_INDEX as usize;
/// `ScriptWork` carries the running script id as `u16` at `+0x04`.
pub const SCRIPT_WORK_SCRIPT_ID_OFFSET: u32 = 0x04;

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
    let addr = ryu_core::world::link::local_var_address(base, id)?;
    let end = addr.checked_add(2)?;
    (end <= crate::emu::ram::DS_RAM_END).then_some(addr)
}

/// Read local variable `id` from `ScriptWork` at `base`.
#[must_use]
pub fn read_var(ram: &[u8], base: u32, id: u16) -> Option<u16> {
    read_u16_at(ram, local_var_addr(base, id)?)
}

/// Read record `index` straight from the SOURCE ROM file (never the patched image): the species
/// and the low 16 bits of the OT id the received-Pokémon scan looks for.
pub fn read_offer_record_from_path(path: &Path, index: usize) -> Result<OfferRecord, String> {
    let offer = ryu_core::world::link::trade_offer_from_file(path, index)?;
    let species = u16::try_from(offer.species).map_err(|_| {
        format!("trade offer record {index}: species {} is out of range", offer.species)
    })?;
    Ok(OfferRecord { species, trainer_id: offer.tid_low16 })
}

/// The trainer display name the ROM's trade offer record `index` gives the in-game animation
/// (its `trainer_message` in `TEXT_BANK_TRADE_NAMES`), read from the source ROM file.
pub fn read_trainer_name_from_path(path: &Path, index: usize) -> Result<String, String> {
    ryu_core::world::link::trade_trainer_name_from_file(path, index)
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
    fn the_source_rom_reader_finds_record_24() {
        let mut records = vec![vec![0u8; 0x6C]; 35];
        records[24] = offer_record_fields(548, 65217);
        records[25] = offer_record_fields(546, 71256);
        let archive = narc(&records);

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
