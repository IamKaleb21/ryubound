//! Species and item names read from the ROM, and the species table a Gen 5 hack needs.
//!
//! Gen 5 keeps the National Dex number in the Pokémon's data (1–649). A hack that added the later
//! Pokémon – Boundless Black 2: 1,025 of them, 710–1085 in an order of its own – numbers those its
//! own way, so the only way to name them is the hack's own text: this module reads the species-name
//! bank out of `a/0/0/2` in the NDS file system and maps names back to National Dex numbers.
//!
//! Ported from souldew's `shared/nds.mjs` (`listNdsFiles`, `parseNarc`) and `shared/live/romloc.mjs`
//! (`gen5Messages`), plus `shared/live/romspecies.mjs` (`gen5Species`, `gen3SpeciesMap`'s name
//! matching, `gen5ItemNames`) and `LiveTables.withSpecies` (`shared/live/parse.mjs`, the `sp5`
//! table). The JS stays the oracle; the `sp5` and [`species_names`] shapes follow it, and the
//! `#[ignore]` test compares the whole table read from a real ROM against souldew's own output.
//!
//! Deliberate differences from the JS, all in what it *refuses*:
//!
//! - Bank selection: `gen5Species` recognises the species bank by matching 640 of 649 names against
//!   souldew's National Dex lists in five languages. Rust keeps only the first 650+ entry bank whose
//!   anchor numbers (1, 4, 6, 7, 25, 95, 133, 150, 151, 172, 175, 233) hold their Pokémon's name in
//!   any language the games came out in – the same table, without shipping the dex names it already
//!   has in [`DEX_KEYS`] for the mapping itself.
//! - The dex-wide `abbreviated` and `formWord` matching uses those keys, not the original spellings:
//!   the comparison only ever looks at [`name_key`], which folds both sides the same way.
//! - Overlay files get no `overlay9/<n>` name: only named files are looked up here.
//! - A damaged `a/0/0/2` is an error from [`item_names`], where `gen5ItemNames`' `try`/`catch` returns
//!   `null`; a valid archive with no item bank is `None` in both.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Map, Value, json};

/// The text archive every Gen 5 game keeps its species names in.
const SPECIES_NARC: &str = "a/0/0/2";
/// Gen 5 stores the National Dex numbers 1–649 in the Pokémon's data.
const RETAIL_MAX: usize = 649;
/// The smallest species-name bank: the retail games' 650 entries (index 0 plus 649 species).
const MIN_BANK: usize = 650;

/// A little-endian `u16` at `at`, or 0 where the buffer ends.
fn u16_at(buf: &[u8], at: usize) -> u16 {
    buf.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

/// A little-endian `u32` at `at`, or 0 where the buffer ends.
fn u32_at(buf: &[u8], at: usize) -> u32 {
    buf.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The strings of one Gen 5 message file (`gen5Messages`): `sections` header, then the first
/// section's entries, each a length and an offset to a key-encrypted string; a `0xF100` first word
/// means the string is packed 9-bit characters.
///
/// Text control codes: `0xFFFF` ends the string, `0xFFFE` is a space, `0xF000` a variable name (the
/// string is dropped, as a name built from variables is no name to show). `0x246E` / `0x246D` (the
/// games' private ♀ / ♂) are left as they are; [`species_names`] replaces them.
pub fn decode_gen5_text(buf: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let sections = usize::from(u16_at(buf, 0));
    let count = usize::from(u16_at(buf, 2));
    if sections == 0 || sections * 4 + 12 > buf.len() {
        return out;
    }
    let section = u32_at(buf, 12) as usize;
    for i in 0..count {
        let entry = section + 4 + i * 8;
        if entry + 8 > buf.len() {
            break;
        }
        let offset = section + u32_at(buf, entry) as usize;
        let len = usize::from(u16_at(buf, entry + 4));
        if len == 0 || offset.saturating_add(len * 2) > buf.len() {
            out.push(String::new());
            continue;
        }
        // Each word is xored with a key that turns right before the previous one.
        let mut words = Vec::with_capacity(len);
        let mut key = u16_at(buf, offset + (len - 1) * 2) ^ 0xffff;
        for j in (0..len).rev() {
            words.push(u16_at(buf, offset + j * 2) ^ key);
            key = key.rotate_right(3);
        }
        words.reverse();
        // A compressed string: 9-bit characters, low bits first, all 16 bits of each word.
        if words.first() == Some(&0xf100) {
            let mut chars = Vec::new();
            let (mut acc, mut bits) = (0u32, 0u32);
            for &word in &words[1..] {
                acc |= u32::from(word) << bits;
                bits += 16;
                while bits >= 9 {
                    let c = acc & 0x1ff;
                    acc >>= 9;
                    bits -= 9;
                    chars.push(if c == 0x1ff { 0xffff } else { c as u16 });
                }
            }
            words = chars;
        }
        out.push(text_of(&words));
    }
    out
}

/// Encrypts one string for a Gen 5 message-bank entry `msg_id`, matching [`decode_gen5_text`]:
/// UTF-16 code units (a space is U+0020; `0xFFFE` is the game's line break and is never written)
/// and a `0xFFFF` terminator, each word XORed with a key that starts at
/// `((msg_id + 3) * 0x2983) & 0xFFFF` and rotates left by 3 before the next word. Returns the
/// encrypted words in storage order.
pub fn encode_gen5_text(msg_id: u16, text: &str) -> Result<Vec<u8>, String> {
    let mut words: Vec<u16> = Vec::with_capacity(text.len() + 1);
    for c in text.chars() {
        let code = u32::from(c);
        if code == 0xffff || code == 0xfffe || code == 0xf000 {
            return Err(format!("cannot encode U+{code:04X} in Gen 5 text"));
        }
        let code = u16::try_from(code)
            .map_err(|_| format!("cannot encode U+{code:04X} in Gen 5 text"))?;
        words.push(code);
    }
    words.push(0xffff);
    let mut key = ((u32::from(msg_id) + 3).wrapping_mul(0x2983) & 0xffff) as u16;
    let mut out = Vec::with_capacity(words.len() * 2);
    for word in words {
        out.extend_from_slice(&(word ^ key).to_le_bytes());
        key = key.rotate_left(3);
    }
    Ok(out)
}

/// Appends `texts` to a one-language Gen 5 text bank (the `/a/0/0/3` message-file format:
/// header, block size, entry table, strings) and returns the new bank and the message ids of the
/// appended entries (`old lineCount + i`). Refuses banks whose header is not the one-language
/// format, whose entry table or strings fall outside the block, or whose count would overflow.
pub fn append_gen5_text_bank(bank: &[u8], texts: &[&str]) -> Result<(Vec<u8>, Vec<u16>), String> {
    const HEADER_LEN: usize = 16;
    const BLOCK_SIZE_FIELD: usize = 4;
    const ENTRY_LEN: usize = 8;
    if bank.len() < HEADER_LEN {
        return Err("not a Gen 5 text bank: its header is cut off".into());
    }
    let lang_count = u16_at(bank, 0);
    let line_count = usize::from(u16_at(bank, 2));
    let lang_offset = u32_at(bank, 12) as usize;
    if lang_count != 1 || lang_offset != HEADER_LEN {
        return Err(format!(
            "not a one-language Gen 5 text bank: {lang_count} languages, language offset \
             {lang_offset}"
        ));
    }
    let block_size = u32_at(bank, lang_offset) as usize;
    let block_end = lang_offset
        .checked_add(block_size)
        .filter(|end| *end <= bank.len())
        .ok_or_else(|| {
            format!("damaged Gen 5 text bank: block of {block_size} bytes runs past the file")
        })?;
    let block = &bank[lang_offset..block_end];
    let table_end = BLOCK_SIZE_FIELD
        .checked_add(
            line_count
                .checked_mul(ENTRY_LEN)
                .ok_or("damaged Gen 5 text bank: too many entries")?,
        )
        .ok_or("damaged Gen 5 text bank: entry table too large")?;
    if block.len() < table_end {
        return Err(format!(
            "damaged Gen 5 text bank: entry table of {line_count} entries runs past the block"
        ));
    }
    let new_count = line_count
        .checked_add(texts.len())
        .filter(|count| *count <= usize::from(u16::MAX))
        .ok_or("too many entries for a Gen 5 text bank")?;
    let mut entries: Vec<(u32, u16, u16)> = Vec::with_capacity(line_count);
    let mut strings_end = table_end;
    for i in 0..line_count {
        let at = BLOCK_SIZE_FIELD + i * ENTRY_LEN;
        let offset = u32_at(block, at) as usize;
        let length = u16_at(block, at + 4);
        let reserved = u16_at(block, at + 6);
        if length > 0 {
            let end = offset
                .checked_add(usize::from(length) * 2)
                .ok_or_else(|| format!("damaged Gen 5 text bank: entry {i} string overflows"))?;
            if offset < table_end || end > block.len() {
                return Err(format!(
                    "damaged Gen 5 text bank: entry {i} string lies outside the block"
                ));
            }
            strings_end = strings_end.max(end);
        }
        entries.push((offset as u32, length, reserved));
    }
    let old_strings = &block[table_end..strings_end];
    let added_table = texts.len() * ENTRY_LEN;
    let new_table_end = table_end + added_table;
    let mut new_entries: Vec<(u32, u16, u16)> = Vec::with_capacity(new_count);
    for &(offset, length, reserved) in &entries {
        let shifted = if length == 0 && offset == 0 {
            0
        } else {
            offset
                .checked_add(added_table as u32)
                .ok_or("Gen 5 text bank entry offset overflows")?
        };
        new_entries.push((shifted, length, reserved));
    }
    let first_new = new_table_end + old_strings.len();
    let mut new_strings = Vec::new();
    let mut ids = Vec::with_capacity(texts.len());
    for (i, text) in texts.iter().enumerate() {
        let id = (line_count + i) as u16;
        let encoded = encode_gen5_text(id, text)?;
        let words = u16::try_from(encoded.len() / 2)
            .map_err(|_| "a Gen 5 text string is too long for a bank entry".to_string())?;
        let offset = u32::try_from(first_new + new_strings.len())
            .map_err(|_| "the Gen 5 text bank is too large".to_string())?;
        new_entries.push((offset, words, 0));
        new_strings.extend_from_slice(&encoded);
        ids.push(id);
    }
    let new_block_size = BLOCK_SIZE_FIELD + new_count * ENTRY_LEN + old_strings.len() + new_strings.len();
    let new_block_size = u32::try_from(new_block_size)
        .map_err(|_| "the Gen 5 text bank is too large".to_string())?;
    let mut out = Vec::with_capacity(lang_offset + new_block_size as usize);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(new_count as u16).to_le_bytes());
    out.extend_from_slice(&new_block_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(lang_offset as u32).to_le_bytes());
    out.extend_from_slice(&new_block_size.to_le_bytes());
    for (offset, length, reserved) in new_entries {
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&reserved.to_le_bytes());
    }
    out.extend_from_slice(old_strings);
    out.extend_from_slice(&new_strings);
    Ok((out, ids))
}

/// The text of one decoded string, with its control codes applied and its space collapsed.
fn text_of(words: &[u16]) -> String {
    let mut text = String::with_capacity(words.len());
    for &word in words {
        if word == 0xffff {
            break;
        }
        if word == 0xfffe {
            text.push(' ');
        } else if word == 0xf000 {
            // A name built from variables ("{player}'s {…}") isn't a name to show.
            text.clear();
            break;
        } else if let Some(c) =
            char::from_u32(u32::from(word)).filter(|_| (0x20..0xd800).contains(&word))
        {
            // The games' printable range; anything else (a surrogate) is no character to show.
            text.push(c);
        }
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// The raw bytes of a NARC's subfiles.
pub fn narc_files(narc: &[u8]) -> Result<Vec<&[u8]>, String> {
    Ok(narc_ranges(narc)?
        .into_iter()
        .map(|range: Range<usize>| &narc[range])
        .collect())
}

/// The byte ranges of a NARC's subfiles inside it.
fn narc_ranges(narc: &[u8]) -> Result<Vec<Range<usize>>, String> {
    if u32_at(narc, 0) != 0x4352_414e {
        return Err("not a NARC archive".into());
    }
    let mut at = usize::from(u16_at(narc, 0x0c));
    let (mut fat, mut image) = (None, None);
    while at + 8 <= narc.len() {
        let magic = u32_at(narc, at);
        let size = u32_at(narc, at + 4) as usize;
        if magic == 0x4641_5442 {
            fat = Some(at); // "BTAF": the subfile table
        }
        if magic == 0x4649_4d47 {
            image = Some(at); // "GMIF": the subfile data
        }
        if size < 8 {
            break; // a damaged block size would loop for ever
        }
        at += size;
    }
    let fat = fat.ok_or("damaged NARC: no BTAF block")?;
    let image = image.ok_or("damaged NARC: no GMIF block")?;
    if fat + 12 > narc.len() {
        return Err("damaged NARC: the BTAF block runs past its end".into());
    }
    let count = (u32_at(narc, fat + 8) as usize).min((narc.len() - fat) / 8);
    let base = image + 8;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        // Out-of-range entries come out empty, as the JS `subarray` clamps them.
        let from = (base + u32_at(narc, fat + 12 + i * 8) as usize).min(narc.len());
        let to = (base + u32_at(narc, fat + 16 + i * 8) as usize).min(narc.len());
        out.push(from..from.max(to));
    }
    Ok(out)
}

/// One file of the ROM's file system by its path (`ndsFile`, e.g. `"a/0/0/2"`), or `None`.
pub fn nds_file<'a>(rom: &'a [u8], path: &str) -> Result<Option<&'a [u8]>, String> {
    let Some(file) = nds_rom_file(rom, path)? else {
        return Ok(None);
    };
    Ok(rom.get(file.start..file.end).filter(|file| !file.is_empty()))
}

/// Where a file of the ROM's file system sits: its id, the offset of its FAT entry and its byte
/// range in the image.
pub(crate) struct NdsRomFile {
    pub id: usize,
    pub fat_at: usize,
    pub start: usize,
    pub end: usize,
}

/// The file at `path` in the ROM's file system (`ndsFile`), with its id and its FAT entry, or
/// `None` when the file system has no such file.
pub(crate) fn nds_rom_file(rom: &[u8], path: &str) -> Result<Option<NdsRomFile>, String> {
    let header = nds_header(rom, rom.len())?;
    let fnt = &rom[header.fnt.0..header.fnt.0 + header.fnt.1];
    let fat = &rom[header.fat.0..header.fat.0 + header.fat.1];
    let Some(id) = find_path(fnt, path)? else {
        return Ok(None);
    };
    let Some((start, end)) = fat_entry(fat, id) else {
        return Ok(None);
    };
    Ok(Some(NdsRomFile { id, fat_at: header.fat.0 + id * 8, start, end }))
}

/// The file allocation table's offset and size in the ROM image.
pub(crate) fn nds_fat(rom: &[u8]) -> Result<(usize, usize), String> {
    Ok(nds_header(rom, rom.len())?.fat)
}

/// The parts of an NDS header the file system lives in: the name table and the file table.
struct NdsHeader {
    fnt: (usize, usize),
    fat: (usize, usize),
}

/// Reads the file system's place and size out of an NDS header (`ndsHeader`), failing closed on a
/// file without a usable one.
fn nds_header(header: &[u8], rom_len: usize) -> Result<NdsHeader, String> {
    if header.len() < 0x50 {
        return Err("not a DS ROM: its header is cut off".into());
    }
    let fnt = (u32_at(header, 0x40) as usize, u32_at(header, 0x44) as usize);
    let fat = (u32_at(header, 0x48) as usize, u32_at(header, 0x4c) as usize);
    let inside = |(at, len): (usize, usize)| {
        at >= 0x200 && at.checked_add(len).is_some_and(|end| end <= rom_len)
    };
    if !inside(fnt) || !inside(fat) || fnt.1 < 8 {
        return Err("not a DS file system".into());
    }
    Ok(NdsHeader { fnt, fat })
}

/// Where a file sits in the ROM, by its id (`FAT` entry), or `None`.
fn fat_entry(fat: &[u8], id: usize) -> Option<(usize, usize)> {
    let at = id.checked_mul(8)?;
    if at + 8 > fat.len() {
        return None;
    }
    Some((u32_at(fat, at) as usize, u32_at(fat, at + 4) as usize))
}

/// The id of the file at `want`, out of the name table (`listNdsFiles`' directory walk), or `None`.
fn find_path(fnt: &[u8], want: &str) -> Result<Option<usize>, String> {
    if fnt.len() < 8 {
        return Err("not a DS file system".into());
    }
    let (mut seen, mut entries, mut found) = (Vec::new(), 0usize, None);
    walk_dir(fnt, 0xf000, "", 0, &mut seen, &mut entries, want, &mut found);
    Ok(found)
}

/// Walks one directory of the name table: every entry is a length byte (0x80 for a directory) and
/// its name, a directory then its own id, a file taking the next file id of the block.
#[allow(clippy::too_many_arguments)]
fn walk_dir(
    fnt: &[u8],
    dir_id: usize,
    prefix: &str,
    depth: usize,
    seen: &mut Vec<usize>,
    entries: &mut usize,
    want: &str,
    found: &mut Option<usize>,
) {
    let slot = (dir_id & 0xfff) * 8;
    if depth > 32 || seen.contains(&dir_id) || slot + 8 > fnt.len() {
        return;
    }
    seen.push(dir_id);
    let mut at = u32_at(fnt, slot) as usize;
    let mut file_id = usize::from(u16_at(fnt, slot + 4));
    while at < fnt.len() && *entries < 65536 {
        *entries += 1;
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
        path.push_str(&latin1(&fnt[at..at + name_len]));
        at += name_len;
        if is_dir {
            let sub = usize::from(u16_at(fnt, at));
            at += 2;
            path.push('/');
            // Only descend into what can still lead to what is looked for.
            if want.starts_with(&path) {
                walk_dir(fnt, sub, &path, depth + 1, seen, entries, want, found);
            }
        } else if path == want {
            *found = Some(file_id);
            return;
        } else {
            file_id += 1;
        }
    }
}

/// A name of the file system as the games store it: one Latin-1 character per byte.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// The species names of a Gen 5 ROM, index = species number (`gen5Species`' name bank).
///
/// Entry 0 is the bank's first entry (the games leave a placeholder there), 1–649 are the retail
/// species and the rest the hack's own; trailing empty entries are dropped. ♀ and ♂ are restored
/// from the games' private characters.
pub fn species_names(rom: &[u8]) -> Result<Vec<String>, String> {
    let archive = nds_file(rom, SPECIES_NARC)?.ok_or_else(|| format!("no {SPECIES_NARC} in the ROM"))?;
    names_of(archive)
}

/// [`species_names`] reading only the header, the FNT, the FAT and `a/0/0/2` out of a ROM file –
/// a Gen 5 ROM is 512 MB, the names a few MB.
pub fn species_names_from_file(path: &Path) -> Result<Vec<String>, String> {
    let archive = nds_file_from_path(path, SPECIES_NARC)?;
    names_of(&archive)
}

/// The bytes of one file of the ROM's file system at `path`, by its path (`ndsFile`, e.g.
/// `"a/0/0/2"`), reading only the header, the FNT, the FAT and that file.
pub(crate) fn nds_file_from_path(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = file
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    let len = usize::try_from(len).map_err(|_| format!("{}: too big", path.display()))?;
    let header = read_at(&mut file, 0, len.min(0x50))?;
    let header = nds_header(&header, len).map_err(|e| format!("{}: {e}", path.display()))?;
    // A file system larger than 16 MB is no DS file system (the games' are some KB).
    const FS_MAX: usize = 16 << 20;
    if header.fnt.1 > FS_MAX || header.fat.1 > FS_MAX {
        return Err(format!("{}: not a DS file system", path.display()));
    }
    let fnt = read_at(&mut file, header.fnt.0, header.fnt.1)?;
    let fat = read_at(&mut file, header.fat.0, header.fat.1)?;
    let id = find_path(&fnt, name)?.ok_or_else(|| format!("no {name} in the ROM"))?;
    let (start, end) = fat_entry(&fat, id).ok_or_else(|| format!("{name} is not in the FAT"))?;
    if end <= start || end > len {
        return Err(format!("{name} runs past the ROM"));
    }
    read_at(&mut file, start, end - start)
}

/// Reads `len` bytes of a file at `at`.
fn read_at(file: &mut File, at: usize, len: usize) -> Result<Vec<u8>, String> {
    file.seek(SeekFrom::Start(at as u64))
        .map_err(|e| format!("seek to {at}: {e}"))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)
        .map_err(|e| format!("read {len} bytes at {at}: {e}"))?;
    Ok(buf)
}

/// The first bank of `a/0/0/2` that is the species names, with its trailing blanks dropped.
fn names_of(archive: &[u8]) -> Result<Vec<String>, String> {
    for bank in narc_files(archive)? {
        let names: Vec<String> = decode_gen5_text(bank)
            .into_iter()
            .map(restore_gender)
            .collect();
        if !is_species_bank(&names) {
            continue;
        }
        let mut names = names;
        while names.len() > MIN_BANK && names.last().is_some_and(String::is_empty) {
            names.pop();
        }
        return Ok(names);
    }
    Err(format!("no species-name bank in {SPECIES_NARC}"))
}

/// The games' private ♀ and ♂ characters, as the names are shown (`gen5Species` does the same).
fn restore_gender(name: String) -> String {
    name.replace('\u{246e}', "♀").replace('\u{246d}', "♂")
}

/// The species numbers whose name tells a bank is the species names, with the spellings every
/// language the games came out in uses for them (the numbers a hack is least likely to rename).
const SPECIES_ANCHORS: &[(usize, &[&str])] = &[
    (1, &["BULBASAUR", "BISASAM", "BULBIZARRE"]),
    (4, &["CHARMANDER", "GLUMANDA", "SALAMECHE"]),
    (6, &["CHARIZARD", "GLURAK", "DRACAUFEU"]),
    (7, &["SQUIRTLE", "SCHIGGY", "CARAPUCE"]),
    (25, &["PIKACHU"]),
    (95, &["ONIX"]),
    (133, &["EEVEE", "EVOLI"]),
    (150, &["MEWTWO", "MEWTU"]),
    (151, &["MEW"]),
    (172, &["PICHU"]),
    (175, &["TOGEPI"]),
    (233, &["PORYGON2"]),
];

/// Is this bank the species names? Every anchor number holds its Pokémon's name – the retail
/// numbering, in the language the ROM was translated to (fail closed: a bank that renamed most of
/// them, an item list or a message list, maps nothing).
fn is_species_bank(names: &[String]) -> bool {
    names.len() >= MIN_BANK
        && SPECIES_ANCHORS.iter().all(|(id, spellings)| {
            names.get(*id).is_some_and(|name| {
                let key = name_key(name);
                spellings.contains(&key.as_str())
            })
        })
}

/// The table `port::party5` needs to read a hack's team (souldew's `sp5`, `LiveTables.withSpecies`):
/// `{"map": [game number → National Dex, 0 for a slot with no Pokémon], "fake": {"<number>": "<name>"}
/// | null, "max": <highest species number>, "items": [item number → name] | null}`.
///
/// `map[0]` is 0 and `map` runs to `max`; a number the National Dex has no name for is 0 there and
/// its own name in `fake` (`null` when there are none). `items` is `null` for a retail ROM, whose
/// item numbers are the app's own; a hack that renumbered its items has the names of its text.
pub fn species_table(rom_path: &Path) -> Result<Value, String> {
    let (names, items) = species_and_items_from_file(rom_path)?;
    species_table_from_names_and_items(&names, items.as_deref())
}

/// The species names and the item names of a Gen 5 ROM out of one read of `a/0/0/2`, the archive
/// both lists live in (a few MB, against the ROM's 512 MB).
pub fn species_and_items_from_file(path: &Path) -> Result<(Vec<String>, Option<Vec<String>>), String> {
    let archive = nds_file_from_path(path, SPECIES_NARC)?;
    Ok((names_of(&archive)?, item_names_of(&archive)?))
}

/// [`species_table`] over an already decoded name bank.
pub fn species_table_from_names(names: &[String]) -> Result<Value, String> {
    species_table_from_names_and_items(names, None)
}

/// [`species_table_from_names`] with the hack's own item names (`sp5.items`): `None` for a retail
/// ROM, whose numbers are the app's own.
pub fn species_table_from_names_and_items(
    names: &[String],
    items: Option<&[String]>,
) -> Result<Value, String> {
    if names.len() < 2 {
        return Err("no species names to map".into());
    }
    let dex = dex_keys();
    let mut map: Vec<Value> = Vec::with_capacity(names.len());
    map.push(json!(0));
    let mut fake = Map::new();
    for (id, name) in names.iter().enumerate().skip(1) {
        // Egg, Bad Egg and the blank slots behind the species are no Pokémon.
        let source = if id > RETAIL_MAX && is_egg_slot(name) {
            ""
        } else {
            name.as_str()
        };
        let key = name_key(source);
        let number = if key.is_empty() {
            0
        } else if id <= RETAIL_MAX {
            id // the retail games keep the National Dex number in the Pokémon's data
        } else {
            dex.lookup(&key) // a hack's own numbering, read by the name
        };
        if number == 0 && !key.is_empty() {
            fake.insert(id.to_string(), json!(name));
        }
        map.push(json!(number));
    }
    let fake = if fake.is_empty() {
        Value::Null
    } else {
        Value::Object(fake)
    };
    let items = items.map_or(Value::Null, |items| json!(items));
    Ok(json!({ "map": map, "fake": fake, "max": names.len() - 1, "items": items }))
}

/// The item names of a Gen 5 hack, index = item number (souldew's `gen5ItemNames`), or `None` when
/// the ROM keeps the retail items (639 of them: the app's own numbers already).
pub fn item_names(rom: &[u8]) -> Result<Option<Vec<String>>, String> {
    let archive =
        nds_file(rom, SPECIES_NARC)?.ok_or_else(|| format!("no {SPECIES_NARC} in the ROM"))?;
    item_names_of(archive)
}

/// The smallest bank taken as an item list: the retail games' 639 items are the app's own numbers.
const MIN_ITEM_BANK: usize = 640;

/// The first four items of a Gen 5 item list, in the games' order (Master, Ultra, Great and Poké
/// Ball), in every language the games came out in – a translated hack writes "Ultraball".
const ITEM_ANCHORS: &[&[&str]] = &[
    &["MASTERBALL", "MEISTERBALL"],
    &["ULTRABALL", "HYPERBALL"],
    &["GREATBALL", "SUPERBALL", "MEGABALL"],
    &["POKEBALL"],
];

/// Is this bank the hack's item names? Its items 1–4 are the balls and it has more entries than a
/// retail game's 639 (souldew's `gen5ItemNames`, fail closed: a species or message list names no
/// balls, and a bank that renumbered the balls is no item list to trust either).
fn is_item_bank(names: &[String]) -> bool {
    names.len() >= MIN_ITEM_BANK
        && ITEM_ANCHORS.iter().enumerate().all(|(i, spellings)| {
            names.get(i + 1).is_some_and(|name| {
                let key = name_key(name);
                spellings.contains(&key.as_str())
            })
        })
}

/// The first bank of `a/0/0/2` that is the item names, with its trailing blanks dropped – as
/// souldew's `gen5ItemNames`, which also takes a bank only when it stays above 639 entries (a
/// damaged archive is an error here, where the JS returns `null`).
fn item_names_of(archive: &[u8]) -> Result<Option<Vec<String>>, String> {
    for bank in narc_files(archive)? {
        let mut names = decode_gen5_text(bank);
        if !is_item_bank(&names) {
            continue;
        }
        while names.last().is_some_and(String::is_empty) {
            names.pop();
        }
        return Ok((names.len() >= MIN_ITEM_BANK).then_some(names));
    }
    Ok(None)
}

/// The longest entry a bank of names holds: a description bank has sentences, which run past it (the
/// games' longest move name is 15 characters, the longest ability name 16).
const MAX_NAME_LEN: usize = 24;
/// The retail Gen 5 games name 164 abilities; their bank has a placeholder entry before them.
const MIN_ABILITY_BANK: usize = 165;

/// Every bank of the text archive that reads as a numbered list of names: a placeholder in slot 0 and
/// no entry longer than a name. The archive holds the games' whole text, descriptions included, so the
/// banks that are lists of names are the ones that *stay* short.
fn name_banks(rom: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let archive = nds_file(rom, SPECIES_NARC)?.ok_or_else(|| format!("no {SPECIES_NARC} in the ROM"))?;
    Ok(narc_files(archive)?
        .into_iter()
        .map(decode_gen5_text)
        .filter(|bank| is_name_bank(bank))
        .collect())
}

/// Is this bank a numbered list of names? Slot 0 is the placeholder the games leave there ("-----",
/// "---", "-") and every entry is short – a bank of sentences is no list of names.
fn is_name_bank(bank: &[String]) -> bool {
    bank.first().is_some_and(|name| is_placeholder(name))
        && bank
            .iter()
            .all(|name| !name.is_empty() && name.len() <= MAX_NAME_LEN)
}

/// A placeholder entry: nothing but dashes (`"-----"`, `"---"`, `"-"`, the games' "no name here").
pub(crate) fn is_placeholder(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c == '-')
}

/// The bank a numbered list needs, out of the archive's name banks: the *smallest* bank that covers
/// `need` numbers and is not one of `skip`.
///
/// A game's own list has one entry per number it names, so the bank that fits them most tightly is that
/// list: the species names (650+ entries) and the moves (920 here) are longer than a retail game's 165
/// abilities, and a hack's own bank is longer than the numbers its personal data uses.
fn pick_name_bank<'a>(
    banks: &'a [Vec<String>],
    need: usize,
    skip: &[&Vec<String>],
) -> Option<&'a Vec<String>> {
    banks
        .iter()
        .filter(|bank| bank.len() >= need)
        .filter(|bank| !skip.iter().any(|listed| same_names(bank, listed)))
        .min_by_key(|bank| bank.len())
}

/// Are these two banks the same list of names (a copy of one list in another table, another language's
/// copy aside)? The comparison folds case and spacing, as [`name_key`] does.
fn same_names(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| name_key(x) == name_key(y))
}

/// The ROM's own move names, index = move number (`a/0/0/2`: Boundless' bank has 920 entries, the
/// retail games' 560), picked by the number of moves its move data names ([`crate::moves`]).
pub fn move_names(rom: &[u8], need: usize) -> Result<Vec<String>, String> {
    let banks = name_banks(rom)?;
    pick_name_bank(&banks, need.max(1), &[])
        .cloned()
        .ok_or_else(|| format!("no bank of {need} move names in {SPECIES_NARC}"))
}

/// The ROM's own ability names, index = the game's ability number (`a/0/0/2`: Boundless' bank has
/// 414 entries, the retail games' 165). `need` is one past the highest ability number the ROM's
/// personal data uses: the bank has to cover every ability a Pokémon can have.
///
/// The species names and the move names are lists of names too – and longer than a retail game's
/// abilities – so the banks that repeat them are left out (a hack that renumbered its Pokémon *most* of
/// the way is the one a bank of names is still a guess for: fail closed, no names).
pub fn ability_names(rom: &[u8], need: usize) -> Result<Vec<String>, String> {
    let banks = name_banks(rom)?;
    let species = banks.iter().find(|bank| is_species_bank(bank));
    let skip: Vec<&Vec<String>> = species.into_iter().collect();
    pick_name_bank(&banks, MIN_ABILITY_BANK.max(need), &skip)
        .cloned()
        .ok_or_else(|| format!("no bank of ability names in {SPECIES_NARC}"))
}

/// The National Dex name keys the table looks a hack's names up in.
struct Dex {
    /// Every language's name key → its National Dex number (English first, first one wins).
    by_key: HashMap<&'static str, usize>,
    /// The keys longer than the ten-letter field the abbreviation rule works on.
    longer: Vec<(&'static str, usize)>,
}

impl Dex {
    /// The National Dex number a hack's name stands for (`byKey` → `abbreviated` → `form` →
    /// `formWord`), or 0 for a name no Pokémon has.
    fn lookup(&self, key: &str) -> usize {
        if let Some(&id) = self.by_key.get(key) {
            return id;
        }
        for id in [self.abbreviated(key), self.form(key)] {
            if id != 0 {
                return id;
            }
        }
        self.form_word(key).unwrap_or(0)
    }

    fn number(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied()
    }

    /// The candidates: the keys at least as long as `key`, starting the same, that have `key`'s
    /// letters in that order – a name that fills the field may be a shortened longer one.
    fn candidates(&self, key: &str) -> BTreeSet<usize> {
        let Some(first) = key.get(..1) else {
            return BTreeSet::new();
        };
        self.longer
            .iter()
            .filter(|(long, _)| {
                long.starts_with(first) && long.len() > key.len() && in_order(key, long)
            })
            .map(|(_, id)| *id)
            .collect()
    }

    /// A shortened name that fits exactly one longer one ("Fletchindr" is Fletchinder).
    fn abbreviated(&self, key: &str) -> usize {
        if key.len() < 10 {
            return 0;
        }
        let hits = self.candidates(key);
        if hits.len() == 1 {
            hits.into_iter().next().unwrap_or(0)
        } else {
            0
        }
    }

    /// Complete FireRed Upgrade names Unown's forms ("UnownB", "Unown?"): they are Unown.
    fn form(&self, key: &str) -> usize {
        let Some(unown) = self.number("UNOWN") else {
            return 0;
        };
        let letters = key.as_bytes();
        if letters.len() == 6 && key.starts_with("UNOWN") && letters[5].is_ascii_uppercase() {
            unown
        } else {
            0
        }
    }

    /// A form named in front of or behind its species ("Mega Charizard", "VulpixAlola") is that
    /// species.
    fn form_word(&self, key: &str) -> Option<usize> {
        let (word, rest) = match form_prefix(key) {
            Some((word, rest)) => (Some(word), rest),
            None => {
                let (species, _word) = form_suffix(key)?;
                (None, species)
            }
        };
        let mut rest = rest;
        // A Mega's X or Y is not part of the name it describes.
        if word == Some("MEGA")
            && rest.len() >= 5
            && (rest.ends_with('X') || rest.ends_with('Y'))
            && self.number(rest).is_none()
        {
            rest = &rest[..rest.len() - 1];
        }
        if rest.len() < 4 {
            return None;
        }
        let hits: BTreeSet<usize> = match self.number(rest) {
            Some(id) => [id].into_iter().collect(),
            None if key.len() >= 10 && rest.len() >= 5 => self.candidates(rest),
            None => BTreeSet::new(),
        };
        if hits.len() == 1 {
            hits.into_iter().next()
        } else {
            None
        }
    }
}

/// [`DEX_KEYS`] parsed once into the map the table looks names up in.
fn dex_keys() -> &'static Dex {
    static DEX: OnceLock<Dex> = OnceLock::new();
    DEX.get_or_init(|| {
        let mut dex = Dex {
            by_key: HashMap::new(),
            longer: Vec::new(),
        };
        for line in DEX_KEYS.lines() {
            let Some((id, key)) = line.trim().split_once(' ') else {
                continue;
            };
            let Ok(id) = id.parse::<usize>() else {
                continue;
            };
            if key.is_empty() {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = dex.by_key.entry(key) {
                slot.insert(id);
                if key.len() > 10 {
                    dex.longer.push((key, id));
                }
            }
        }
        dex
    })
}

/// The form words the games name a form with, longest spelling first and in souldew's order: in
/// front of a name (`^(MEGA|PRIMAL|ALOLAN?|…)`).
const FORM_PREFIXES: &[&[&str]] = &[
    &["MEGA"],
    &["PRIMAL"],
    &["ALOLAN", "ALOLA", "ALOL"],
    &["GALARIAN", "GALAR"],
    &["HISUIAN", "HISUI"],
    &["PALDEAN", "PALDEA"],
];

/// The same words behind a name (`^(.+?)(MEGA[XY]?|PRIMAL|ALOLAN?|…)$`), which a Mega's X or Y
/// belongs to.
const FORM_SUFFIXES: &[&[&str]] = &[
    &["MEGA", "MEGAX", "MEGAY"],
    &["PRIMAL"],
    &["ALOLAN", "ALOLA", "ALOL"],
    &["GALARIAN", "GALAR"],
    &["HISUIAN", "HISUI"],
    &["PALDEAN", "PALDEA"],
];

/// The form word `key` starts with, with the rest of it.
fn form_prefix(key: &str) -> Option<(&'static str, &str)> {
    FORM_PREFIXES.iter().find_map(|spellings| {
        spellings.iter().find_map(|word| {
            key.strip_prefix(word)
                .filter(|rest| !rest.is_empty())
                .map(|rest| (*word, rest))
        })
    })
}

/// The shortest head of `key` that leaves a form word behind it, with that word.
fn form_suffix(key: &str) -> Option<(&str, &'static str)> {
    (1..key.len()).find_map(|split| {
        let tail = key.get(split..)?;
        let word = FORM_SUFFIXES
            .iter()
            .find_map(|spellings| spellings.iter().find(|word| **word == tail).copied())?;
        Some((key.get(..split)?, word))
    })
}

/// Are the letters of `short` in `long`, in that order?
fn in_order(short: &str, long: &str) -> bool {
    let short = short.as_bytes();
    let mut j = 0;
    for &letter in long.as_bytes() {
        if j < short.len() && letter == short[j] {
            j += 1;
        }
    }
    j == short.len()
}

/// Egg and Bad Egg are no Pokémon (`/^(egg|bad egg)$/i`, as souldew writes it).
fn is_egg_slot(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.eq_ignore_ascii_case("egg") || trimmed.eq_ignore_ascii_case("bad egg")
}

/// A name as the table compares it (`nameKey`): uppercase, ♀ / ♂ as F / M, accents folded to their
/// letter ("Flabébé" → `FLABEBE`, ß → `SS`), everything else but ASCII letters and digits dropped.
pub fn name_key(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '♀' => key.push('F'),
            '♂' => key.push('M'),
            'a'..='z' | 'A'..='Z' | '0'..='9' => key.push(c.to_ascii_uppercase()),
            '\u{80}'..='\u{24f}' => key.push_str(deaccent(c)),
            _ => {}
        }
    }
    key
}

/// The letters a precomposed accented character folds to – its `NFD` decomposition with the marks
/// dropped, in uppercase, as souldew's `nameKey` leaves them: "é" → "E", "ß" → "SS", and "" for
/// the letters with no decomposition ("ø", "×", the ligatures), which the fold drops.
fn deaccent(c: char) -> &'static str {
    match c {
        '\u{c0}'..='\u{c5}' => "A",
        '\u{c7}' => "C",
        '\u{c8}'..='\u{cb}' => "E",
        '\u{cc}'..='\u{cf}' => "I",
        '\u{d1}' => "N",
        '\u{d2}'..='\u{d6}' => "O",
        '\u{d9}'..='\u{dc}' => "U",
        '\u{dd}' => "Y",
        '\u{df}' => "SS",
        '\u{e0}'..='\u{e5}' => "A",
        '\u{e7}' => "C",
        '\u{e8}'..='\u{eb}' => "E",
        '\u{ec}'..='\u{ef}' => "I",
        '\u{f1}' => "N",
        '\u{f2}'..='\u{f6}' => "O",
        '\u{f9}'..='\u{fc}' => "U",
        '\u{fd}' => "Y",
        '\u{ff}' => "Y",
        '\u{100}'..='\u{105}' => "A",
        '\u{106}'..='\u{10d}' => "C",
        '\u{10e}'..='\u{10f}' => "D",
        '\u{112}'..='\u{11b}' => "E",
        '\u{11c}'..='\u{123}' => "G",
        '\u{124}'..='\u{125}' => "H",
        '\u{128}'..='\u{131}' => "I",
        '\u{134}'..='\u{135}' => "J",
        '\u{136}'..='\u{137}' => "K",
        '\u{139}'..='\u{13e}' => "L",
        '\u{143}'..='\u{149}' => "N",
        '\u{14c}'..='\u{151}' => "O",
        '\u{154}'..='\u{159}' => "R",
        '\u{15a}'..='\u{161}' => "S",
        '\u{162}'..='\u{165}' => "T",
        '\u{168}'..='\u{173}' => "U",
        '\u{174}'..='\u{175}' => "W",
        '\u{176}'..='\u{178}' => "Y",
        '\u{179}'..='\u{17e}' => "Z",
        '\u{17f}' => "S",
        '\u{1a0}'..='\u{1a1}' => "O",
        '\u{1af}'..='\u{1b0}' => "U",
        '\u{1cd}'..='\u{1ce}' => "A",
        '\u{1cf}'..='\u{1d0}' => "I",
        '\u{1d1}'..='\u{1d2}' => "O",
        '\u{1d3}'..='\u{1dc}' => "U",
        '\u{1de}'..='\u{1e1}' => "A",
        '\u{1e6}'..='\u{1e7}' => "G",
        '\u{1e8}'..='\u{1e9}' => "K",
        '\u{1ea}'..='\u{1ed}' => "O",
        '\u{1f0}' => "J",
        '\u{1f4}'..='\u{1f5}' => "G",
        '\u{1f8}'..='\u{1f9}' => "N",
        '\u{1fa}'..='\u{1fb}' => "A",
        '\u{200}'..='\u{203}' => "A",
        '\u{204}'..='\u{207}' => "E",
        '\u{208}'..='\u{20b}' => "I",
        '\u{20c}'..='\u{20f}' => "O",
        '\u{210}'..='\u{213}' => "R",
        '\u{214}'..='\u{217}' => "U",
        '\u{218}'..='\u{219}' => "S",
        '\u{21a}'..='\u{21b}' => "T",
        '\u{21e}'..='\u{21f}' => "H",
        '\u{226}'..='\u{227}' => "A",
        '\u{228}'..='\u{229}' => "E",
        '\u{22a}'..='\u{231}' => "O",
        '\u{232}'..='\u{233}' => "Y",
        _ => "",
    }
}

/// The National Dex name keys of every language the games came out in, one per line as
/// `<number> <key>`, in the order souldew's `gen3SpeciesMap` builds its map (English first, so an
/// earlier language's spelling wins). Generated from `data/source/pokeapi.json` (`names.en`, `de`,
/// `fr`, `es`, `it`) through [`name_key`].
const DEX_KEYS: &str = "
1 BULBASAUR
2 IVYSAUR
3 VENUSAUR
4 CHARMANDER
5 CHARMELEON
6 CHARIZARD
7 SQUIRTLE
8 WARTORTLE
9 BLASTOISE
10 CATERPIE
11 METAPOD
12 BUTTERFREE
13 WEEDLE
14 KAKUNA
15 BEEDRILL
16 PIDGEY
17 PIDGEOTTO
18 PIDGEOT
19 RATTATA
20 RATICATE
21 SPEAROW
22 FEAROW
23 EKANS
24 ARBOK
25 PIKACHU
26 RAICHU
27 SANDSHREW
28 SANDSLASH
29 NIDORANF
30 NIDORINA
31 NIDOQUEEN
32 NIDORANM
33 NIDORINO
34 NIDOKING
35 CLEFAIRY
36 CLEFABLE
37 VULPIX
38 NINETALES
39 JIGGLYPUFF
40 WIGGLYTUFF
41 ZUBAT
42 GOLBAT
43 ODDISH
44 GLOOM
45 VILEPLUME
46 PARAS
47 PARASECT
48 VENONAT
49 VENOMOTH
50 DIGLETT
51 DUGTRIO
52 MEOWTH
53 PERSIAN
54 PSYDUCK
55 GOLDUCK
56 MANKEY
57 PRIMEAPE
58 GROWLITHE
59 ARCANINE
60 POLIWAG
61 POLIWHIRL
62 POLIWRATH
63 ABRA
64 KADABRA
65 ALAKAZAM
66 MACHOP
67 MACHOKE
68 MACHAMP
69 BELLSPROUT
70 WEEPINBELL
71 VICTREEBEL
72 TENTACOOL
73 TENTACRUEL
74 GEODUDE
75 GRAVELER
76 GOLEM
77 PONYTA
78 RAPIDASH
79 SLOWPOKE
80 SLOWBRO
81 MAGNEMITE
82 MAGNETON
83 FARFETCHD
84 DODUO
85 DODRIO
86 SEEL
87 DEWGONG
88 GRIMER
89 MUK
90 SHELLDER
91 CLOYSTER
92 GASTLY
93 HAUNTER
94 GENGAR
95 ONIX
96 DROWZEE
97 HYPNO
98 KRABBY
99 KINGLER
100 VOLTORB
101 ELECTRODE
102 EXEGGCUTE
103 EXEGGUTOR
104 CUBONE
105 MAROWAK
106 HITMONLEE
107 HITMONCHAN
108 LICKITUNG
109 KOFFING
110 WEEZING
111 RHYHORN
112 RHYDON
113 CHANSEY
114 TANGELA
115 KANGASKHAN
116 HORSEA
117 SEADRA
118 GOLDEEN
119 SEAKING
120 STARYU
121 STARMIE
122 MRMIME
123 SCYTHER
124 JYNX
125 ELECTABUZZ
126 MAGMAR
127 PINSIR
128 TAUROS
129 MAGIKARP
130 GYARADOS
131 LAPRAS
132 DITTO
133 EEVEE
134 VAPOREON
135 JOLTEON
136 FLAREON
137 PORYGON
138 OMANYTE
139 OMASTAR
140 KABUTO
141 KABUTOPS
142 AERODACTYL
143 SNORLAX
144 ARTICUNO
145 ZAPDOS
146 MOLTRES
147 DRATINI
148 DRAGONAIR
149 DRAGONITE
150 MEWTWO
151 MEW
152 CHIKORITA
153 BAYLEEF
154 MEGANIUM
155 CYNDAQUIL
156 QUILAVA
157 TYPHLOSION
158 TOTODILE
159 CROCONAW
160 FERALIGATR
161 SENTRET
162 FURRET
163 HOOTHOOT
164 NOCTOWL
165 LEDYBA
166 LEDIAN
167 SPINARAK
168 ARIADOS
169 CROBAT
170 CHINCHOU
171 LANTURN
172 PICHU
173 CLEFFA
174 IGGLYBUFF
175 TOGEPI
176 TOGETIC
177 NATU
178 XATU
179 MAREEP
180 FLAAFFY
181 AMPHAROS
182 BELLOSSOM
183 MARILL
184 AZUMARILL
185 SUDOWOODO
186 POLITOED
187 HOPPIP
188 SKIPLOOM
189 JUMPLUFF
190 AIPOM
191 SUNKERN
192 SUNFLORA
193 YANMA
194 WOOPER
195 QUAGSIRE
196 ESPEON
197 UMBREON
198 MURKROW
199 SLOWKING
200 MISDREAVUS
201 UNOWN
202 WOBBUFFET
203 GIRAFARIG
204 PINECO
205 FORRETRESS
206 DUNSPARCE
207 GLIGAR
208 STEELIX
209 SNUBBULL
210 GRANBULL
211 QWILFISH
212 SCIZOR
213 SHUCKLE
214 HERACROSS
215 SNEASEL
216 TEDDIURSA
217 URSARING
218 SLUGMA
219 MAGCARGO
220 SWINUB
221 PILOSWINE
222 CORSOLA
223 REMORAID
224 OCTILLERY
225 DELIBIRD
226 MANTINE
227 SKARMORY
228 HOUNDOUR
229 HOUNDOOM
230 KINGDRA
231 PHANPY
232 DONPHAN
233 PORYGON2
234 STANTLER
235 SMEARGLE
236 TYROGUE
237 HITMONTOP
238 SMOOCHUM
239 ELEKID
240 MAGBY
241 MILTANK
242 BLISSEY
243 RAIKOU
244 ENTEI
245 SUICUNE
246 LARVITAR
247 PUPITAR
248 TYRANITAR
249 LUGIA
250 HOOH
251 CELEBI
252 TREECKO
253 GROVYLE
254 SCEPTILE
255 TORCHIC
256 COMBUSKEN
257 BLAZIKEN
258 MUDKIP
259 MARSHTOMP
260 SWAMPERT
261 POOCHYENA
262 MIGHTYENA
263 ZIGZAGOON
264 LINOONE
265 WURMPLE
266 SILCOON
267 BEAUTIFLY
268 CASCOON
269 DUSTOX
270 LOTAD
271 LOMBRE
272 LUDICOLO
273 SEEDOT
274 NUZLEAF
275 SHIFTRY
276 TAILLOW
277 SWELLOW
278 WINGULL
279 PELIPPER
280 RALTS
281 KIRLIA
282 GARDEVOIR
283 SURSKIT
284 MASQUERAIN
285 SHROOMISH
286 BRELOOM
287 SLAKOTH
288 VIGOROTH
289 SLAKING
290 NINCADA
291 NINJASK
292 SHEDINJA
293 WHISMUR
294 LOUDRED
295 EXPLOUD
296 MAKUHITA
297 HARIYAMA
298 AZURILL
299 NOSEPASS
300 SKITTY
301 DELCATTY
302 SABLEYE
303 MAWILE
304 ARON
305 LAIRON
306 AGGRON
307 MEDITITE
308 MEDICHAM
309 ELECTRIKE
310 MANECTRIC
311 PLUSLE
312 MINUN
313 VOLBEAT
314 ILLUMISE
315 ROSELIA
316 GULPIN
317 SWALOT
318 CARVANHA
319 SHARPEDO
320 WAILMER
321 WAILORD
322 NUMEL
323 CAMERUPT
324 TORKOAL
325 SPOINK
326 GRUMPIG
327 SPINDA
328 TRAPINCH
329 VIBRAVA
330 FLYGON
331 CACNEA
332 CACTURNE
333 SWABLU
334 ALTARIA
335 ZANGOOSE
336 SEVIPER
337 LUNATONE
338 SOLROCK
339 BARBOACH
340 WHISCASH
341 CORPHISH
342 CRAWDAUNT
343 BALTOY
344 CLAYDOL
345 LILEEP
346 CRADILY
347 ANORITH
348 ARMALDO
349 FEEBAS
350 MILOTIC
351 CASTFORM
352 KECLEON
353 SHUPPET
354 BANETTE
355 DUSKULL
356 DUSCLOPS
357 TROPIUS
358 CHIMECHO
359 ABSOL
360 WYNAUT
361 SNORUNT
362 GLALIE
363 SPHEAL
364 SEALEO
365 WALREIN
366 CLAMPERL
367 HUNTAIL
368 GOREBYSS
369 RELICANTH
370 LUVDISC
371 BAGON
372 SHELGON
373 SALAMENCE
374 BELDUM
375 METANG
376 METAGROSS
377 REGIROCK
378 REGICE
379 REGISTEEL
380 LATIAS
381 LATIOS
382 KYOGRE
383 GROUDON
384 RAYQUAZA
385 JIRACHI
386 DEOXYS
387 TURTWIG
388 GROTLE
389 TORTERRA
390 CHIMCHAR
391 MONFERNO
392 INFERNAPE
393 PIPLUP
394 PRINPLUP
395 EMPOLEON
396 STARLY
397 STARAVIA
398 STARAPTOR
399 BIDOOF
400 BIBAREL
401 KRICKETOT
402 KRICKETUNE
403 SHINX
404 LUXIO
405 LUXRAY
406 BUDEW
407 ROSERADE
408 CRANIDOS
409 RAMPARDOS
410 SHIELDON
411 BASTIODON
412 BURMY
413 WORMADAM
414 MOTHIM
415 COMBEE
416 VESPIQUEN
417 PACHIRISU
418 BUIZEL
419 FLOATZEL
420 CHERUBI
421 CHERRIM
422 SHELLOS
423 GASTRODON
424 AMBIPOM
425 DRIFLOON
426 DRIFBLIM
427 BUNEARY
428 LOPUNNY
429 MISMAGIUS
430 HONCHKROW
431 GLAMEOW
432 PURUGLY
433 CHINGLING
434 STUNKY
435 SKUNTANK
436 BRONZOR
437 BRONZONG
438 BONSLY
439 MIMEJR
440 HAPPINY
441 CHATOT
442 SPIRITOMB
443 GIBLE
444 GABITE
445 GARCHOMP
446 MUNCHLAX
447 RIOLU
448 LUCARIO
449 HIPPOPOTAS
450 HIPPOWDON
451 SKORUPI
452 DRAPION
453 CROAGUNK
454 TOXICROAK
455 CARNIVINE
456 FINNEON
457 LUMINEON
458 MANTYKE
459 SNOVER
460 ABOMASNOW
461 WEAVILE
462 MAGNEZONE
463 LICKILICKY
464 RHYPERIOR
465 TANGROWTH
466 ELECTIVIRE
467 MAGMORTAR
468 TOGEKISS
469 YANMEGA
470 LEAFEON
471 GLACEON
472 GLISCOR
473 MAMOSWINE
474 PORYGONZ
475 GALLADE
476 PROBOPASS
477 DUSKNOIR
478 FROSLASS
479 ROTOM
480 UXIE
481 MESPRIT
482 AZELF
483 DIALGA
484 PALKIA
485 HEATRAN
486 REGIGIGAS
487 GIRATINA
488 CRESSELIA
489 PHIONE
490 MANAPHY
491 DARKRAI
492 SHAYMIN
493 ARCEUS
494 VICTINI
495 SNIVY
496 SERVINE
497 SERPERIOR
498 TEPIG
499 PIGNITE
500 EMBOAR
501 OSHAWOTT
502 DEWOTT
503 SAMUROTT
504 PATRAT
505 WATCHOG
506 LILLIPUP
507 HERDIER
508 STOUTLAND
509 PURRLOIN
510 LIEPARD
511 PANSAGE
512 SIMISAGE
513 PANSEAR
514 SIMISEAR
515 PANPOUR
516 SIMIPOUR
517 MUNNA
518 MUSHARNA
519 PIDOVE
520 TRANQUILL
521 UNFEZANT
522 BLITZLE
523 ZEBSTRIKA
524 ROGGENROLA
525 BOLDORE
526 GIGALITH
527 WOOBAT
528 SWOOBAT
529 DRILBUR
530 EXCADRILL
531 AUDINO
532 TIMBURR
533 GURDURR
534 CONKELDURR
535 TYMPOLE
536 PALPITOAD
537 SEISMITOAD
538 THROH
539 SAWK
540 SEWADDLE
541 SWADLOON
542 LEAVANNY
543 VENIPEDE
544 WHIRLIPEDE
545 SCOLIPEDE
546 COTTONEE
547 WHIMSICOTT
548 PETILIL
549 LILLIGANT
550 BASCULIN
551 SANDILE
552 KROKOROK
553 KROOKODILE
554 DARUMAKA
555 DARMANITAN
556 MARACTUS
557 DWEBBLE
558 CRUSTLE
559 SCRAGGY
560 SCRAFTY
561 SIGILYPH
562 YAMASK
563 COFAGRIGUS
564 TIRTOUGA
565 CARRACOSTA
566 ARCHEN
567 ARCHEOPS
568 TRUBBISH
569 GARBODOR
570 ZORUA
571 ZOROARK
572 MINCCINO
573 CINCCINO
574 GOTHITA
575 GOTHORITA
576 GOTHITELLE
577 SOLOSIS
578 DUOSION
579 REUNICLUS
580 DUCKLETT
581 SWANNA
582 VANILLITE
583 VANILLISH
584 VANILLUXE
585 DEERLING
586 SAWSBUCK
587 EMOLGA
588 KARRABLAST
589 ESCAVALIER
590 FOONGUS
591 AMOONGUSS
592 FRILLISH
593 JELLICENT
594 ALOMOMOLA
595 JOLTIK
596 GALVANTULA
597 FERROSEED
598 FERROTHORN
599 KLINK
600 KLANG
601 KLINKLANG
602 TYNAMO
603 EELEKTRIK
604 EELEKTROSS
605 ELGYEM
606 BEHEEYEM
607 LITWICK
608 LAMPENT
609 CHANDELURE
610 AXEW
611 FRAXURE
612 HAXORUS
613 CUBCHOO
614 BEARTIC
615 CRYOGONAL
616 SHELMET
617 ACCELGOR
618 STUNFISK
619 MIENFOO
620 MIENSHAO
621 DRUDDIGON
622 GOLETT
623 GOLURK
624 PAWNIARD
625 BISHARP
626 BOUFFALANT
627 RUFFLET
628 BRAVIARY
629 VULLABY
630 MANDIBUZZ
631 HEATMOR
632 DURANT
633 DEINO
634 ZWEILOUS
635 HYDREIGON
636 LARVESTA
637 VOLCARONA
638 COBALION
639 TERRAKION
640 VIRIZION
641 TORNADUS
642 THUNDURUS
643 RESHIRAM
644 ZEKROM
645 LANDORUS
646 KYUREM
647 KELDEO
648 MELOETTA
649 GENESECT
650 CHESPIN
651 QUILLADIN
652 CHESNAUGHT
653 FENNEKIN
654 BRAIXEN
655 DELPHOX
656 FROAKIE
657 FROGADIER
658 GRENINJA
659 BUNNELBY
660 DIGGERSBY
661 FLETCHLING
662 FLETCHINDER
663 TALONFLAME
664 SCATTERBUG
665 SPEWPA
666 VIVILLON
667 LITLEO
668 PYROAR
669 FLABEBE
670 FLOETTE
671 FLORGES
672 SKIDDO
673 GOGOAT
674 PANCHAM
675 PANGORO
676 FURFROU
677 ESPURR
678 MEOWSTIC
679 HONEDGE
680 DOUBLADE
681 AEGISLASH
682 SPRITZEE
683 AROMATISSE
684 SWIRLIX
685 SLURPUFF
686 INKAY
687 MALAMAR
688 BINACLE
689 BARBARACLE
690 SKRELP
691 DRAGALGE
692 CLAUNCHER
693 CLAWITZER
694 HELIOPTILE
695 HELIOLISK
696 TYRUNT
697 TYRANTRUM
698 AMAURA
699 AURORUS
700 SYLVEON
701 HAWLUCHA
702 DEDENNE
703 CARBINK
704 GOOMY
705 SLIGGOO
706 GOODRA
707 KLEFKI
708 PHANTUMP
709 TREVENANT
710 PUMPKABOO
711 GOURGEIST
712 BERGMITE
713 AVALUGG
714 NOIBAT
715 NOIVERN
716 XERNEAS
717 YVELTAL
718 ZYGARDE
719 DIANCIE
720 HOOPA
721 VOLCANION
722 ROWLET
723 DARTRIX
724 DECIDUEYE
725 LITTEN
726 TORRACAT
727 INCINEROAR
728 POPPLIO
729 BRIONNE
730 PRIMARINA
731 PIKIPEK
732 TRUMBEAK
733 TOUCANNON
734 YUNGOOS
735 GUMSHOOS
736 GRUBBIN
737 CHARJABUG
738 VIKAVOLT
739 CRABRAWLER
740 CRABOMINABLE
741 ORICORIO
742 CUTIEFLY
743 RIBOMBEE
744 ROCKRUFF
745 LYCANROC
746 WISHIWASHI
747 MAREANIE
748 TOXAPEX
749 MUDBRAY
750 MUDSDALE
751 DEWPIDER
752 ARAQUANID
753 FOMANTIS
754 LURANTIS
755 MORELULL
756 SHIINOTIC
757 SALANDIT
758 SALAZZLE
759 STUFFUL
760 BEWEAR
761 BOUNSWEET
762 STEENEE
763 TSAREENA
764 COMFEY
765 ORANGURU
766 PASSIMIAN
767 WIMPOD
768 GOLISOPOD
769 SANDYGAST
770 PALOSSAND
771 PYUKUMUKU
772 TYPENULL
773 SILVALLY
774 MINIOR
775 KOMALA
776 TURTONATOR
777 TOGEDEMARU
778 MIMIKYU
779 BRUXISH
780 DRAMPA
781 DHELMISE
782 JANGMOO
783 HAKAMOO
784 KOMMOO
785 TAPUKOKO
786 TAPULELE
787 TAPUBULU
788 TAPUFINI
789 COSMOG
790 COSMOEM
791 SOLGALEO
792 LUNALA
793 NIHILEGO
794 BUZZWOLE
795 PHEROMOSA
796 XURKITREE
797 CELESTEELA
798 KARTANA
799 GUZZLORD
800 NECROZMA
801 MAGEARNA
802 MARSHADOW
803 POIPOLE
804 NAGANADEL
805 STAKATAKA
806 BLACEPHALON
807 ZERAORA
808 MELTAN
809 MELMETAL
810 GROOKEY
811 THWACKEY
812 RILLABOOM
813 SCORBUNNY
814 RABOOT
815 CINDERACE
816 SOBBLE
817 DRIZZILE
818 INTELEON
819 SKWOVET
820 GREEDENT
821 ROOKIDEE
822 CORVISQUIRE
823 CORVIKNIGHT
824 BLIPBUG
825 DOTTLER
826 ORBEETLE
827 NICKIT
828 THIEVUL
829 GOSSIFLEUR
830 ELDEGOSS
831 WOOLOO
832 DUBWOOL
833 CHEWTLE
834 DREDNAW
835 YAMPER
836 BOLTUND
837 ROLYCOLY
838 CARKOL
839 COALOSSAL
840 APPLIN
841 FLAPPLE
842 APPLETUN
843 SILICOBRA
844 SANDACONDA
845 CRAMORANT
846 ARROKUDA
847 BARRASKEWDA
848 TOXEL
849 TOXTRICITY
850 SIZZLIPEDE
851 CENTISKORCH
852 CLOBBOPUS
853 GRAPPLOCT
854 SINISTEA
855 POLTEAGEIST
856 HATENNA
857 HATTREM
858 HATTERENE
859 IMPIDIMP
860 MORGREM
861 GRIMMSNARL
862 OBSTAGOON
863 PERRSERKER
864 CURSOLA
865 SIRFETCHD
866 MRRIME
867 RUNERIGUS
868 MILCERY
869 ALCREMIE
870 FALINKS
871 PINCURCHIN
872 SNOM
873 FROSMOTH
874 STONJOURNER
875 EISCUE
876 INDEEDEE
877 MORPEKO
878 CUFANT
879 COPPERAJAH
880 DRACOZOLT
881 ARCTOZOLT
882 DRACOVISH
883 ARCTOVISH
884 DURALUDON
885 DREEPY
886 DRAKLOAK
887 DRAGAPULT
888 ZACIAN
889 ZAMAZENTA
890 ETERNATUS
891 KUBFU
892 URSHIFU
893 ZARUDE
894 REGIELEKI
895 REGIDRAGO
896 GLASTRIER
897 SPECTRIER
898 CALYREX
899 WYRDEER
900 KLEAVOR
901 URSALUNA
902 BASCULEGION
903 SNEASLER
904 OVERQWIL
905 ENAMORUS
906 SPRIGATITO
907 FLORAGATO
908 MEOWSCARADA
909 FUECOCO
910 CROCALOR
911 SKELEDIRGE
912 QUAXLY
913 QUAXWELL
914 QUAQUAVAL
915 LECHONK
916 OINKOLOGNE
917 TAROUNTULA
918 SPIDOPS
919 NYMBLE
920 LOKIX
921 PAWMI
922 PAWMO
923 PAWMOT
924 TANDEMAUS
925 MAUSHOLD
926 FIDOUGH
927 DACHSBUN
928 SMOLIV
929 DOLLIV
930 ARBOLIVA
931 SQUAWKABILLY
932 NACLI
933 NACLSTACK
934 GARGANACL
935 CHARCADET
936 ARMAROUGE
937 CERULEDGE
938 TADBULB
939 BELLIBOLT
940 WATTREL
941 KILOWATTREL
942 MASCHIFF
943 MABOSSTIFF
944 SHROODLE
945 GRAFAIAI
946 BRAMBLIN
947 BRAMBLEGHAST
948 TOEDSCOOL
949 TOEDSCRUEL
950 KLAWF
951 CAPSAKID
952 SCOVILLAIN
953 RELLOR
954 RABSCA
955 FLITTLE
956 ESPATHRA
957 TINKATINK
958 TINKATUFF
959 TINKATON
960 WIGLETT
961 WUGTRIO
962 BOMBIRDIER
963 FINIZEN
964 PALAFIN
965 VAROOM
966 REVAVROOM
967 CYCLIZAR
968 ORTHWORM
969 GLIMMET
970 GLIMMORA
971 GREAVARD
972 HOUNDSTONE
973 FLAMIGO
974 CETODDLE
975 CETITAN
976 VELUZA
977 DONDOZO
978 TATSUGIRI
979 ANNIHILAPE
980 CLODSIRE
981 FARIGIRAF
982 DUDUNSPARCE
983 KINGAMBIT
984 GREATTUSK
985 SCREAMTAIL
986 BRUTEBONNET
987 FLUTTERMANE
988 SLITHERWING
989 SANDYSHOCKS
990 IRONTREADS
991 IRONBUNDLE
992 IRONHANDS
993 IRONJUGULIS
994 IRONMOTH
995 IRONTHORNS
996 FRIGIBAX
997 ARCTIBAX
998 BAXCALIBUR
999 GIMMIGHOUL
1000 GHOLDENGO
1001 WOCHIEN
1002 CHIENPAO
1003 TINGLU
1004 CHIYU
1005 ROARINGMOON
1006 IRONVALIANT
1007 KORAIDON
1008 MIRAIDON
1009 WALKINGWAKE
1010 IRONLEAVES
1011 DIPPLIN
1012 POLTCHAGEIST
1013 SINISTCHA
1014 OKIDOGI
1015 MUNKIDORI
1016 FEZANDIPITI
1017 OGERPON
1018 ARCHALUDON
1019 HYDRAPPLE
1020 GOUGINGFIRE
1021 RAGINGBOLT
1022 IRONBOULDER
1023 IRONCROWN
1024 TERAPAGOS
1025 PECHARUNT
1 BISASAM
2 BISAKNOSP
3 BISAFLOR
4 GLUMANDA
5 GLUTEXO
6 GLURAK
7 SCHIGGY
8 SCHILLOK
9 TURTOK
10 RAUPY
11 SAFCON
12 SMETTBO
13 HORNLIU
14 KOKUNA
15 BIBOR
16 TAUBSI
17 TAUBOGA
18 TAUBOSS
19 RATTFRATZ
20 RATTIKARL
21 HABITAK
22 IBITAK
23 RETTAN
27 SANDAN
28 SANDAMER
35 PIEPI
36 PIXI
38 VULNONA
39 PUMMELUFF
40 KNUDDELUFF
43 MYRAPLA
44 DUFLOR
45 GIFLOR
47 PARASEK
48 BLUZUK
49 OMOT
50 DIGDA
51 DIGDRI
52 MAUZI
53 SNOBILIKAT
54 ENTON
55 ENTORON
56 MENKI
57 RASAFF
58 FUKANO
59 ARKANI
60 QUAPSEL
61 QUAPUTZI
62 QUAPPO
65 SIMSALA
66 MACHOLLO
67 MASCHOCK
68 MACHOMEI
69 KNOFENSA
70 ULTRIGARIA
71 SARZENIA
72 TENTACHA
73 TENTOXA
74 KLEINSTEIN
75 GEOROK
76 GEOWAZ
77 PONITA
78 GALLOPA
79 FLEGMON
80 LAHMUS
81 MAGNETILO
83 PORENTA
84 DODU
85 DODRI
86 JUROB
87 JUGONG
88 SLEIMA
89 SLEIMOK
90 MUSCHAS
91 AUSTOS
92 NEBULAK
93 ALPOLLO
96 TRAUMATO
100 VOLTOBAL
101 LEKTROBAL
102 OWEI
103 KOKOWEI
104 TRAGOSSO
105 KNOGGA
106 KICKLEE
107 NOCKCHAN
108 SCHLURP
109 SMOGON
110 SMOGMOG
111 RIHORN
112 RIZEROS
113 CHANEIRA
115 KANGAMA
116 SEEPER
117 SEEMON
118 GOLDINI
119 GOLKING
120 STERNDU
122 PANTIMOS
123 SICHLOR
124 ROSSANA
125 ELEKTEK
129 KARPADOR
130 GARADOS
133 EVOLI
134 AQUANA
135 BLITZA
136 FLAMARA
138 AMONITAS
139 AMOROSO
143 RELAXO
144 ARKTOS
146 LAVADOS
148 DRAGONIR
149 DRAGORAN
150 MEWTU
152 ENDIVIE
153 LORBLATT
154 MEGANIE
155 FEURIGEL
156 IGELAVAR
157 TORNUPTO
158 KARNIMANI
159 TYRACROC
160 IMPERGATOR
161 WIESOR
162 WIESENIOR
164 NOCTUH
167 WEBARAK
169 IKSBAT
170 LAMPI
173 PII
174 FLUFFELUFF
179 VOLTILAMM
180 WAATY
182 BLUBELLA
185 MOGELBAUM
186 QUAXO
187 HOPPSPROSS
188 HUBELUPF
189 PAPUNGHA
190 GRIFFEL
191 SONNKERN
192 SONNFLORA
194 FELINO
195 MORLORD
196 PSIANA
197 NACHTARA
198 KRAMURX
199 LASCHOKING
200 TRAUNFUGIL
201 ICOGNITO
202 WOINGENAU
204 TANNZA
205 FORSTELLKA
206 DUMMISEL
207 SKORGLA
208 STAHLOS
211 BALDORFISH
212 SCHEROX
213 POTTROTT
214 SKARABORN
215 SNIEBEL
218 SCHNECKMAG
220 QUIEKEL
221 KEIFEL
222 CORASONN
225 BOTOGEL
226 MANTAX
227 PANZAERON
228 HUNDUSTER
229 HUNDEMON
230 SEEDRAKING
234 DAMHIRPLEX
235 FARBEAGLE
236 RABAUZ
237 KAPOERA
238 KUSSILLA
242 HEITEIRA
248 DESPOTAR
252 GECKARBOR
253 REPTAIN
254 GEWALDRO
255 FLEMMLI
256 JUNGGLUT
257 LOHGOCK
258 HYDROPI
259 MOORABBEL
260 SUMPEX
261 FIFFYEN
262 MAGNAYEN
263 ZIGZACHS
264 GERADAKS
265 WAUMPEL
266 SCHALOKO
267 PAPINELLA
268 PANEKON
269 PUDOX
270 LOTURZEL
271 LOMBRERO
272 KAPPALORES
273 SAMURZEL
274 BLANAS
275 TENGULIST
276 SCHWALBINI
277 SCHWALBOSS
280 TRASLA
282 GUARDEVOIR
283 GEHWEIHER
284 MASKEREGEN
285 KNILZ
286 KAPILZ
287 BUMMELZ
288 MUNTIER
289 LETARKING
292 NINJATOM
293 FLURMEL
294 KRAKEELO
295 KRAWUMMS
299 NASGNET
300 ENECO
301 ENEKORO
302 ZOBIRIS
303 FLUNKIFER
304 STOLLUNIOR
305 STOLLRAK
306 STOLLOSS
307 MEDITIE
308 MEDITALIS
309 FRIZELBLIZ
310 VOLTENSO
316 SCHLUPPUCK
317 SCHLUKWECH
318 KANIVANHA
319 TOHAIDO
322 CAMAUB
324 QURTEL
326 GROINK
327 PANDIR
328 KNACKLION
330 LIBELLDRA
331 TUSKA
332 NOKTUSKA
333 WABLU
335 SENGO
336 VIPITIS
337 LUNASTEIN
338 SONNFEL
339 SCHMERBE
340 WELSAR
341 KREBSCORPS
342 KREBUTACK
343 PUPPANCE
344 LEPUMENTAS
345 LILIEP
346 WIELIE
349 BARSCHWA
351 FORMEO
355 ZWIRRLICHT
356 ZWIRRKLOP
358 PALIMPALIM
360 ISSO
361 SCHNEPPKE
362 FIRNONTOR
363 SEEMOPS
364 SEEJONG
365 WALRAISA
366 PERLU
367 AALABYSS
368 SAGANABYSS
370 LIEBISKUS
371 KINDWURM
372 DRASCHEL
373 BRUTALANDA
374 TANHEL
387 CHELAST
388 CHELCARAIN
389 CHELTERRAR
390 PANFLAM
391 PANPYRO
392 PANFERNO
393 PLINFA
394 PLIPRIN
395 IMPOLEON
396 STARALILI
399 BIDIZA
400 BIDIFAS
401 ZIRPURZE
402 ZIRPEISE
403 SHEINUX
405 LUXTRA
406 KNOSPI
408 KOKNODON
409 RAMEIDON
410 SCHILTERUS
411 BOLLTERUS
413 BURMADAME
414 MOTERPEL
415 WADRIBIE
416 HONWEISEL
418 BAMELIN
419 BOJELIN
420 KIKUGI
421 KINOSO
422 SCHALELLOS
424 AMBIDIFFEL
425 DRIFTLON
426 DRIFZEPELI
427 HASPIROR
428 SCHLAPOR
429 TRAUNMAGIL
430 KRAMSHEF
431 CHARMIAN
432 SHNURGARST
433 KLINGPLIM
434 SKUNKAPUH
436 BRONZEL
438 MOBAI
439 PANTIMIMI
440 WONNEIRA
441 PLAUDAGEI
442 KRYPPUK
443 KAUMALAT
444 KNARKSEL
445 KNAKRACK
446 MAMPFAXO
450 HIPPOTERUS
451 PIONSKORA
452 PIONDRAGI
453 GLIBUNKEL
454 TOXIQUAK
455 VENUFLIBIS
458 MANTIRPS
459 SHNEBEDECK
460 REXBLISAR
461 SNIBUNNA
463 SCHLURPLEK
464 RIHORNIOR
465 TANGOLOSS
466 ELEVOLTEK
467 MAGBRANT
470 FOLIPURBA
471 GLAZIOLA
472 SKORGRO
473 MAMUTEL
475 GALAGLADI
476 VOLUMINAS
477 ZWIRRFINST
478 FROSDEDJE
480 SELFE
481 VESPRIT
482 TOBUTZ
495 SERPIFEU
496 EFOSERP
497 SERPIROYAL
498 FLOINK
499 FERKOKEL
500 FLAMBIREX
501 OTTARO
502 ZWOTTRONIN
503 ADMURAI
504 NAGELOTZ
505 KUKMARDA
506 YORKLEFF
507 TERRIBARK
508 BISSBARK
509 FELILOU
510 KLEOPARDA
511 VEGIMAK
512 VEGICHITA
513 GRILLMAK
514 GRILLCHITA
515 SODAMAK
516 SODACHITA
517 SOMNIAM
518 SOMNIVORA
519 DUSSELGURR
520 NAVITAUB
521 FASASNOB
522 ELEZEBA
523 ZEBRITZ
524 KIESLING
525 SEDIMANTUR
526 BROCKOLOSS
527 FLEKNOIL
528 FLETIAMO
529 ROTOMURF
530 STALOBOR
531 OHRDOCH
532 PRAKTIBALK
533 STREPOLI
534 MEISTAGRIF
535 SCHALLQUAP
536 MEBRANA
537 BRANAWARZ
538 JIUTESTO
539 KARADONIS
540 STRAWICKL
541 FOLIKON
542 MATRIFOL
543 TOXIPED
544 ROLLUM
545 CERAPENDRA
546 WAUMBOLL
547 ELFUN
548 LILMINIP
549 DRESSELLA
550 BARSCHUFT
551 GANOVIL
552 ROKKAIMAN
553 RABIGATOR
554 FLAMPION
555 FLAMPIVIAN
556 MARACAMBA
557 LITHOMITH
558 CASTELLITH
559 ZURROKEX
560 IROKEX
561 SYMVOLARA
562 MAKABAJA
563 ECHNATOLL
564 GALAPAFLOS
565 KARIPPAS
566 FLAPTERYX
567 AEROPTERYX
568 UNRATUTOX
569 DEPONITOX
572 PICOCHILLA
573 CHILLABELL
574 MOLLIMORBA
575 HYPNOMORBA
576 MORBITESSE
577 MONOZYTO
578 MITODOS
579 ZYTOMEGA
580 PICCOLENTE
581 SWARONESS
582 GELATINI
583 GELATROPPO
584 GELATWINO
585 SESOKITZ
586 KRONJUWILD
588 LAUKAPS
589 CAVALANZAS
590 TARNPIGNON
591 HUTSASSA
592 QUABBEL
593 APOQUALLYP
594 MAMOLIDA
595 WATTZAPF
596 VOLTULA
597 KASTADUR
598 TENTANTEL
599 KLIKK
600 KLIKLAK
601 KLIKDIKLAK
602 ZAPPLARDIN
603 ZAPPLALEK
604 ZAPPLARANG
605 PYGRAULON
606 MEGALON
607 LICHTEL
608 LATERNECTO
609 SKELABRA
610 MILZA
611 SHARFAX
612 MAXAX
613 PETZNIEF
614 SIBERIO
615 FRIGOMETRI
616 SCHNUTHELM
617 HYDRAGIL
618 FLUNSCHLIK
619 LINFU
620 WIESHU
621 SHARDRAGO
622 GOLBIT
623 GOLGANTES
624 GLADIANTRI
625 CAESURIO
626 BISOFANK
627 GERONIMATZ
628 WASHAKWIL
629 SKALLYK
630 GRYPHELDIS
631 FURNIFRASS
632 FERMICULA
633 KAPUNO
634 DUODINO
635 TRIKEPHALO
636 IGNIVOR
637 RAMOTH
638 KOBALIUM
639 TERRAKIUM
640 VIRIDIUM
641 BOREOS
642 VOLTOLOS
645 DEMETEROS
650 IGAMARO
651 IGASTARNISH
652 BRIGARON
653 FYNX
654 RUTENA
655 FENNEXIS
656 FROXY
657 AMPHIZEL
658 QUAJUTSU
659 SCOPPEL
660 GREBBIT
661 DARTIRI
662 DARTIGNIS
663 FIARO
664 PURMEL
665 PUPONCHO
667 LEUFEO
668 PYROLEO
672 MAHIKEL
673 CHEVRUMM
674 PAMPAM
675 PANDAGRO
676 COIFFWAFF
677 PSIAU
678 PSIAUGON
679 GRAMOKLES
680 DUOKLES
681 DURENGARD
682 PARFI
683 PARFINESSE
684 FLAUSCHLING
685 SABBAIONE
686 ISCALAR
687 CALAMANERO
688 BITHORA
689 THANATHORA
690 ALGITT
691 TANDRAK
692 SCAMPISTO
693 WUMMER
694 EGUANA
695 ELEZARD
696 BALGORAS
697 MONARGORAS
698 AMARINO
699 AMAGARGA
700 FEELINARA
701 RESLADERO
703 ROCARA
704 VISCORA
705 VISCARGOT
706 VISCOGON
707 CLAVION
708 PARAGONI
709 TROMBORK
710 IRRBIS
711 PUMPDJINN
712 ARKTIP
713 ARKTILAS
714 EFEM
715 UHAFNIR
722 BAUZ
723 ARBORETOSS
724 SILVARRO
725 FLAMIAU
726 MIEZUNDER
727 FUEGRO
728 ROBBALL
729 MARIKECK
730 PRIMARENE
731 PEPPECK
732 TROMPECK
733 TUKANON
734 MANGUNIOR
735 MANGUSPEKTOR
736 MABULA
737 AKKUP
738 DONARION
739 KRABBOX
740 KRAWELL
741 CHOREOGEL
742 WOMMEL
743 BANDELBY
744 WUFFELS
745 WOLWEROCK
746 LUSARDIN
747 GARSTELLA
748 AGGROSTELLA
749 PAMPULI
750 PAMPROSS
751 ARAQUA
752 ARANESTRO
753 IMANTIS
754 MANTIDEA
755 BUBUNGUS
756 LAMELLUX
757 MOLUNK
758 AMFIRA
759 VELURSI
760 KOSTURSO
761 FRUBBERL
762 FRUBAILA
763 FRUYAL
764 CURELEI
765 KOMMANDUTAN
766 QUARTERMAK
767 REISSLAUS
768 TECTASS
769 SANKABUH
770 COLOSSAND
771 GUFA
772 TYPNULL
773 AMIGENTO
774 METENO
775 KOALELU
776 TORTUNATOR
778 MIMIGMA
779 KNIRFISH
780 SENLONG
781 MORUDA
782 MINIRAS
783 MEDIRAS
784 GRANDIRAS
785 KAPURIKI
786 KAPUFALA
787 KAPUTORO
788 KAPUKIME
790 COSMOVUM
793 ANEGO
794 MASSKITO
795 SCHABELLE
796 VOLTRIANT
797 KAGURON
798 KATAGAMI
799 SCHLINGKING
803 VENICRO
804 AGOYON
805 MURAMURA
806 KOPPLOSIO
810 CHIMPEP
811 CHIMSTIX
812 GORTROM
813 HOPPLO
814 KICKERLO
815 LIBERLO
816 MEMMEON
817 PHLEGLEON
818 INTELLEON
819 RAFFEL
820 SCHLARAFFEL
821 MEIKRO
822 KRANOVIZ
823 KRARMOR
824 SENSECT
825 KERADAR
826 MARITELLIT
827 KLEPTIFUX
828 GAUNUX
829 COTTINI
830 COTTOMI
831 WOLLY
832 ZWOLLOCK
833 KAMEHAPS
834 KAMALM
835 VOLDI
836 BELLEKTRO
837 KLONKETT
838 WAGONG
839 MONTECARBO
840 KNAPFEL
841 DRAPFEL
842 SCHLAPFEL
843 SALANGA
844 SANACONDA
845 URGL
846 PIKUDA
847 BARRAKIEFA
849 RIFFEX
850 THERMOPOD
851 INFERNOPOD
852 KLOPPTOPUS
853 KAOCTO
854 FATALITEE
855 MORTIPOT
856 BRIMOVA
857 BRIMANO
858 SILEMBRIM
859 BAHMON
860 PELZEBUB
861 OLANGAAR
862 BARRIKADAX
863 MAUZINGER
864 GORGASONN
865 LAUCHZELOT
866 PANTIFROST
867 OGHNATOLL
868 HOKUMIL
869 POKUSAN
870 LEGIOS
871 BRITZIGEL
872 SNOMNOM
873 MOTTINEVA
874 HUMANOLITH
875 KUBUIN
876 SERVOL
878 KUPFANTI
879 PATINARAJA
880 LECTRAGON
881 LECRYODON
882 PESCRAGON
883 PESCRYODON
885 GROLLDRA
886 PHANDRA
887 KATAPULDRA
890 ENDYNALOS
891 DAKUMA
892 WULAOSU
896 POLAROSS
897 PHANTOROSS
898 CORONOSPA
899 DAMYTHIR
900 AXANTOR
902 SALMAGNIS
903 SNIEBOSS
904 MYRIADOR
905 CUPIDOS
906 FELORI
907 FELIOSPA
908 MASKAGATO
909 KROKEL
910 LOKROKO
911 SKELOKROK
912 KWAKS
913 FUENTENTE
914 BAILONDA
915 FERKULI
916 FRAGRUNZ
917 TARUNDEL
918 SPINSIDIAS
919 MICRICK
920 LEXTREMO
921 PAMO
922 PAMAMO
923 PAMOMAMO
924 ZWIEPS
925 FAMIEPS
926 HEFEL
927 BACKEL
928 OLINI
929 OLIVINIO
930 OLITHENA
931 KRAWALLORO
932 GEOSALI
933 SEDISAL
934 SALTIGANT
935 KNARBON
936 CRIMANZO
937 AZUGLADIS
938 BLIPP
939 WAMPITZ
940 VOLTREL
941 VOLTREAN
942 MOBTIFF
943 MASTIFIOSO
944 SPROXI
945 AFFITI
946 WEHERBA
947 HORRERBA
948 TENTAGRA
949 TENTERRA
950 KLIBBE
951 CHILINGEL
952 HALUPENJO
953 RELLUK
954 SKARABAKS
955 FLATTUTU
956 PSIOPATRA
957 FORGITA
958 TAFFORGITA
959 GRANFORGITA
960 SCHLIGDA
961 SCHLIGDRI
962 ADEBOM
963 NORMIFIN
964 DELFINATOR
965 KNATTOX
966 KNATTATOX
967 MOPEX
968 SCHLURM
969 LUMISPROSS
970 LUMIFLORA
971 GRUFF
972 FRIEDWUFF
973 FLAMINKNO
974 FLANIWAL
975 KOLOWAL
976 AGILUZA
977 HEERASHAI
978 NIGIRAGI
979 EPITAFF
980 SUELORD
982 DUMMIMISEL
983 GLADIMPERIO
984 RIESENZAHN
985 BRULLSCHWEIF
986 WUTPILZ
987 FLATTERHAAR
988 KRIECHFLUGEL
989 SANDFELL
990 EISENRAD
991 EISENBUNDEL
992 EISENHAND
993 EISENHALS
994 EISENFALTER
995 EISENDORN
996 FROSPINO
997 CRYOSPINO
998 ESPINODON
999 GIERSPENST
1000 MONETIGO
1001 CHONGJIAN
1002 BAOJIAN
1003 DINGLU
1004 YUYU
1005 DONNERSICHEL
1006 EISENKRIEGER
1009 WINDEWOGE
1010 EISENBLATT
1011 SIRAPFEL
1012 MORTCHA
1013 FATALITCHA
1014 BONINU
1015 BENESARU
1016 BEATORI
1018 BRIDURADON
1019 HYDRAPFEL
1020 KEILFLAMME
1021 FURIENBLITZ
1022 EISENFELS
1023 EISENHAUPT
1025 INFAMOMO
1 BULBIZARRE
2 HERBIZARRE
3 FLORIZARRE
4 SALAMECHE
5 REPTINCEL
6 DRACAUFEU
7 CARAPUCE
8 CARABAFFE
9 TORTANK
10 CHENIPAN
11 CHRYSACIER
12 PAPILUSION
13 ASPICOT
14 COCONFORT
15 DARDARGNAN
16 ROUCOOL
17 ROUCOUPS
18 ROUCARNAGE
20 RATTATAC
21 PIAFABEC
22 RAPASDEPIC
23 ABO
27 SABELETTE
28 SABLAIREAU
35 MELOFEE
36 MELODELFE
37 GOUPIX
38 FEUNARD
39 RONDOUDOU
40 GRODOUDOU
41 NOSFERAPTI
42 NOSFERALTO
43 MYSTHERBE
44 ORTIDE
45 RAFFLESIA
48 MIMITOSS
49 AEROMITE
50 TAUPIQUEUR
51 TRIOPIKEUR
52 MIAOUSS
54 PSYKOKWAK
55 AKWAKWAK
56 FEROSINGE
57 COLOSSINGE
58 CANINOS
59 ARCANIN
60 PTITARD
61 TETARTE
62 TARTARD
66 MACHOC
67 MACHOPEUR
68 MACKOGNEUR
69 CHETIFLOR
70 BOUSTIFLOR
71 EMPIFLOR
74 RACAILLOU
75 GRAVALANCH
76 GROLEM
78 GALOPA
79 RAMOLOSS
80 FLAGADOSS
81 MAGNETI
83 CANARTICHO
86 OTARIA
87 LAMANTINE
88 TADMORV
89 GROTADMORV
90 KOKIYAS
91 CRUSTABRI
92 FANTOMINUS
93 SPECTRUM
94 ECTOPLASMA
96 SOPORIFIK
97 HYPNOMADE
99 KRABBOSS
100 VOLTORBE
102 NOEUNOEUF
103 NOADKOKO
104 OSSELAIT
105 OSSATUEUR
107 TYGNON
108 EXCELANGUE
109 SMOGO
110 SMOGOGO
111 RHINOCORNE
112 RHINOFEROS
113 LEVEINARD
114 SAQUEDENEU
115 KANGOUREX
116 HYPOTREMPE
117 HYPOCEAN
118 POISSIRENE
119 POISSOROY
120 STARI
121 STAROSS
122 MMIME
123 INSECATEUR
124 LIPPOUTOU
127 SCARABRUTE
129 MAGICARPE
130 LEVIATOR
131 LOKHLASS
132 METAMORPH
134 AQUALI
135 VOLTALI
136 PYROLI
138 AMONITA
139 AMONISTAR
142 PTERA
143 RONFLEX
144 ARTIKODIN
145 ELECTHOR
146 SULFURA
147 MINIDRACO
148 DRACO
149 DRACOLOSSE
152 GERMIGNON
153 MACRONIUM
155 HERICENDRE
156 FEURISSON
158 KAIMINUS
159 CROCRODIL
160 ALIGATUEUR
161 FOUINETTE
162 FOUINAR
164 NOARFANG
165 COXY
166 COXYCLAQUE
167 MIMIGAL
168 MIGALOS
169 NOSTENFER
170 LOUPIO
173 MELO
174 TOUDOUDOU
179 WATTOUAT
180 LAINERGIE
181 PHARAMP
182 JOLIFLOR
185 SIMULARBRE
186 TARPAUD
187 GRANIVOL
188 FLORAVOL
189 COTOVOL
190 CAPUMAIN
191 TOURNEGRIN
192 HELIATRONC
194 AXOLOTO
195 MARAISTE
196 MENTALI
197 NOCTALI
198 CORNEBRE
199 ROIGADA
200 FEUFOREVE
201 ZARBI
202 QULBUTOKE
204 POMDEPIK
205 FORETRESS
206 INSOLOURDO
207 SCORPLANE
212 CIZAYOX
213 CARATROC
214 SCARHINO
215 FARFURET
218 LIMAGMA
219 VOLCAROPOD
220 MARCACRIN
221 COCHIGNON
222 CORAYON
225 CADOIZO
226 DEMANTA
227 AIRMURE
228 MALOSSE
229 DEMOLOSSE
230 HYPOROI
234 CERFROUSSE
235 QUEULORIOR
236 DEBUGANT
238 LIPPOUTI
241 ECREMEUH
242 LEUPHORIE
246 EMBRYLEX
247 YMPHECT
248 TYRANOCIF
252 ARCKO
253 MASSKO
254 JUNGKO
255 POUSSIFEU
256 GALIFEU
257 BRASEGALI
258 GOBOU
259 FLOBIO
260 LAGGRON
261 MEDHYENA
262 GRAHYENA
263 ZIGZATON
264 LINEON
265 CHENIPOTTE
266 ARMULYS
267 CHARMILLON
268 BLINDALYS
269 PAPINOX
270 NENUPIOT
273 GRAINIPIOT
274 PIFEUIL
275 TENGALICE
276 NIRONDELLE
277 HELEDELLE
278 GOELISE
279 BEKIPAN
280 TARSAL
283 ARAKDO
284 MASKADRA
285 BALIGNON
286 CHAPIGNON
287 PARECOOL
289 MONAFLEMIT
290 NINGALE
292 MUNJA
293 CHUCHMUR
294 RAMBOUM
295 BROUHABAM
299 TARINOR
302 TENEFIX
303 MYSDIBULE
304 GALEKID
305 GALEGON
306 GALEKING
307 MEDITIKKA
308 CHARMINA
309 DYNAVOLT
310 ELECSPRINT
311 POSIPI
312 NEGAPI
313 MUCIOLE
314 LUMIVOLE
316 GLOUPTI
317 AVALTOUT
322 CHAMALLOT
324 CHARTOR
326 GRORET
328 KRAKNOIX
329 VIBRANINF
330 LIBEGON
333 TYLTON
335 MANGRIFF
337 SELEROC
338 SOLAROC
339 BARLOCHE
340 BARBICHA
341 ECRAPINCE
342 COLHOMARD
343 BALBUTO
344 KAORINE
345 LILIA
346 VACILYS
349 BARPAU
350 MILOBELLUS
351 MORPHEO
353 POLICHOMBR
354 BRANETTE
355 SKELENOX
356 TERACLOPE
358 EOKO
360 OKEOKE
361 STALGAMIN
362 ONIGLALI
363 OBALIE
364 PHOGLEUR
365 KAIMORSE
366 COQUIPERL
367 SERPANG
368 ROSABYSS
370 LOVDISC
371 DRABY
372 DRACKHAUS
373 DRATTAK
374 TERHAL
376 METALOSSE
387 TORTIPOUSS
388 BOSKARA
390 OUISTICRAM
391 CHIMPENFEU
392 SIMIABRAZ
393 TIPLOUF
394 PRINPLOUF
395 PINGOLEON
396 ETOURMI
397 ETOURVOL
398 ETOURAPTOR
399 KEUNOTOR
400 CASTORNO
401 CRIKZIK
402 MELOKRIK
403 LIXY
406 ROZBOUTON
408 KRANIDOS
409 CHARKOS
410 DINOCLIER
412 CHENITI
413 CHENISELLE
414 PAPILORD
415 APITRINI
416 APIREINE
418 MUSTEBOUEE
419 MUSTEFLOTT
420 CERIBOU
421 CERIFLOR
422 SANCOKI
423 TRITOSOR
424 CAPIDEXTRE
425 BAUDRIVE
426 GRODRIVE
427 LAPOREILLE
428 LOCKPIN
429 MAGIREVE
430 CORBOSS
431 CHAGLAM
432 CHAFFREUX
433 KORILLON
434 MOUFOUETTE
435 MOUFFLAIR
436 ARCHEOMIRE
437 ARCHEODONG
438 MANZAI
440 PTIRAVI
441 PIJAKO
443 GRIKNOT
444 CARMACHE
445 CARCHACROK
446 GOINFREX
450 HIPPODOCUS
451 RAPION
452 DRASCORE
453 CRADOPAUD
454 COATOX
455 VORTENTE
456 ECAYON
458 BABIMANTA
459 BLIZZI
460 BLIZZAROI
461 DIMORET
463 COUDLANGUE
464 RHINASTOC
465 BOULDENEU
466 ELEKABLE
467 MAGANON
470 PHYLLALI
471 GIVRALI
472 SCORVOL
473 MAMMOCHON
475 GALLAME
476 TARINORME
477 NOCTUNOIR
478 MOMARTIK
479 MOTISMA
480 CREHELF
481 CREFOLLET
482 CREFADET
495 VIPELIERRE
496 LIANAJA
497 MAJASPIC
498 GRUIKUI
499 GROTICHON
500 ROITIFLAM
501 MOUSTILLON
502 MATELOUTRE
503 CLAMIRAL
504 RATENTIF
505 MIRADAR
506 PONCHIOT
507 PONCHIEN
508 MASTOUFFE
509 CHACRIPAN
510 LEOPARDUS
511 FEUILLAJOU
512 FEUILOUTAN
513 FLAMAJOU
514 FLAMOUTAN
515 FLOTAJOU
516 FLOTOUTAN
518 MUSHANA
519 POICHIGEON
520 COLOMBEAU
521 DEFLAISAN
522 ZEBIBRON
523 ZEBLITZ
524 NODULITHE
525 GEOLITHE
526 GIGALITHE
527 CHOVSOURIR
528 RHINOLOVE
529 ROTOTAUPE
530 MINOTAUPE
531 NANMEOUIE
532 CHARPENTI
533 OUVRIFIER
534 BETOCHEF
535 TRITONDE
536 BATRACNE
537 CRAPUSTULE
538 JUDOKRAK
539 KARACLEE
540 LARVEYETTE
541 COUVERDURE
542 MANTERNEL
543 VENIPATTE
544 SCOBOLIDE
545 BRUTAPODE
546 DOUDOUVET
547 FARFADUVET
548 CHLOROBULE
549 FRAGILADY
550 BARGANTUA
551 MASCAIMAN
552 ESCROCO
553 CROCORIBLE
554 DARUMAROND
555 DARUMACHO
556 MARACACHI
557 CRABICOQUE
558 CRABARAQUE
559 BAGGIGUANE
560 BAGGAID
561 CRYPTERO
562 TUTAFEH
563 TUTANKAFER
564 CARAPAGOS
565 MEGAPAGOS
566 ARKEAPTI
568 MIAMIASME
569 MIASMAX
572 CHINCHIDOU
573 PASHMILLA
574 SCRUTELLA
575 MESMERELLA
576 SIDERELLA
577 NUCLEOS
578 MEIOS
579 SYMBIOS
580 COUANETON
581 LAKMECYGNE
582 SORBEBE
583 SORBOUL
584 SORBOUBOUL
585 VIVALDAIM
586 HAYDAIM
588 CARABING
589 LANCARGOT
590 TROMPIGNON
591 GAULET
592 VISKUSE
593 MOYADE
594 MAMANBO
595 STATITIK
596 MYGAVOLT
597 GRINDUR
598 NOACIER
599 TIC
600 CLIC
601 CLITICLIC
602 ANCHWATT
603 LAMPEROIE
604 OHMASSACRE
605 LEWSOR
606 NEITRAM
607 FUNECIRE
608 MELANCOLUX
609 LUGULABRE
610 COUPENOTTE
611 INCISACHE
612 TRANCHODON
613 POLARHUME
614 POLAGRIFFE
615 HEXAGEL
616 ESCARGAUME
617 LIMASPEED
618 LIMONDE
619 KUNGFOUINE
620 SHAOFOUINE
621 DRAKKARMIN
622 GRINGOLEM
623 GOLEMASTOC
624 SCALPION
625 SCALPROIE
626 FRISON
627 FURAIGLON
628 GUERIAIGLE
629 VOSTOURNO
630 VAUTUTRICE
631 AFLAMANOIR
632 FERMITE
633 SOLOCHI
634 DIAMAT
635 TRIOXHYDRE
636 PYRONILLE
637 PYRAX
638 COBALTIUM
641 BOREAS
642 FULGURIS
650 MARISSON
651 BOGUERISSE
652 BLINDEPIQUE
653 FEUNNEC
654 ROUSSIL
655 GOUPELIN
656 GRENOUSSE
657 CROAPORAL
658 AMPHINOBI
659 SAPEREAU
660 EXCAVARENNE
661 PASSEROUGE
662 BRAISILLON
663 FLAMBUSARD
664 LEPIDONILLE
665 PEREGRAIN
666 PRISMILLON
667 HELIONCEAU
668 NEMELIOS
672 CABRIOLAINE
673 CHEVROUM
674 PANDESPIEGLE
675 PANDARBARE
676 COUAFAREL
677 PSYSTIGRI
678 MISTIGRIX
679 MONORPALE
680 DIMOCLES
681 EXAGIDE
682 FLUVETIN
683 COCOTINE
684 SUCROQUIN
685 CUPCANAILLE
686 SEPIATOP
687 SEPIATROCE
688 OPERMINE
689 GOLGOPATHE
690 VENALGUE
691 KRAVARECH
692 FLINGOUSTE
693 GAMBLAST
694 GALVARAN
695 IGUOLTA
696 PTYRANIDUR
697 REXILLIUS
698 AMAGARA
699 DRAGMARA
700 NYMPHALI
701 BRUTALIBRE
703 STRASSIE
704 MUCUSCULE
705 COLIMUCUS
706 MUPLODOCUS
707 TROUSSELIN
708 BROCELOME
709 DESSELIANDE
710 PITROUILLE
711 BANSHITROUYE
712 GRELACON
713 SERACRAWL
714 SONISTRELLE
715 BRUYVERNE
722 BRINDIBOU
723 EFFLECHE
724 ARCHEDUC
725 FLAMIAOU
726 MATOUFEU
727 FELINFERNO
728 OTAQUIN
729 OTARLETTE
730 ORATORIA
731 PICASSAUT
732 PICLAIRON
733 BAZOUCAN
734 MANGLOUTON
735 ARGOUSTE
736 LARVIBULE
737 CHRYSAPILE
738 LUCANON
739 CRABAGARRE
741 PLUMELINE
742 BOMBYDOU
743 RUBOMBELLE
744 ROCABOT
745 LOUGAROC
746 FROUSSARDINE
747 VORASTERIE
748 PREDASTERIE
749 TIBOUDET
750 BOURRINOS
752 TARENBULLE
753 MIMANTIS
754 FLORAMANTIS
755 SPODODO
756 LAMPIGNON
757 TRITOX
758 MALAMANDRE
759 NOUNOURSON
760 CHELOURS
761 CROQUINE
762 CANDINE
763 SUCREINE
764 GUERILANDE
765 GOUROUTAN
766 QUARTERMAC
767 SOVKIPOU
768 SARMURAI
769 BACABOUH
770 TREPASSABLE
771 CONCOMBAFFE
772 TYPE0
773 SILVALLIE
775 DODOALA
776 BOUMATA
778 MIMIQUI
779 DENTICRISSE
780 DRAIEUL
781 SINISTRAIL
782 BEBECAILLE
783 ECAID
784 EKAISER
785 TOKORICO
786 TOKOPIYON
787 TOKOTORO
788 TOKOPISCO
793 ZEROID
794 MOUSCOTO
795 CANCRELOVE
796 CABLIFERE
797 BAMBOISELLE
799 ENGLOUTYRAN
803 VEMINI
804 MANDRILLON
805 AMAAMA
806 PIERROTEKNIK
810 OUISTEMPO
811 BADABOUIN
812 GORYTHMIC
813 FLAMBINO
814 LAPYRO
815 PYROBUT
816 LARMELEON
817 ARROZARD
818 LEZARGUS
819 RONGOURMAND
820 RONGRIGOU
821 MINISANGE
822 BLEUSEILLE
823 CORVAILLUS
824 LARVADAR
825 COLEODOME
826 ASTRONELLE
827 GOUPILOU
828 ROUBLENARD
829 TOURNICOTON
830 BLANCOTON
831 MOUMOUTON
832 MOUMOUFLON
833 KHELOCROK
834 TORGAMORD
835 VOLTOUTOU
836 FULGUDOG
837 CHARBI
838 WAGOMINE
839 MONTHRACITE
840 VERPOM
841 POMDRAPI
842 DRATATIN
843 DUNAJA
844 DUNACONDA
845 NIGOSIER
846 EMBROCHET
847 HASTACUDA
848 TOXIZAP
849 SALARSEN
850 GRILLEPATTES
851 SCOLOCENDRE
852 POULPAF
853 KRAKOS
854 THEFFROI
855 POLTHEGEIST
856 BIBICHUT
857 CHAPOTUS
858 SORCILENCE
859 GRIMALIN
860 FOURBELIN
861 ANGOLIATH
862 IXON
863 BERSERKATT
864 CORAYOME
865 PALARTICHO
866 MGLAQUETTE
867 TUTETEKRI
868 CREMY
869 CHARMILLY
870 HEXADRON
871 WATTAPIK
872 FRISSONILLE
873 BELDENEIGE
874 DOLMAN
875 BEKAGLACON
876 WIMESSIR
878 CHARIBARI
879 PACHYRADJAH
880 GALVAGON
881 GALVAGLA
882 HYDRAGON
883 HYDRAGLA
884 DURALUGON
885 FANTYRM
886 DISPAREPTIL
887 LANSSORIEN
890 ETHERNATOS
891 WUSHOURS
892 SHIFOURS
896 BLIZZEVAL
897 SPECTREVAL
898 SYLVEROY
899 CERBYLLIN
900 HACHECATEUR
901 URSAKING
902 PARAGRUEL
903 FARFUREX
904 QWILPIK
905 AMOVENUS
906 POUSSACHA
907 MATOURGEON
908 MIASCARADE
909 CHOCHODILE
910 CROCOGRIL
911 FLAMIGATOR
912 COIFFETON
913 CANARBELLO
914 PALMAVAL
915 GOURMELET
916 FRAGROIN
917 TISSENBOULE
918 FILENTRAPPE
919 LILLITERELLE
920 GAMBEX
921 POHM
922 POHMOTTE
923 POHMARMOTTE
924 COMPAGNOL
925 FAMIGNOL
926 PATACHIOT
927 BRIOCHIEN
928 OLIVINI
929 OLIVADO
931 TAPATOES
932 SELUTIN
933 AMASSEL
934 GIGANSEL
935 CHARBAMBIN
936 CARMADURA
937 MALVALAME
938 TETAMPOULE
939 AMPIBIDOU
940 ZAPETREL
941 FULGULAIRO
942 GRONDOGUE
943 DOGRINO
944 GRIBOURAIGNE
945 TAGTAG
946 VIROVENT
947 VIREVORREUR
948 TERRACOOL
949 TERRACRUEL
950 CRAPAROI
951 PIMITO
952 SCOVILAIN
953 LEBOULEROU
954 BERASCA
955 FLOTILLON
956 CLEOPSYTRA
957 FORGERETTE
958 FORGELLA
959 FORGELINA
960 TAUPIKEAU
961 TRIOPIKEAU
962 LESTOMBAILE
963 DOFIN
964 SUPERDOFIN
965 VROMBI
966 VROMBOTOR
967 MOTORIZARD
968 FERDETER
969 GERMECLAT
970 FLORECLAT
971 TOUTOMBE
972 TOMBERRO
973 FLAMENROULE
974 PIETACE
975 BALBALEZE
976 DELESTIN
977 OYACATA
978 NIGIRIGON
979 COURROUSINGE
980 TERRAISTE
982 DEUSOLOURDO
983 SCALPEREUR
984 FORTIVOIRE
985 HURLEQUEUE
986 FONGUSFURIE
987 FLOTTEMECHE
988 RAMPEAILES
989 PELAGESABLE
990 ROUEDEFER
991 HOTTEDEFER
992 PAUMEDEFER
993 TETESDEFER
994 MITEDEFER
995 EPINEDEFER
996 FRIGODO
997 CRYODO
998 GLAIVODO
999 MORDUDOR
1000 GROMAGO
1005 RUGITLUNE
1006 GARDEDEFER
1009 SERPENTEEAU
1010 VERTDEFER
1011 POMDRAMOUR
1013 THEFFROYABLE
1014 FELICANIS
1015 FORTUSIMIA
1016 FAVIANOS
1018 PONDRALUGON
1019 POMDOROCHI
1020 FEUPERCANT
1021 IREFOUDRE
1022 ROCDEFER
1023 CHEFDEFER
1025 PECHAMINUS
772 CODIGOCERO
984 COLMILARGO
985 COLAGRITO
986 FURIOSETA
987 MELENALETEO
988 REPTALADA
989 PELARENA
990 FERRODADA
991 FERROSACO
992 FERROPALMAS
993 FERROCUELLO
994 FERROPOLILLA
995 FERROPUAS
1005 BRAMALUNA
1006 FERROPALADIN
1009 ONDULAGUA
1010 FERROVERDOR
1020 FLAMARIETE
1021 ELECTROFURIA
1022 FERROMOLE
1023 FERROTESTA
772 TIPOZERO
984 GRANDIZANNE
985 CODAURLANTE
986 FUNGOFURIOSO
987 CRINEALATO
988 ALIRASENTI
989 PELDISABBIA
990 SOLCOFERREO
991 SACCOFERREO
992 MANOFERREA
993 COLLOFERREO
994 FALENAFERREA
995 SPINEFERREE
1005 LUNARUGGENTE
1006 EROEFERREO
1009 ACQUECRESPE
1010 FOGLIAFERREA
1020 VAMPEAGUZZE
1021 FURIATONANTE
1022 MASSOFERREO
1023 CAPOFERREO
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bank_of_names_is_a_short_list_behind_a_placeholder() {
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(is_name_bank(&names(&["-----", "Destructor", "Golpe Karate"])));
        assert!(
            !is_name_bank(&names(&["-----", "Destructor", ""])),
            "an empty entry is no name"
        );
        assert!(
            !is_name_bank(&names(&[
                "-----",
                "La Poké Ball definitiva. Atrapa cualquier Pokémon salvaje y no falla nunca."
            ])),
            "a bank of sentences is a description, not a list of names"
        );
        assert!(
            !is_name_bank(&names(&["Bulbasaur", "Ivysaur"])),
            "no placeholder in slot 0"
        );
        assert!(!is_name_bank(&[]), "nothing at all");
    }

    #[test]
    fn the_smallest_bank_that_covers_the_numbers_is_the_list() {
        let bank = |len: usize| (0..len).map(|i| format!("name {i}")).collect::<Vec<_>>();
        let species = bank(1086);
        let abilities = bank(414);
        let moves = bank(920);
        let banks = vec![species.clone(), moves.clone(), abilities.clone()];
        let picked = pick_name_bank(&banks, 256, &[&species]).expect("a bank");
        assert_eq!(picked, &abilities, "the smallest list covering 256 numbers");
        // a retail game: 165 abilities, 560 moves, 650 species
        let retail = vec![bank(650), bank(560), bank(165)];
        assert_eq!(
            pick_name_bank(&retail, MIN_ABILITY_BANK, &[&retail[0]]).map(Vec::len),
            Some(165)
        );
        // nothing long enough
        assert_eq!(pick_name_bank(&[bank(100)], 165, &[]), None);
        // the species list is left out, even when it is the only one long enough
        assert_eq!(pick_name_bank(std::slice::from_ref(&species), 165, &[&species]), None);
    }

    #[test]
    fn a_copy_of_a_list_is_told_by_its_names_not_its_entries() {
        let a = vec!["-----".to_string(), "Destructor".to_string()];
        let b = vec!["-----".to_string(), "DESTRUCTOR".to_string()];
        assert!(same_names(&a, &b), "the same list, other capitals");
        assert!(!same_names(&a, &a[..1]), "a different length is a different list");
    }

    #[test]
    #[ignore = "reads the ROM named by RYU_ROM"]
    fn the_roms_own_ability_and_move_name_banks() {
        let rom = std::fs::read(std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read"))
            .expect("the ROM");
        // Boundless Black 2's move data names 920 moves (`a/0/2/1`), its personal data abilities up
        // to 255: the banks the game's own text has for them.
        let moves = move_names(&rom, 920).expect("the move names");
        assert_eq!(moves.len(), 920);
        assert_eq!(moves[1], "Destructor", "Pound");
        assert_eq!(moves[22], "Látigo Cepa", "Vine Whip");
        assert_eq!(moves[33], "Placaje", "Tackle");
        assert_eq!(moves[800], "Rayo Meteórico", "a move of the hack's own");
        let abilities = ability_names(&rom, 256).expect("the ability names");
        assert_eq!(abilities.len(), 414);
        assert_eq!(abilities[1], "Hedor", "Stench");
        assert_eq!(abilities[65], "Espesura", "Overgrow");
        assert_eq!(abilities[34], "Clorofila", "Chlorophyll");
        assert_eq!(
            abilities[173], "Mandíbula Fuerte",
            "Strong Jaw, the name the hack gives its id"
        );
    }

    #[test]
    #[ignore = "reads RYU_ROM and the souldew oracle in RYU_S4_ORACLE"]
    fn boundless_abilities_match_the_roms_bank() {
        let rom = std::fs::read(std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read"))
            .expect("the ROM");
        let path =
            std::env::var("RYU_S4_ORACLE").expect("RYU_S4_ORACLE: the JSON s4-oracle.mjs wrote");
        let oracle: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("the oracle")).expect("JSON");
        let want: Vec<String> = oracle["abilities"]
            .as_array()
            .expect("abilities")
            .iter()
            .map(|n| n.as_str().unwrap_or_default().to_string())
            .collect();
        let got = ability_names(&rom, 256).expect("the ability names");
        assert_eq!(got.len(), want.len(), "the whole bank, in the game's order");
        let differ: Vec<String> = got
            .iter()
            .zip(&want)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(id, (a, b))| format!("ability {id}: ryu {a:?}, souldew {b:?}"))
            .collect();
        println!("compared {} ability names: {} differences", got.len(), differ.len());
        assert!(differ.is_empty(), "{} differences:\n{}", differ.len(), differ.join("\n"));
    }

    // ---------------------------------------------------------------- fixtures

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

    /// The decoded words of a plain string (terminator included).
    fn plain(text: &str) -> Vec<u16> {
        let mut words: Vec<u16> = text.encode_utf16().collect();
        words.push(0xffff);
        words
    }

    /// The decoded words of a string stored as 9-bit characters behind `0xF100`. The file's last
    /// word always decodes to `0xFFFF` (the key chain forces it), so a packed string is padded with
    /// terminator characters until its last word is all ones.
    fn compressed(chars: &[u16]) -> Vec<u16> {
        let mut body = vec![0u16];
        let mut pos = 0usize;
        let pack = |c: u16, body: &mut Vec<u16>, pos: &mut usize| {
            let (word, off) = (*pos / 16, *pos % 16);
            if body.len() <= word {
                body.resize(word + 1, 0);
            }
            body[word] |= c << off;
            if off + 9 > 16 {
                if body.len() <= word + 1 {
                    body.resize(word + 2, 0);
                }
                body[word + 1] |= c >> (16 - off);
            }
            *pos += 9;
        };
        for &c in chars {
            pack(c, &mut body, &mut pos);
        }
        while !pos.is_multiple_of(16) {
            pack(0x1ff, &mut body, &mut pos);
        }
        let mut words = vec![0xf100u16];
        words.extend(body);
        words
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

    /// A minimal NDS ROM whose file `a/0/0/2` is `bank_narc`.
    fn nds_rom(bank_narc: &[u8]) -> Vec<u8> {
        // FNT: four directory slots (root, a, a/0, a/0/0), each pointing at its own entry block,
        // which ends with a zero-length entry.
        let mut fnt = vec![0u8; 32];
        fnt.extend_from_slice(&[0x81, b'a', 1, 0, 0]); // 32: root → dir "a" (1)
        fnt.extend_from_slice(&[0x81, b'0', 2, 0, 0]); // 37: a → dir "0" (2)
        fnt.extend_from_slice(&[0x81, b'0', 3, 0, 0]); // 42: a/0 → dir "0" (3)
        fnt.extend_from_slice(&[0x01, b'2', 0]); // 47: a/0/0 → file "2", then the end
        for (slot, at) in [(0usize, 32usize), (1, 37), (2, 42), (3, 47)] {
            fnt[slot * 8..slot * 8 + 4].copy_from_slice(&(at as u32).to_le_bytes());
            fnt[slot * 8 + 4..slot * 8 + 6].copy_from_slice(&0u16.to_le_bytes()); // first file id
        }
        let fnt_size = fnt.len();

        let fnt_at = 0x200usize;
        let fat_at = fnt_at + fnt_size;
        let data_at = 0x300usize;
        let mut out = vec![0u8; data_at];
        out[0x0c..0x10].copy_from_slice(b"IMWE");
        out[0x40..0x44].copy_from_slice(&(fnt_at as u32).to_le_bytes());
        out[0x44..0x48].copy_from_slice(&(fnt_size as u32).to_le_bytes());
        out[0x48..0x4c].copy_from_slice(&(fat_at as u32).to_le_bytes());
        out[0x4c..0x50].copy_from_slice(&8u32.to_le_bytes()); // one FAT entry
        out[fnt_at..fnt_at + fnt_size].copy_from_slice(&fnt);
        out[fat_at..fat_at + 4].copy_from_slice(&(data_at as u32).to_le_bytes());
        out[fat_at + 4..fat_at + 8].copy_from_slice(&((data_at + bank_narc.len()) as u32).to_le_bytes());
        out.extend_from_slice(bank_narc);
        out
    }

    /// The species numbers of the synthetic name banks, with the names the selection looks for.
    const ANCHORS: &[(usize, &str)] = &[
        (1, "Bulbasaur"),
        (4, "Charmander"),
        (6, "Charizard"),
        (7, "Squirtle"),
        (25, "Pikachu"),
        (95, "Onix"),
        (133, "Eevee"),
        (150, "Mewtwo"),
        (151, "Mew"),
        (172, "Pichu"),
        (175, "Togepi"),
        (233, "Porygon2"),
    ];

    /// A name bank of `count` entries, entry 0 a placeholder and the anchors where the games have
    /// them; every other entry is `NAME<number>` (`<name>` where `overrides` says so).
    fn bank(count: usize, overrides: &[(usize, &str)]) -> Vec<String> {
        let mut names: Vec<String> = (0..count).map(|i| format!("NAME{i}")).collect();
        names[0] = "\u{2015}\u{2015}".to_string();
        for &(id, name) in ANCHORS {
            if id < count {
                names[id] = name.to_string();
            }
        }
        for &(id, name) in overrides {
            names[id] = name.to_string();
        }
        names
    }

    fn bank_buffer(names: &[String]) -> Vec<u8> {
        let entries: Vec<Vec<u16>> = names.iter().map(|n| plain(n)).collect();
        gen5_text_file(&entries)
    }

    /// A ROM whose species bank is `names`.
    fn rom_with(names: &[String]) -> Vec<u8> {
        nds_rom(&narc(&[&bank_buffer(names)]))
    }

    // ---------------------------------------------------------------- Gen 5 text

    #[test]
    fn decode_gen5_text_decrypts_a_string() {
        let file = gen5_text_file(&[plain("Bulbasaur")]);
        assert_eq!(decode_gen5_text(&file), vec!["Bulbasaur"]);
    }

    #[test]
    fn decode_gen5_text_reads_every_entry_of_the_file() {
        let file = gen5_text_file(&[plain("Bulbasaur"), Vec::new(), plain("Pikachu")]);
        assert_eq!(decode_gen5_text(&file), vec!["Bulbasaur", "", "Pikachu"]);
    }

    #[test]
    fn decode_gen5_text_handles_the_control_codes() {
        // 0xFFFE is a space (several collapse), 0xFFFF ends the string.
        let words = vec![0x41, 0xfffe, 0xfffe, 0x42, 0xfffe, 0xffff];
        assert_eq!(decode_gen5_text(&gen5_text_file(&[words])), vec!["A B"]);
        // 0xF000 starts a name built from variables: no name to show.
        let words = vec![0x41, 0xf000, 0x42, 0xffff];
        assert_eq!(decode_gen5_text(&gen5_text_file(&[words])), vec![""]);
        // Surrounding space is trimmed.
        let words = vec![0xfffe, 0x41, 0xfffe, 0xffff];
        assert_eq!(decode_gen5_text(&gen5_text_file(&[words])), vec!["A"]);
    }

    #[test]
    fn decode_gen5_text_unpacks_the_9_bit_strings() {
        let file = gen5_text_file(&[compressed(&[0x41, 0x42, 0x43, 0xffff])]);
        assert_eq!(decode_gen5_text(&file), vec!["ABC"]);
    }

    // ---------------------------------------------------------------- Gen 5 text encoding and append

    fn hex_bytes(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .map(|b| match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                other => panic!("not hex: {}", other as char),
            })
            .collect();
        assert_eq!(digits.len() % 2, 0);
        digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect()
    }

    /// A one-language text bank (the `/a/0/0/3` message file format) with `entries`, encrypted
    /// independently of the production encoder.
    fn one_language_text_bank(entries: &[&str]) -> Vec<u8> {
        let table_end = 4 + entries.len() * 8;
        let mut table = Vec::new();
        let mut strings = Vec::new();
        for (id, text) in entries.iter().enumerate() {
            let mut words: Vec<u16> = text
                .chars()
                .map(|c| if c == ' ' { 0xfffe } else { c as u16 })
                .collect();
            words.push(0xffff);
            let offset = table_end + strings.len();
            table.extend_from_slice(&(offset as u32).to_le_bytes());
            table.extend_from_slice(&(words.len() as u16).to_le_bytes());
            table.extend_from_slice(&0u16.to_le_bytes());
            let mut key = ((u32::from(id as u16) + 3).wrapping_mul(0x2983) & 0xffff) as u16;
            for word in words {
                strings.extend_from_slice(&(word ^ key).to_le_bytes());
                key = key.rotate_left(3);
            }
        }
        let block_size = table_end + strings.len();
        let mut out = Vec::new();
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(block_size as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&(block_size as u32).to_le_bytes());
        out.extend_from_slice(&table);
        out.extend_from_slice(&strings);
        out
    }

    #[test]
    fn encode_gen5_text_uses_the_message_key_and_space_code() {
        assert_eq!(encode_gen5_text(0, "").unwrap(), hex_bytes("7683"));
        assert_eq!(encode_gen5_text(0, "A B").unwrap(), hex_bytes("c87c6be41d2206ed"));
        assert_eq!(
            encode_gen5_text(28, "Intercambiar").unwrap(),
            hex_bytes("9406863635b768ba1fd00d83151bcddb64dd5fe8d641c80d2f92")
        );
        assert_eq!(
            encode_gen5_text(29, "Combatir").unwrap(),
            hex_bytes("23306e83611802c067034418e9c1740ccf9f")
        );
        assert_eq!(
            encode_gen5_text(30, "Esperando a tu amigo...").unwrap(),
            hex_bytes("a65969cfa678d6c6ec3590ace3670f3c36e3ef1a19d6e6b3419ed9f1478d5d6b8e5973cfb178dcc6b035dfaca36794c3")
        );
    }

    #[test]
    fn encode_gen5_text_writes_a_space_not_the_line_break_code() {
        // 0xFFFE is a line break in Gen 5 message text: "Esperando a tu amigo..." showed as
        // "Esperando" / "a" in the game's message box.
        let msg_id = 30u16;
        let bytes = encode_gen5_text(msg_id, "a b").unwrap();
        let mut key = ((u32::from(msg_id) + 3).wrapping_mul(0x2983) & 0xffff) as u16;
        let words: Vec<u16> = bytes
            .chunks(2)
            .map(|pair| {
                let word = u16::from_le_bytes([pair[0], pair[1]]) ^ key;
                key = key.rotate_left(3);
                word
            })
            .collect();
        assert_eq!(words, vec![0x61, 0x20, 0x62, 0xffff]);
    }

    #[test]
    fn encode_gen5_text_round_trips_through_the_decoder() {
        let texts = ["Hola amigo", "Esperando a tu amigo...", "Intercambiar", "Combatir"];
        let (bank, ids) = append_gen5_text_bank(&one_language_text_bank(&[]), &texts).unwrap();
        assert_eq!(ids, vec![0, 1, 2, 3]);
        assert_eq!(decode_gen5_text(&bank), texts);
    }

    #[test]
    fn append_gen5_text_bank_keeps_the_old_entries_and_returns_their_ids() {
        let old = one_language_text_bank(&["Hola", "Mundo"]);
        let link = ["Intercambiar", "Combatir", "Esperando a tu amigo..."];
        let (new, ids) = append_gen5_text_bank(&old, &link).unwrap();
        assert_eq!(ids, vec![2, 3, 4]);
        let mut want = vec!["Hola", "Mundo"];
        want.extend(link);
        assert_eq!(decode_gen5_text(&new), want);

        // Header: one language, five lines, max block = block size = file - 16.
        assert_eq!(u16::from_le_bytes(new[0..2].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(new[2..4].try_into().unwrap()), 5);
        let max_block = u32::from_le_bytes(new[4..8].try_into().unwrap());
        assert_eq!(u32::from_le_bytes(new[8..12].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(new[12..16].try_into().unwrap()), 16);
        let block_size = u32::from_le_bytes(new[16..20].try_into().unwrap());
        assert_eq!(block_size as usize, new.len() - 16);
        assert_eq!(max_block, block_size);

        // Old entries keep their length and reserved word; their offsets shift by the three new
        // 8-byte table entries and the old encrypted string bytes stay identical.
        let old_table_end = 4 + 2 * 8;
        let new_table_end = 4 + 5 * 8;
        let old_strings = &old[16 + old_table_end..];
        assert_eq!(
            &new[16 + new_table_end..16 + new_table_end + old_strings.len()],
            old_strings
        );
        for i in 0..2 {
            let old_at = 16 + 4 + i * 8;
            let new_at = 16 + 4 + i * 8;
            let old_offset = u32::from_le_bytes(old[old_at..old_at + 4].try_into().unwrap());
            let new_offset = u32::from_le_bytes(new[new_at..new_at + 4].try_into().unwrap());
            assert_eq!(new_offset, old_offset + 3 * 8, "entry {i} offset");
            assert_eq!(&new[new_at + 4..new_at + 8], &old[old_at + 4..old_at + 8]);
        }
        // The appended entries point at the appended strings, in order.
        let mut cursor = 16 + new_table_end + old_strings.len();
        for (i, text) in link.iter().enumerate() {
            let at = 16 + 4 + (2 + i) * 8;
            let offset = u32::from_le_bytes(new[at..at + 4].try_into().unwrap()) as usize;
            let words = u16::from_le_bytes(new[at + 4..at + 6].try_into().unwrap()) as usize;
            assert_eq!(offset, cursor - 16);
            let bytes = &new[16 + offset..16 + offset + words * 2];
            assert_eq!(bytes, encode_gen5_text(ids[i], text).unwrap().as_slice());
            cursor += words * 2;
        }
        assert_eq!(cursor - 16, block_size as usize);
    }

    #[test]
    fn append_gen5_text_bank_refuses_banks_that_are_not_one_language() {
        let valid = one_language_text_bank(&["Hola"]);
        let mut two = valid.clone();
        two[0..2].copy_from_slice(&2u16.to_le_bytes());
        let err = append_gen5_text_bank(&two, &["x"]).unwrap_err();
        assert!(err.contains("one-language"), "clear error, got: {err}");
        let mut offset = valid.clone();
        offset[12..16].copy_from_slice(&20u32.to_le_bytes());
        assert!(append_gen5_text_bank(&offset, &["x"]).unwrap_err().contains("one-language"));
        assert!(append_gen5_text_bank(&valid[..12], &["x"]).is_err());
        let mut short = valid.clone();
        short[16..20].copy_from_slice(&8u32.to_le_bytes());
        assert!(append_gen5_text_bank(&short, &["x"]).is_err());
        let mut outside = valid;
        outside[20..24].copy_from_slice(&0x100u32.to_le_bytes());
        assert!(append_gen5_text_bank(&outside, &["x"]).is_err());
    }

    // ---------------------------------------------------------------- NDS and NARC

    #[test]
    fn narc_files_splits_the_subfiles() {
        let archive = narc(&[b"one", b"", b"three"]);
        assert_eq!(narc_files(&archive).unwrap(), vec![b"one".as_slice(), b"", b"three"]);
    }

    #[test]
    fn narc_files_rejects_what_is_not_an_archive() {
        assert!(narc_files(b"not a narc at all").is_err());
        // A NARC cut off before its GMIF block.
        let mut archive = narc(&[b"one"]);
        archive.truncate(0x18);
        assert!(narc_files(&archive).is_err());
    }

    #[test]
    fn nds_file_finds_a_file_by_path() {
        let series = narc(&[b"bank"]);
        let rom = nds_rom(&series);
        assert_eq!(nds_file(&rom, "a/0/0/2").unwrap(), Some(series.as_slice()));
        assert_eq!(nds_file(&rom, "a/0/0/3").unwrap(), None);
        assert_eq!(nds_file(&rom, "b/1/1/1").unwrap(), None);
    }

    #[test]
    fn nds_file_rejects_a_rom_without_a_file_system() {
        let rom = vec![0u8; 0x400];
        assert!(nds_file(&rom, "a/0/0/2").is_err());
    }

    // ---------------------------------------------------------------- species names

    #[test]
    fn species_names_reads_the_species_bank_and_skips_the_others() {
        // A first bank with enough entries but another game's text, then the species names.
        let decoy: Vec<String> = (0..700).map(|i| format!("item{i}")).collect();
        let species = bank(660, &[]);
        let rom = nds_rom(&narc(&[&bank_buffer(&decoy), &bank_buffer(&species)]));
        let names = species_names(&rom).expect("names");
        assert_eq!(names, species);
        assert_eq!(names[25], "Pikachu");
        assert_eq!(names[649], "NAME649");
    }

    #[test]
    fn species_names_drops_the_empty_entries_at_the_end() {
        // 651 names, then padding: the bank keeps its 651 entries (retail index 650 is a name).
        let mut names = bank(651, &[]);
        assert_eq!(names.len(), 651);
        let mut padded = names.clone();
        padded.resize(660, String::new());
        let rom = nds_rom(&narc(&[&bank_buffer(&padded)]));
        assert_eq!(species_names(&rom).expect("names"), names);
        names.truncate(651);
        // A bank below 650 entries is not the species names.
        let short = bank(649, &[]);
        let rom = nds_rom(&narc(&[&bank_buffer(&short)]));
        assert!(species_names(&rom).is_err());
    }

    #[test]
    fn species_names_restores_the_gender_signs() {
        let names = bank(651, &[(26, "Nidoran\u{246e}")]);
        let rom = rom_with(&names);
        assert_eq!(species_names(&rom).expect("names")[26], "Nidoran♀");
    }

    #[test]
    fn species_names_needs_the_name_archive() {
        let rom = vec![0u8; 0x400];
        assert!(species_names(&rom).is_err());
        // A ROM whose a/0/0/2 is not a NARC.
        let rom = nds_rom(b"not a narc");
        assert!(species_names(&rom).is_err());
    }

    #[test]
    fn species_names_from_file_reads_the_same_names() {
        let rom = rom_with(&bank(651, &[]));
        let (from_file, table) = with_rom_file(&rom, |path| {
            (
                species_names_from_file(path),
                species_table(path),
            )
        });
        let names = species_names(&rom).expect("names");
        assert_eq!(from_file.expect("names from the file"), names);
        assert_eq!(table.expect("table"), species_table_from_names(&names).expect("table"));
    }

    /// `f` with a temporary file holding `rom`, removed afterwards.
    fn with_rom_file<T>(rom: &[u8], f: impl FnOnce(&Path) -> T) -> T {
        let path = std::env::temp_dir().join(format!(
            "ryu-names-{}-{}.nds",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        /// Removes the file even when the test panics inside `f`.
        struct Remove<'a>(&'a Path);
        impl Drop for Remove<'_> {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0);
            }
        }
        std::fs::write(&path, rom).expect("write the test ROM");
        let _remove = Remove(&path);
        f(&path)
    }

    // ---------------------------------------------------------------- the species table

    /// 650 retail names (`NAME<id>`), as a retail game would have them.
    fn retail_names() -> Vec<String> {
        let mut names = bank(650, &[]);
        names.truncate(650);
        names
    }

    #[test]
    fn species_table_leaves_the_retail_numbers_alone() {
        let names = retail_names();
        let table = species_table_from_names(&names).expect("table");
        assert_eq!(table["map"].as_array().unwrap().len(), 650);
        for i in 1..=649 {
            assert_eq!(table["map"][i], json!(i), "retail number {i}");
        }
        assert_eq!(table["map"][0], json!(0));
        assert_eq!(table["max"], json!(649));
        assert_eq!(table["fake"], Value::Null);
        assert_eq!(table["items"], Value::Null);
    }

    #[test]
    fn species_table_maps_the_hack_numbers_by_name() {
        let mut names = retail_names();
        names.resize(700, String::new());
        names[660] = "Pikachu".into(); // the hack's own number for a retail Pokémon
        names[661] = "Fletchinder".into();
        names[662] = "Fletchindr".into(); // shortened to fit: souldew's in-order match
        names[663] = "UnownB".into(); // a named form of a species
        names[664] = "Mega Charizard".into(); // a form word in front of the species
        names[665] = "VulpixAlola".into(); // …or behind it
        let table = species_table_from_names(&names).expect("table");
        assert_eq!(table["map"][660], json!(25));
        assert_eq!(table["map"][661], json!(662));
        assert_eq!(table["map"][662], json!(662));
        assert_eq!(table["map"][663], json!(201));
        assert_eq!(table["map"][664], json!(6));
        assert_eq!(table["map"][665], json!(37));
        assert_eq!(table["max"], json!(699));
        assert_eq!(table["fake"], Value::Null);
    }

    #[test]
    fn species_table_marks_what_the_dex_does_not_have() {
        let mut names = retail_names();
        names.resize(700, String::new());
        names[660] = "Morfobot".into(); // the hack's own Pokémon
        names[661] = "Egg".into();
        names[662] = "bad egg".into();
        names[663] = "Huevo".into(); // a translated Egg: still no Pokémon, still named
        names[664] = "".into();
        let table = species_table_from_names(&names).expect("table");
        assert_eq!(table["map"][660], json!(0));
        for i in [661, 662, 663, 664] {
            assert_eq!(table["map"][i], json!(0), "id {i}");
        }
        let fake = table["fake"].as_object().expect("fake is an object");
        assert_eq!(fake.get("660").and_then(|v| v.as_str()), Some("Morfobot"));
        assert_eq!(fake.get("663").and_then(|v| v.as_str()), Some("Huevo"));
        assert!(fake.get("661").is_none(), "Egg is no Pokémon");
        assert!(fake.get("662").is_none(), "Bad Egg is no Pokémon");
        assert!(fake.get("664").is_none(), "an unnamed slot names nothing");
    }

    #[test]
    fn species_table_keeps_the_shape_the_party_port_reads() {
        let table = species_table_from_names(&retail_names()).expect("table");
        let keys: Vec<&str> = table.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["map", "fake", "max", "items"]);
        assert!(species_table_from_names(&[]).is_err(), "a ROM without names has no table");
        // The `port::party5` reader takes it as its `sp5` (a window with no team reads as none).
        let read = crate::port::party5::read_party5("00".repeat(8), Some(json!({ "sp5": table })));
        assert!(matches!(read, Ok(None)), "the party port takes the table: {read:?}");
    }

    #[test]
    fn species_table_takes_the_item_names_of_the_hack() {
        let items = item_bank(700, &["Master Ball", "Ultra Ball", "Great Ball", "Poké Ball"]);
        let table = species_table_from_names_and_items(&retail_names(), Some(&items))
            .expect("table");
        let list = table["items"].as_array().expect("the items are a list");
        assert_eq!(list.len(), 700);
        assert_eq!(list[0], json!("Ninguno"));
        assert_eq!(list[1], json!("Master Ball"));
        // Without item names (a retail ROM) the field stays null, as it was.
        assert_eq!(
            species_table_from_names(&retail_names()).expect("table")["items"],
            Value::Null
        );
    }

    #[test]
    fn species_table_fills_the_item_names_read_from_the_rom() {
        let mut items = item_bank(1179, &["Master Ball", "Ultraball", "Superball", "Poké Ball"]);
        items[1100] = "Booster Energy".into();
        let rom = nds_rom(&narc(&[
            &bank_buffer(&bank(1086, &[])),
            &bank_buffer(&items),
        ]));
        let (names, read) = with_rom_file(&rom, |path| {
            (
                species_names_from_file(path).expect("names"),
                species_table(path).expect("table"),
            )
        });
        assert_eq!(read["max"], json!(names.len() - 1));
        let list = read["items"].as_array().expect("the hack's items");
        assert_eq!(list.len(), 1179);
        assert_eq!(list[1100], json!("Booster Energy"));
        assert_eq!(read, species_table_from_names_and_items(&names, Some(&items)).expect("table"));
    }

    // ---------------------------------------------------------------- item names

    /// An item bank of `count` entries whose first four items are `balls`.
    fn item_bank(count: usize, balls: &[&str]) -> Vec<String> {
        let mut names: Vec<String> = (0..count).map(|i| format!("ITEM{i}")).collect();
        names[0] = "Ninguno".into();
        for (i, ball) in balls.iter().enumerate() {
            names[i + 1] = (*ball).to_string();
        }
        names
    }

    #[test]
    fn item_names_reads_the_item_bank_and_drops_the_padding() {
        let mut items = item_bank(640, &["Master Ball", "Ultra Ball", "Great Ball", "Poké Ball"]);
        items.resize(660, String::new());
        let rom = nds_rom(&narc(&[&bank_buffer(&retail_names()), &bank_buffer(&items)]));
        let names = item_names(&rom).expect("item names").expect("the bank");
        assert_eq!(names.len(), 640);
        assert_eq!(names[0], "Ninguno");
        assert_eq!(names[1], "Master Ball");
        assert_eq!(names[4], "Poké Ball");
        assert_eq!(names[639], "ITEM639");
    }

    #[test]
    fn item_names_accepts_every_languages_balls() {
        let lists = [
            // Spanish, French and German: a translated hack writes its own spellings.
            ["Master Ball", "Ultraball", "Superball", "Poké Ball"],
            ["Master Ball", "Hyper Ball", "Super Ball", "Poké Ball"],
            ["Meisterball", "Hyperball", "Superball", "Pokéball"],
        ];
        for balls in lists {
            let rom = nds_rom(&narc(&[&bank_buffer(&item_bank(640, &balls))]));
            let names = item_names(&rom).expect("item names").expect("the bank");
            assert_eq!(names[2], balls[1], "{balls:?}");
        }
    }

    #[test]
    fn item_names_returns_none_for_the_retail_items() {
        // The retail games' 639 items are the app's own numbers already.
        let balls = ["Master Ball", "Ultra Ball", "Great Ball", "Poké Ball"];
        let rom = nds_rom(&narc(&[&bank_buffer(&item_bank(639, &balls))]));
        assert_eq!(item_names(&rom).expect("item names"), None);
        // A larger bank whose first items are no balls is not the item list.
        let rom = nds_rom(&narc(&[&bank_buffer(&item_bank(
            700,
            &["Potion", "Super Potion", "Revive", "Antidote"],
        ))]));
        assert_eq!(item_names(&rom).expect("item names"), None);
    }

    #[test]
    fn item_names_needs_the_name_archive() {
        let rom = vec![0u8; 0x400];
        assert!(item_names(&rom).is_err());
        // A ROM whose a/0/0/2 is not a NARC.
        let rom = nds_rom(b"not a narc");
        assert!(item_names(&rom).is_err());
    }

    // ---------------------------------------------------------------- name folding

    #[test]
    fn name_key_folds_case_accents_and_gender_signs() {
        assert_eq!(name_key("Pikachu"), "PIKACHU");
        assert_eq!(name_key("Mr. Mime"), "MRMIME");
        assert_eq!(name_key("Flabébé"), "FLABEBE");
        assert_eq!(name_key("Brüllschweif"), "BRULLSCHWEIF");
        assert_eq!(name_key("Nidoran♀"), "NIDORANF");
        assert_eq!(name_key("Nidoran♂"), "NIDORANM");
        assert_eq!(name_key("Farfetch\u{2019}d"), "FARFETCHD");
        assert_eq!(name_key("―――"), "");
    }

    // ---------------------------------------------------------------- the real ROM

    /// FNV-1a 64 of the table's JSON text, so the whole table can be compared against souldew's.
    fn fnv1a64(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    }

    /// The oracle: `node oracle.mjs <rom>` in souldew printed these (see the task's scratch dir) —
    /// `gen5Species` + `gen5ItemNames` through `LiveTables.withSpecies` for the real ROM.
    #[test]
    #[ignore = "needs the ROM: RYU_ROM=<path to a Gen 5 .nds> cargo test names -- --ignored"]
    fn reads_the_real_rom_like_souldew() {
        let Ok(rom) = std::env::var("RYU_ROM") else {
            eprintln!("RYU_ROM is not set: nothing to compare against");
            return;
        };
        let started = std::time::Instant::now();
        let names = species_names_from_file(Path::new(&rom)).expect("species names");
        let elapsed = started.elapsed();
        let started = std::time::Instant::now();
        let table = species_table(Path::new(&rom)).expect("species table");
        let table_elapsed = started.elapsed();

        assert_eq!(names.len(), 1086, "the bank the oracle picked");
        assert_eq!(names[1], "Bulbasaur");
        assert_eq!(names[713], "Fletchling");
        assert_eq!(names[887], "Blipbug");
        assert_eq!(names[25], "Pikachu");
        assert_eq!(names[649], "Genesect");
        assert_eq!(names[1085], "Pecharunt");
        // Every one of the 1086 names, as souldew's `gen5Species` reads them.
        assert_eq!(
            fnv1a64(serde_json::to_string(&names).expect("names as JSON").as_bytes()),
            0xd916_27c9_cc6f_ed8b,
            "names"
        );
        // The whole table, byte for byte, as souldew's `sp5` would be (its items included).
        assert_eq!(
            fnv1a64(table.to_string().as_bytes()),
            0x2fa5_8f97_e655_3cd9,
            "table: {}",
            table
        );
        // The hack's own item names (Boundless Black 2: 1,179, numbered its own way).
        let items = table["items"].as_array().expect("the items are a list");
        assert_eq!(items.len(), 1179);
        assert_eq!(items[0], json!("Ninguno"), "the games' empty item");
        assert_eq!(items[1], json!("Master Ball"));
        assert_eq!(items[4], json!("Poké Ball"));
        assert_eq!(items[1100], json!("???"));
        assert_eq!(table["max"], json!(1085));
        assert_eq!(table["map"][1], json!(1));
        assert_eq!(table["map"][713], json!(661));
        assert_eq!(table["map"][887], json!(824));
        assert_eq!(table["fake"].as_object().unwrap().len(), 45);
        eprintln!("read {} names in {elapsed:?}, table in {table_elapsed:?}", names.len());
    }
}
