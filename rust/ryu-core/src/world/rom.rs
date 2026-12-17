//! Patching a Boundless ROM image so every zone's event file carries ghost NPC entries, the
//! global script 10250 runs the link menu (trade or battle), and the link menu texts are appended
//! to the global script message bank.
//!
//! The patch works only from bytes the caller hands in: the input image is read, and the result is
//! one output image of the same length. The zone event archive (`/a/1/2/6.narc` in the games'
//! naming, found through the FNT by path) is parsed out of the ROM, each zone event file gets six
//! ghost NPC entries appended after its own NPC section; the script message archive
//! (`/a/0/0/3.narc`, file 208 = `SCRIPT_TEXT_GLOBAL_COMMON`) gets the three link texts appended to
//! its one-language text bank; and the global scripts archive (`/a/0/5/6.narc`, file 1250 =
//! global script 10250) gets its unused stub replaced with the link menu script of
//! [`super::link`]. All three archives are rebuilt and placed by the same rules: the own slot
//! first, otherwise the first 0x200-aligned free gap below the DS-mode readable limit after every
//! region the ROM already uses. Their FAT entries, the header's used-ROM-size when a new end goes
//! past it, and the header checksum are updated.
//!
//! The patched image is meant for **DS mode**: it moves/edits the NTR content, so the DSi
//! extended-header digests/hashes no longer match (the DSi regions themselves are left intact).
//!
//! See [`super::ghosts`] for the ghost entries themselves and [`super::link`] for the trade
//! script and offer records.

use crate::names;
use crate::world::ghosts::{GhostSlot, GHOST_SLOTS, GHOST_UIDS};
use crate::world::link::{
    GLOBAL_SCRIPTS_PATH, LINK_TEXTS, SCRIPT_TEXT_FILE_INDEX, SCRIPT_TEXT_PATH,
    TRADE_SCRIPT_FILE_INDEX, TRADE_SCRIPT_ID, UNUSED_SCRIPT_10250, link_script_file,
};

/// The path of the zone event archive in the ROM's FNT (the games' `/a/1/2/6.narc`).
pub const ZONE_EVENTS_PATH: &str = "a/1/2/6";

/// The zone event file header: the init offset and the four section counts.
const ZONE_HEADER_SIZE: usize = 8;
const ZONE_INIT_OFFSET: usize = 0x00;
const ZONE_BG_COUNT: usize = 4;
const ZONE_NPC_COUNT: usize = 5;
const ZONE_WARP_COUNT: usize = 6;
const ZONE_TRIGGER_COUNT: usize = 7;
const ZONE_BG_SIZE: usize = 0x14;
const ZONE_NPC_SIZE: usize = 0x24;
const ZONE_WARP_SIZE: usize = 0x14;
const ZONE_TRIGGER_SIZE: usize = 0x16;

/// One NPC entry of a zone event file.
const NPC_UID: usize = 0x00;
const NPC_SPRITE: usize = 0x02;
const NPC_MOVE_CODE: usize = 0x04;
const NPC_EVENT_TYPE: usize = 0x06;
const NPC_SPAWN_FLAG: usize = 0x08;
const NPC_SCRIPT: usize = 0x0a;
const NPC_FACE_DIR: usize = 0x0c;
const NPC_PARAMS: usize = 0x0e;
const NPC_PARAMS_LEN: usize = 0x0a;
const NPC_IS_RAIL: usize = 0x18;
const NPC_GRID_X: usize = 0x1c;
const NPC_GRID_Z: usize = 0x1e;
const NPC_HEIGHT: usize = 0x20;
/// The NPC face direction for down (`0` up, `1` down, `2` left, `3` right).
const FACE_DOWN: u16 = 1;
/// The largest NPC count a zone event file's one-byte count can hold.
const MAX_ZONE_NPCS: usize = u8::MAX as usize;

/// The NDS header's used-ROM-size word.
const HEADER_USED_SIZE: usize = 0x80;
/// The NDS header's checksum word, and the header bytes it covers.
const HEADER_CRC_AT: usize = 0x15e;
const HEADER_CRC_LEN: usize = 0x15e;
/// The smallest image with the whole NDS header we read and rewrite.
const NDS_HEADER_SIZE: usize = 0x200;

/// Where the rebuilt archive goes in the ROM padding.
const PLACEMENT_ALIGN: usize = 0x200;

const NARC_MAGIC: u32 = 0x4352_414e; // "NARC"
const NARC_BTAF: u32 = 0x4641_5442; // "BTAF"
const NARC_GMIF: u32 = 0x4649_4d47; // "GMIF"

/// A ROM image with the ghost NPCs added to every zone, and what the patch did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchedRom {
    /// The patched image: the same length as the input, with the rebuilt archive in its padding.
    pub image: Vec<u8>,
    /// What the patch patched, skipped and relocated.
    pub report: PatchReport,
}

/// What [`patch_rom`] patched, skipped and relocated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchReport {
    /// The FAT id [`ZONE_EVENTS_PATH`] resolved to through the FNT.
    pub file_id: usize,
    /// How many subfiles the zone event archive holds.
    pub files: usize,
    /// How many zone event files received the ghost entries.
    pub zones_patched: usize,
    /// Subfile indices skipped because they are empty or not zone event files.
    pub skipped_not_event: Vec<usize>,
    /// Subfile indices skipped because they already use a ghost uid or cannot hold six more NPCs.
    pub skipped_conflict: Vec<usize>,
    /// The zone events archive's `(start, end)` in the ROM before the patch.
    pub old_archive: (usize, usize),
    /// The rebuilt zone events archive's `(start, end)` in the ROM after the patch.
    pub new_archive: (usize, usize),
    /// The FAT id [`GLOBAL_SCRIPTS_PATH`] resolved to through the FNT.
    pub script_file_id: usize,
    /// The global scripts archive's `(start, end)` in the ROM before the patch.
    pub script_old_archive: (usize, usize),
    /// The rebuilt global scripts archive's `(start, end)` in the ROM after the patch.
    pub script_new_archive: (usize, usize),
    /// The FAT id [`SCRIPT_TEXT_PATH`] resolved to through the FNT.
    pub text_file_id: usize,
    /// The script text archive's `(start, end)` in the ROM before the patch.
    pub text_old_archive: (usize, usize),
    /// The rebuilt script text archive's `(start, end)` in the ROM after the patch.
    pub text_new_archive: (usize, usize),
    /// The message ids of the appended link texts, in [`LINK_TEXTS`] order
    /// (`Intercambiar`, `Combatir`, the waiting message).
    pub text_ids: [u16; 3],
    /// Whether the header's used-ROM-size had to grow to cover a new archive end.
    pub used_size_updated: bool,
}

/// Adds the ghost NPC entries to every zone event file of `rom`.
///
/// Pure and deterministic: `rom` is only read, the returned image is the one copy, and the image is
/// never grown past its length. The rebuilt archive goes in the padding after the last file; the
/// archive's FAT entry, the header's used-ROM-size (when the new end goes past it) and the header
/// checksum are updated. A ROM already patched with ghost entries is refused.
pub fn patch_rom(rom: &[u8]) -> Result<PatchedRom, String> {
    if rom.len() < NDS_HEADER_SIZE {
        return Err("not a DS ROM: its header is cut off".into());
    }
    // Zone events archive: add the ghost NPCs to every zone event file.
    let archive = names::nds_rom_file(rom, ZONE_EVENTS_PATH)?
        .ok_or_else(|| format!("no {ZONE_EVENTS_PATH} (zone events archive) in the ROM"))?;
    if archive.start >= archive.end || archive.end > rom.len() {
        return Err(format!("{ZONE_EVENTS_PATH} has an empty or out-of-range FAT entry"));
    }
    let original = &rom[archive.start..archive.end];
    let blocks = narc_blocks(original)?;
    let files = names::narc_files(original)?;
    let mut rebuilt_files = Vec::with_capacity(files.len());
    let mut report = PatchReport {
        file_id: archive.id,
        files: files.len(),
        zones_patched: 0,
        skipped_not_event: Vec::new(),
        skipped_conflict: Vec::new(),
        old_archive: (archive.start, archive.end),
        new_archive: (0, 0),
        script_file_id: 0,
        script_old_archive: (0, 0),
        script_new_archive: (0, 0),
        text_file_id: 0,
        text_old_archive: (0, 0),
        text_new_archive: (0, 0),
        text_ids: [0; 3],
        used_size_updated: false,
    };
    for (index, file) in files.iter().enumerate() {
        match patch_zone_event(file) {
            ZoneAction::Patched(bytes) => {
                report.zones_patched += 1;
                rebuilt_files.push(bytes);
            }
            ZoneAction::SkippedNotEvent => {
                report.skipped_not_event.push(index);
                rebuilt_files.push(file.to_vec());
            }
            ZoneAction::SkippedConflict => {
                report.skipped_conflict.push(index);
                rebuilt_files.push(file.to_vec());
            }
            ZoneAction::AlreadyPatched => {
                return Err(format!(
                    "the ROM is already patched with ghost NPCs (zone file {index})"
                ));
            }
        }
    }
    let rebuilt = rebuild_narc(original, &blocks, &rebuilt_files)?;

    // Script message archive: append the link menu texts to the global-common bank (file 208).
    let text_archive = names::nds_rom_file(rom, SCRIPT_TEXT_PATH)?
        .ok_or_else(|| format!("no {SCRIPT_TEXT_PATH} (script message archive) in the ROM"))?;
    if text_archive.start >= text_archive.end || text_archive.end > rom.len() {
        return Err(format!(
            "{SCRIPT_TEXT_PATH} has an empty or out-of-range FAT entry"
        ));
    }
    let text_original = &rom[text_archive.start..text_archive.end];
    let text_blocks = narc_blocks(text_original)?;
    let mut text_files: Vec<Vec<u8>> = names::narc_files(text_original)?
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect();
    let text_bank = text_files.get(SCRIPT_TEXT_FILE_INDEX).ok_or_else(|| {
        format!(
            "{SCRIPT_TEXT_PATH} has no file {SCRIPT_TEXT_FILE_INDEX} for the script message bank"
        )
    })?;
    let decoded = names::decode_gen5_text(text_bank);
    if decoded.len() >= LINK_TEXTS.len()
        && decoded[decoded.len() - LINK_TEXTS.len()..]
            .iter()
            .zip(LINK_TEXTS.iter())
            .all(|(have, want)| have == want)
    {
        return Err(format!(
            "the ROM is already patched with the link texts (global script {TRADE_SCRIPT_ID})"
        ));
    }
    let (new_bank, ids) = names::append_gen5_text_bank(text_bank, &LINK_TEXTS)?;
    let text_ids: [u16; 3] = ids.try_into().map_err(|_| {
        "internal error: the link text bank append did not return three ids".to_string()
    })?;
    text_files[SCRIPT_TEXT_FILE_INDEX] = new_bank;
    let text_rebuilt = rebuild_narc(text_original, &text_blocks, &text_files)?;
    report.text_file_id = text_archive.id;
    report.text_old_archive = (text_archive.start, text_archive.end);
    report.text_ids = text_ids;

    // Global scripts archive: replace the unused script 10250 with our link menu script.
    let script_archive = names::nds_rom_file(rom, GLOBAL_SCRIPTS_PATH)?
        .ok_or_else(|| format!("no {GLOBAL_SCRIPTS_PATH} (global scripts archive) in the ROM"))?;
    if script_archive.start >= script_archive.end || script_archive.end > rom.len() {
        return Err(format!(
            "{GLOBAL_SCRIPTS_PATH} has an empty or out-of-range FAT entry"
        ));
    }
    let script_original = &rom[script_archive.start..script_archive.end];
    let script_blocks = narc_blocks(script_original)?;
    let mut script_files: Vec<Vec<u8>> = names::narc_files(script_original)?
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect();
    let script_file = script_files.get(TRADE_SCRIPT_FILE_INDEX).ok_or_else(|| {
        format!(
            "{GLOBAL_SCRIPTS_PATH} has no file {TRADE_SCRIPT_FILE_INDEX} for global script \
             {TRADE_SCRIPT_ID}"
        )
    })?;
    let link_script = link_script_file(text_ids);
    if script_file.as_slice() == link_script.as_slice() {
        return Err(format!(
            "the ROM is already patched with the link script (global script {TRADE_SCRIPT_ID})"
        ));
    }
    if script_file.as_slice() != UNUSED_SCRIPT_10250 {
        return Err(format!(
            "global script {TRADE_SCRIPT_ID} (file {TRADE_SCRIPT_FILE_INDEX} of \
             {GLOBAL_SCRIPTS_PATH}) is not the unused stub the patch replaces; refusing to \
             overwrite a script the ROM may use"
        ));
    }
    script_files[TRADE_SCRIPT_FILE_INDEX] = link_script;
    let script_rebuilt = rebuild_narc(script_original, &script_blocks, &script_files)?;
    report.script_file_id = script_archive.id;
    report.script_old_archive = (script_archive.start, script_archive.end);

    // Place and write the three rebuilt archives in turn: each placement sees the earlier ones'
    // new FAT entries, so they never overlap.
    let fat = names::nds_fat(rom)?;
    let mut image = rom.to_vec();
    let (start, end) = place_archive(&image, fat, archive.fat_at, archive.start, rebuilt.len())?;
    image[start..end].copy_from_slice(&rebuilt);
    put_u32(&mut image, archive.fat_at, start as u32);
    put_u32(&mut image, archive.fat_at + 4, end as u32);

    let (script_start, script_end) = place_archive(
        &image,
        fat,
        script_archive.fat_at,
        script_archive.start,
        script_rebuilt.len(),
    )?;
    image[script_start..script_end].copy_from_slice(&script_rebuilt);
    put_u32(&mut image, script_archive.fat_at, script_start as u32);
    put_u32(&mut image, script_archive.fat_at + 4, script_end as u32);

    let (text_start, text_end) = place_archive(
        &image,
        fat,
        text_archive.fat_at,
        text_archive.start,
        text_rebuilt.len(),
    )?;
    image[text_start..text_end].copy_from_slice(&text_rebuilt);
    put_u32(&mut image, text_archive.fat_at, text_start as u32);
    put_u32(&mut image, text_archive.fat_at + 4, text_end as u32);

    let old_used = u32_at(&image, HEADER_USED_SIZE) as usize;
    let new_used = old_used.max(end).max(script_end).max(text_end);
    if new_used > old_used {
        put_u32(&mut image, HEADER_USED_SIZE, new_used as u32);
        report.used_size_updated = true;
    }
    let crc = header_crc(&image[..HEADER_CRC_LEN]);
    put_u16(&mut image, HEADER_CRC_AT, crc);
    report.new_archive = (start, end);
    report.script_new_archive = (script_start, script_end);
    report.text_new_archive = (text_start, text_end);
    Ok(PatchedRom { image, report })
}

/// The field values a ghost NPC entry starts with: only the uid, sprite, facing and sentinel tile
/// are set; movement, event type, spawn flag, script, params, rail and height stay zero.
fn ghost_entry(slot: &GhostSlot) -> [u8; ZONE_NPC_SIZE] {
    let mut entry = [0u8; ZONE_NPC_SIZE];
    put_u16(&mut entry, NPC_UID, slot.uid);
    put_u16(&mut entry, NPC_SPRITE, slot.sprite);
    put_u16(&mut entry, NPC_MOVE_CODE, 0);
    put_u16(&mut entry, NPC_EVENT_TYPE, 0);
    put_u16(&mut entry, NPC_SPAWN_FLAG, 0);
    put_u16(&mut entry, NPC_SCRIPT, 0);
    put_u16(&mut entry, NPC_FACE_DIR, FACE_DOWN);
    entry[NPC_PARAMS..NPC_PARAMS + NPC_PARAMS_LEN].fill(0);
    put_u32(&mut entry, NPC_IS_RAIL, 0);
    put_u16(&mut entry, NPC_GRID_X, slot.sentinel.0);
    put_u16(&mut entry, NPC_GRID_Z, slot.sentinel.1);
    put_u32(&mut entry, NPC_HEIGHT, 0);
    entry
}

/// One zone event file's header, read and checked against the section sizes.
struct ZoneHeader {
    init_offset: u32,
    bg: usize,
    npc: usize,
    warp: usize,
    trigger: usize,
}

impl ZoneHeader {
    fn npc_start(&self) -> usize {
        ZONE_HEADER_SIZE + self.bg * ZONE_BG_SIZE
    }

    fn npc_end(&self) -> usize {
        self.npc_start() + self.npc * ZONE_NPC_SIZE
    }

    fn sections_end(&self) -> usize {
        self.npc_end() + self.warp * ZONE_WARP_SIZE + self.trigger * ZONE_TRIGGER_SIZE
    }
}

/// The header of a zone event file, or `None` when the file is empty or not one (the init offset
/// does not line up with the section sizes, or the sections do not fit).
fn parse_zone_header(file: &[u8]) -> Option<ZoneHeader> {
    if file.len() < ZONE_HEADER_SIZE {
        return None;
    }
    let header = ZoneHeader {
        init_offset: u32_at(file, ZONE_INIT_OFFSET),
        bg: usize::from(file[ZONE_BG_COUNT]),
        npc: usize::from(file[ZONE_NPC_COUNT]),
        warp: usize::from(file[ZONE_WARP_COUNT]),
        trigger: usize::from(file[ZONE_TRIGGER_COUNT]),
    };
    // The init script table starts four bytes after the init offset word and right after the
    // trigger section.
    let init_at = usize::try_from(header.init_offset).ok()?.checked_add(4)?;
    if init_at != header.sections_end() || init_at > file.len() {
        return None;
    }
    Some(header)
}

/// What [`patch_zone_event`] did with one subfile.
enum ZoneAction {
    Patched(Vec<u8>),
    SkippedNotEvent,
    SkippedConflict,
    AlreadyPatched,
}

/// Appends the ghost NPC entries after the zone event file's NPC section, shifting the warps,
/// triggers and init scripts intact and adjusting the header's init offset and NPC count.
fn patch_zone_event(file: &[u8]) -> ZoneAction {
    let Some(header) = parse_zone_header(file) else {
        return ZoneAction::SkippedNotEvent;
    };
    let npc_start = header.npc_start();
    let mut uid_conflict = false;
    for i in 0..header.npc {
        let at = npc_start + i * ZONE_NPC_SIZE;
        let uid = u16_at(file, at + NPC_UID);
        let sprite = u16_at(file, at + NPC_SPRITE);
        let sentinel = (
            u16_at(file, at + NPC_GRID_X),
            u16_at(file, at + NPC_GRID_Z),
        );
        if GHOST_SLOTS
            .iter()
            .any(|slot| slot.uid == uid && slot.sprite == sprite && slot.sentinel == sentinel)
        {
            return ZoneAction::AlreadyPatched;
        }
        if GHOST_UIDS.contains(&uid) {
            uid_conflict = true;
        }
    }
    let added = GHOST_SLOTS.len() * ZONE_NPC_SIZE;
    if uid_conflict || header.npc + GHOST_SLOTS.len() > MAX_ZONE_NPCS {
        return ZoneAction::SkippedConflict;
    }
    let mut out = Vec::with_capacity(file.len() + added);
    out.extend_from_slice(&file[..header.npc_end()]);
    for slot in &GHOST_SLOTS {
        out.extend_from_slice(&ghost_entry(slot));
    }
    out.extend_from_slice(&file[header.npc_end()..]);
    put_u32(&mut out, ZONE_INIT_OFFSET, header.init_offset + added as u32);
    out[ZONE_NPC_COUNT] = (header.npc + GHOST_SLOTS.len()) as u8;
    ZoneAction::Patched(out)
}

/// One block of a NARC archive, its full bytes (header included).
struct NarcBlock<'a> {
    magic: u32,
    bytes: &'a [u8],
}

/// The blocks of a NARC archive, failing closed on a damaged one.
fn narc_blocks(narc: &[u8]) -> Result<Vec<NarcBlock<'_>>, String> {
    if narc.len() < 0x10 || u32_at(narc, 0) != NARC_MAGIC {
        return Err("not a NARC archive".into());
    }
    let header_size = usize::from(u16_at(narc, 0x0c));
    if header_size < 0x10 || header_size > narc.len() {
        return Err("damaged NARC: bad header size".into());
    }
    let mut blocks = Vec::new();
    let mut at = header_size;
    while at + 8 <= narc.len() {
        let magic = u32_at(narc, at);
        let size = u32_at(narc, at + 4) as usize;
        let end = at
            .checked_add(size)
            .filter(|end| size >= 8 && *end <= narc.len())
            .ok_or("damaged NARC: a block runs past its end")?;
        blocks.push(NarcBlock { magic, bytes: &narc[at..end] });
        if magic == NARC_GMIF {
            break;
        }
        at = end;
    }
    if !blocks.iter().any(|block| block.magic == NARC_BTAF) {
        return Err("damaged NARC: no BTAF block".into());
    }
    if !blocks.iter().any(|block| block.magic == NARC_GMIF) {
        return Err("damaged NARC: no GMIF block".into());
    }
    Ok(blocks)
}

/// Rebuilds a NARC archive with `files` substituted for its subfiles, keeping every other block
/// (the BTNF name table) and the header as they were.
fn rebuild_narc(
    original: &[u8],
    blocks: &[NarcBlock<'_>],
    files: &[Vec<u8>],
) -> Result<Vec<u8>, String> {
    let header_size = usize::from(u16_at(original, 0x0c));
    let data_len: usize = files.iter().map(Vec::len).sum();
    let btaf_size = 12 + files.len() * 8;
    let mut btaf = Vec::with_capacity(btaf_size);
    btaf.extend_from_slice(&NARC_BTAF.to_le_bytes());
    btaf.extend_from_slice(&(btaf_size as u32).to_le_bytes());
    btaf.extend_from_slice(&(files.len() as u32).to_le_bytes());
    let mut at = 0usize;
    for file in files {
        btaf.extend_from_slice(&(at as u32).to_le_bytes());
        at += file.len();
        btaf.extend_from_slice(&(at as u32).to_le_bytes());
    }
    let mut body = Vec::new();
    for block in blocks {
        match block.magic {
            NARC_BTAF => body.extend_from_slice(&btaf),
            NARC_GMIF => {
                body.extend_from_slice(&NARC_GMIF.to_le_bytes());
                body.extend_from_slice(&((8 + data_len) as u32).to_le_bytes());
                for file in files {
                    body.extend_from_slice(file);
                }
            }
            _ => body.extend_from_slice(block.bytes),
        }
    }
    let total = header_size + body.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&original[..header_size]);
    put_u32(&mut out, 0x08, total as u32);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Header fields (offset, size) of the regions a ROM holds outside the FAT: the ARM9 and ARM7
/// binaries, their overlay tables, the FNT and the FAT themselves.
const HEADER_REGIONS: [(usize, usize); 6] =
    [(0x20, 0x2C), (0x30, 0x3C), (0x40, 0x44), (0x48, 0x4C), (0x50, 0x54), (0x58, 0x5C)];
/// The banner's offset in the header, and the largest banner (DSi, version 0x0103).
const HEADER_BANNER: usize = 0x68;
const BANNER_MAX_LEN: usize = 0x23C0;
/// The RSA signature NDS ROMs keep right after the used size the header declares.
const RSA_SIGNATURE_LEN: usize = 0x88;

/// The NDS header's unit code: bit 1 marks a DSi-enhanced/exclusive ROM.
const HEADER_UNIT_CODE: usize = 0x12;
const DSI_UNIT_BIT: u8 = 0x02;
/// The DSi header's TWL ROM region start, in 0x80000-byte units: reads at or above it are
/// redirected in DS mode, so the patched image must stay below it.
const HEADER_DSI_REGION_START: usize = 0x92;
const DSI_REGION_UNIT: usize = 1 << 19;
/// Header + secure area: always occupied.
const HEADER_SECURE_END: usize = 0x4000;
/// DSi storage regions (offset, size fields); the NTR digest area (0x1E0/0x1E4) is a hash range
/// over the NTR content, not storage, and is intentionally not occupied.
const DSI_STORAGE_REGIONS: [(usize, usize); 7] = [
    (0x1C0, 0x1CC), // ARM9i
    (0x1D0, 0x1DC), // ARM7i
    (0x1E8, 0x1EC), // TWL digest area
    (0x1F0, 0x1F4), // sector hashtable
    (0x1F8, 0x1FC), // block hashtable
    (0x220, 0x224), // modcrypt area 1
    (0x228, 0x22C), // modcrypt area 2
];

/// Where the patched image can be read: in DS mode an enhanced ROM's cart interface redirects
/// reads at or above `DSiRegionStart << 19`; ordinary ROMs are readable to the image end.
fn readable_limit(rom: &[u8]) -> usize {
    let unit = rom.get(HEADER_UNIT_CODE).copied().unwrap_or(0);
    if unit & DSI_UNIT_BIT != 0 {
        let units = rom
            .get(HEADER_DSI_REGION_START..HEADER_DSI_REGION_START + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
            .unwrap_or(0);
        if units != 0 {
            return units.saturating_mul(DSI_REGION_UNIT).min(rom.len());
        }
    }
    rom.len()
}

/// The occupied intervals of the ROM below `limit`: the header/secure area, every FAT file except
/// the zone events archive itself, the NTR header regions and banner, the NTR used-size RSA
/// signature, and for DSi headers the DSi storage regions.
fn occupied_intervals(
    rom: &[u8],
    fat: (usize, usize),
    archive_fat_at: usize,
    limit: usize,
) -> Result<Vec<(usize, usize)>, String> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut add = |start: usize, len: usize| {
        if len == 0 || start >= limit {
            return;
        }
        let end = start.saturating_add(len).min(limit);
        if end > start {
            out.push((start, end));
        }
    };
    add(0, HEADER_SECURE_END);
    let (at, len) = fat;
    let table = at
        .checked_add(len)
        .and_then(|end| rom.get(at..end))
        .ok_or("the FAT runs past the end of the ROM")?;
    for (index, entry) in table.as_chunks::<8>().0.iter().enumerate() {
        let start = u32_at(entry, 0) as usize;
        let end = u32_at(entry, 4) as usize;
        if end > rom.len() {
            return Err(format!(
                "the FAT names a file past the end of the ROM (0x{end:X} > 0x{:X})",
                rom.len()
            ));
        }
        if at + index * 8 == archive_fat_at {
            continue;
        }
        if end > start {
            add(start, end - start);
        }
    }
    let field = |at: usize| -> usize { rom.get(at..at + 4).map_or(0, |b| u32_at(b, 0) as usize) };
    for (offset, size) in HEADER_REGIONS {
        let (start, len) = (field(offset), field(size));
        if len > 0 {
            if start.saturating_add(len) > rom.len() {
                return Err(format!(
                    "the header names data past the end of the ROM (0x{:X} > 0x{:X})",
                    start.saturating_add(len), rom.len()
                ));
            }
            add(start, len);
        }
    }
    let banner = field(HEADER_BANNER);
    if banner != 0 {
        add(banner, BANNER_MAX_LEN);
    }
    let used = field(HEADER_USED_SIZE);
    if used != 0 {
        if used > rom.len() {
            return Err(format!(
                "the header names data past the end of the ROM (0x{used:X} > 0x{:X})",
                rom.len()
            ));
        }
        add(used, RSA_SIGNATURE_LEN);
    }
    let unit = rom.get(HEADER_UNIT_CODE).copied().unwrap_or(0);
    if unit & DSI_UNIT_BIT != 0 {
        for (offset, size) in DSI_STORAGE_REGIONS {
            let (start, len) = (field(offset), field(size));
            if len > 0 {
                if start.saturating_add(len) > rom.len() {
                    return Err(format!(
                        "the header names data past the end of the ROM (0x{:X} > 0x{:X})",
                        start.saturating_add(len), rom.len()
                    ));
                }
                add(start, len);
            }
        }
    }
    out.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(out.len());
    for (start, end) in out {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    Ok(merged)
}

/// Place the rebuilt archive in the first 0x200-aligned free interval below the readable limit that
/// fits it, preferring the archive's own original slot when the rebuilt archive still fits there.
/// Fails with the sizes when no free interval can hold it; the old archive's bytes may stay.
fn place_archive(
    rom: &[u8],
    fat: (usize, usize),
    archive_fat_at: usize,
    old_start: usize,
    archive_len: usize,
) -> Result<(usize, usize), String> {
    let limit = readable_limit(rom);
    let occupied = occupied_intervals(rom, fat, archive_fat_at, limit)?;
    let align_up = |value: usize| -> Option<usize> {
        value
            .checked_add(PLACEMENT_ALIGN - 1)
            .map(|end| end & !(PLACEMENT_ALIGN - 1))
    };
    let fits_free = |start: usize, end_limit: usize| -> Option<usize> {
        if !start.is_multiple_of(PLACEMENT_ALIGN) {
            return None;
        }
        let end = start.checked_add(archive_len)?;
        (end <= end_limit).then_some(end)
    };
    // Prefer the original archive slot if the rebuilt archive fits there without hitting anything
    // else (the old archive itself is not in `occupied`).
    if let Some(end) = fits_free(old_start, limit)
        && !occupied
            .iter()
            .any(|(start, end_occ)| old_start < *end_occ && *start < end)
    {
        return Ok((old_start, end));
    }
    let mut cursor = 0usize;
    for (start, end) in occupied.iter().copied().chain(std::iter::once((limit, limit))) {
        if start > cursor
            && let Some(aligned) = align_up(cursor)
            && let Some(fit_end) = fits_free(aligned, start)
        {
            return Ok((aligned, fit_end));
        }
        cursor = cursor.max(end);
    }
    Err(format!(
        "no free space below 0x{limit:X} for the patched zone events archive: it needs \
         0x{archive_len:X} bytes aligned to 0x{PLACEMENT_ALIGN:X}, and every gap the ROM's \
         occupied regions leave is too small"
    ))
}

/// The NDS header checksum at `0x15E`: CRC-16/MODBUS (reflected poly 0xA001, init 0xFFFF, no final
/// xor) over the header bytes before it.
fn header_crc(data: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn put_u16(out: &mut [u8], at: usize, value: u16) {
    out[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::ghosts::{SENTINEL_X, SENTINEL_Z};

    // ---------------------------------------------------------------- zone event fixtures

    const ADDED: usize = 6 * ZONE_NPC_SIZE;

    /// A zone event file: header, BG entries, NPC entries (`(uid, sprite, gridX, gridZ)`), warps,
    /// triggers and an init script tail. The bytes of every section are distinct patterns so a
    /// shifted or overwritten section is caught.
    fn zone_file(
        bg: usize,
        npcs: &[(u16, u16, u16, u16)],
        warp: usize,
        trigger: usize,
        init_tail: &[u8],
    ) -> Vec<u8> {
        let sections_end = ZONE_HEADER_SIZE
            + bg * ZONE_BG_SIZE
            + npcs.len() * ZONE_NPC_SIZE
            + warp * ZONE_WARP_SIZE
            + trigger * ZONE_TRIGGER_SIZE;
        let mut out = Vec::new();
        out.extend_from_slice(&((sections_end - 4) as u32).to_le_bytes());
        out.extend_from_slice(&[bg as u8, npcs.len() as u8, warp as u8, trigger as u8]);
        out.extend_from_slice(&vec![0xb1; bg * ZONE_BG_SIZE]);
        for (i, &(uid, sprite, grid_x, grid_z)) in npcs.iter().enumerate() {
            let mut entry = vec![0u8; ZONE_NPC_SIZE];
            entry[0x00..0x02].copy_from_slice(&uid.to_le_bytes());
            entry[0x02..0x04].copy_from_slice(&sprite.to_le_bytes());
            entry[0x04..0x06].copy_from_slice(&(2u16).to_le_bytes()); // moveCode
            entry[0x06..0x08].copy_from_slice(&(7u16 + i as u16).to_le_bytes()); // evType
            entry[0x08..0x0a].copy_from_slice(&(1u16).to_le_bytes()); // spawnFlag
            entry[0x0a..0x0c].copy_from_slice(&(0x100u16 + i as u16).to_le_bytes()); // script
            entry[0x0c..0x0e].copy_from_slice(&(1u16).to_le_bytes()); // faceDir
            entry[0x0e..0x18].fill(0x5a); // params
            entry[0x18..0x1c].copy_from_slice(&0xdead_beefu32.to_le_bytes()); // isRail
            entry[0x1c..0x1e].copy_from_slice(&grid_x.to_le_bytes());
            entry[0x1e..0x20].copy_from_slice(&grid_z.to_le_bytes());
            entry[0x20..0x24].copy_from_slice(&0x0003_0000u32.to_le_bytes()); // height
            out.extend_from_slice(&entry);
        }
        out.extend_from_slice(&vec![0xc2; warp * ZONE_WARP_SIZE]);
        out.extend_from_slice(&vec![0xd3; trigger * ZONE_TRIGGER_SIZE]);
        out.extend_from_slice(init_tail);
        out
    }

    /// What the patched ROM must append for a ghost: written here by the spec's offsets, not by
    /// the production code.
    fn expected_ghost(uid: u16, sprite: u16) -> Vec<u8> {
        let mut entry = vec![0u8; ZONE_NPC_SIZE];
        entry[0x00..0x02].copy_from_slice(&uid.to_le_bytes());
        entry[0x02..0x04].copy_from_slice(&sprite.to_le_bytes());
        // +0x04 moveCode 0, +0x06 evType 0, +0x08 spawnFlag 0, +0x0A script 0
        entry[0x0c..0x0e].copy_from_slice(&1u16.to_le_bytes()); // faceDir down
        // +0x0E..+0x17 params 0, +0x18 isRail 0
        entry[0x1c..0x1e].copy_from_slice(&SENTINEL_X.to_le_bytes());
        entry[0x1e..0x20].copy_from_slice(&SENTINEL_Z.to_le_bytes());
        // +0x20 y 0
        entry
    }

    // ---------------------------------------------------------------- NARC fixtures

    /// A NARC holding `files` in the real games' layout (BTAF, BTNF, GMIF).
    fn narc(files: &[&[u8]]) -> Vec<u8> {
        let btaf_size = 12 + files.len() * 8;
        let data_len: usize = files.iter().map(|f| f.len()).sum();
        let mut out = vec![0u8; 0x10];
        out[0..4].copy_from_slice(b"NARC");
        out[4..6].copy_from_slice(&0xfffeu16.to_le_bytes()); // BOM 0xFEFF
        out[6..8].copy_from_slice(&0x0100u16.to_le_bytes()); // version
        out[0x0c..0x0e].copy_from_slice(&0x10u16.to_le_bytes()); // header size
        out[0x0e..0x10].copy_from_slice(&3u16.to_le_bytes()); // BTAF, BTNF, GMIF
        out.extend_from_slice(b"BTAF");
        out.extend_from_slice(&(btaf_size as u32).to_le_bytes());
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        let mut at = 0usize;
        for file in files {
            out.extend_from_slice(&(at as u32).to_le_bytes());
            at += file.len();
            out.extend_from_slice(&(at as u32).to_le_bytes());
        }
        out.extend_from_slice(b"BTNF");
        out.extend_from_slice(&0x10u32.to_le_bytes());
        out.extend_from_slice(&[0x04, 0, 0, 0, 0, 0, 1, 0]);
        out.extend_from_slice(b"GMIF");
        out.extend_from_slice(&((8 + data_len) as u32).to_le_bytes());
        for file in files {
            out.extend_from_slice(file);
        }
        let total = out.len();
        out[8..12].copy_from_slice(&(total as u32).to_le_bytes());
        out
    }

    /// The unused script 10250 stub the real ROM holds before the patch.
    const STUB_SCRIPT_10250: [u8; 16] = [
        0x02, 0x00, 0x00, 0x00, 0x13, 0xfd, 0x2e, 0x00, 0x30, 0x00, 0x2f, 0x00, 0x02, 0x00,
        0x00, 0x00,
    ];

    /// The synthetic text bank has two old entries, so the three link texts get ids 2, 3, 4.
    const LINK_TEXT_IDS: [u16; 3] = [2, 3, 4];

    fn pinned_link_script() -> Vec<u8> {
        crate::world::link::link_script_file(LINK_TEXT_IDS)
    }

    /// A one-language text bank (the `/a/0/0/3` message file format) with `entries`, encrypted
    /// independently of the production encoder.
    fn sample_text_bank(entries: &[&str]) -> Vec<u8> {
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

    /// The default script message archive: 209 files, only files 0, 207 and 208 non-empty; 208 is
    /// the two-entry bank the patch appends the link texts to.
    fn default_text_files() -> Vec<Vec<u8>> {
        let mut files = vec![Vec::new(); SCRIPT_TEXT_FILE_INDEX + 1];
        files[0] = b"text-0".to_vec();
        files[207] = b"text-207".to_vec();
        files[208] = sample_text_bank(&["Hola", "Mundo"]);
        files
    }

    fn default_text_archive() -> Vec<u8> {
        let files = default_text_files();
        let refs: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
        narc(&refs)
    }



    /// The default script archive: 1251 files, only file 1250 (`a/0/5/6` script 10250) and its
    /// neighbour carry bytes, the rest are empty.
    fn default_script_files() -> Vec<Vec<u8>> {
        let mut files = vec![Vec::new(); 1251];
        files[1249] = b"neighbour-script".to_vec();
        files[1250] = STUB_SCRIPT_10250.to_vec();
        files
    }

    // ---------------------------------------------------------------- NDS fixtures

    /// The NDS header checksum, written independently of the production code.
    fn header_crc16(header: &[u8]) -> u16 {
        let mut crc = 0xffffu16;
        for &byte in header {
            crc ^= u16::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
            }
        }
        crc
    }

    const SCRIPT_ARCHIVE_AT: usize = 0x10000;
    /// Free padding the fixture leaves after the script archive before the text archive, so a
    /// grown link script still fits its own slot.
    const SCRIPT_TEXT_GAP: usize = 0x400;

    fn default_script_archive() -> Vec<u8> {
        let files = default_script_files();
        let refs: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
        narc(&refs)
    }

    /// A minimal NDS image with `/a/1/2/6` (zone events) and `/a/0/5/6` (global scripts) as NARCs,
    /// and a `tail-file` (not in the FNT, just a FAT entry) at `tail_at`, of length `image_len`.
    fn build_rom_with_script(
        files: &[Vec<u8>],
        tail_at: usize,
        script_files: &[Vec<u8>],
        script_at: usize,
        image_len: usize,
        used_size: u32,
    ) -> Vec<u8> {
        let refs: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
        let archive = narc(&refs);
        let script_refs: Vec<&[u8]> = script_files.iter().map(Vec::as_slice).collect();
        let script_archive = narc(&script_refs);
        let text_files = default_text_files();
        let text_refs: Vec<&[u8]> = text_files.iter().map(Vec::as_slice).collect();
        let text_archive = narc(&text_refs);
        let archive_at = 0x5000usize;
        let archive_end = archive_at + archive.len();
        let tail = b"tail-file";
        let tail_end = tail_at + tail.len();
        let script_end = script_at + script_archive.len();
        let after_script = script_end.max(tail_end).max(0x4000);
        let text_at = ((after_script + 0x1ff) & !0x1ff) + SCRIPT_TEXT_GAP;
        let text_end = text_at + text_archive.len();
        assert!(archive_end <= tail_at, "fixture: archive overlaps the tail file");
        assert!(tail_end <= image_len, "fixture: tail file past the image");
        assert!(script_end <= image_len, "fixture: script archive past the image");
        assert!(text_end <= image_len, "fixture: text archive past the image");
        assert!(
            tail_end <= script_at || script_end <= tail_at,
            "fixture: tail overlaps the script archive"
        );
        assert!(
            tail_end <= text_at || text_end <= tail_at,
            "fixture: tail overlaps the text archive"
        );
        // FNT: root, a, a/1, a/1/2 (files "0","6","7": ids 0,1,2), a/0, a/0/5 (file "6": id 3)
        // and a/0/0 (file "3": id 4).
        let mut fnt = vec![0u8; 7 * 8];
        let root_at = fnt.len() as u32;
        fnt.extend_from_slice(&[0x81, b'a', 1, 0, 0]); // root -> dir a (1)
        let a_at = fnt.len() as u32;
        fnt.extend_from_slice(&[0x81, b'1', 2, 0, 0x81, b'0', 4, 0, 0]); // a -> dirs 1 (2), 0 (4)

        let a1_at = fnt.len() as u32;
        fnt.extend_from_slice(&[0x81, b'2', 3, 0, 0]); // a/1 -> dir 2 (3)
        let a12_at = fnt.len() as u32;
        fnt.extend_from_slice(&[0x01, b'0', 0x01, b'6', 0x01, b'7', 0]); // files 0, 6, 7
        let a0_at = fnt.len() as u32;
        fnt.extend_from_slice(&[0x81, b'5', 5, 0, 0x81, b'0', 6, 0, 0]); // a/0 -> dirs 5, 6
        let a05_at = fnt.len() as u32;
        fnt.extend_from_slice(&[0x01, b'6', 0]); // a/0/5: file "6" (id 3)
        let a00_at = fnt.len() as u32;
        fnt.extend_from_slice(&[0x01, b'3', 0]); // a/0/0: file "3" (id 4)
        let fnt_size = fnt.len();
        for (slot, at, file_id) in [
            (0usize, root_at, 0u16),
            (1, a_at, 0),
            (2, a1_at, 0),
            (3, a12_at, 0),
            (4, a0_at, 0),
            (5, a05_at, 3),
            (6, a00_at, 4),
        ] {
            fnt[slot * 8..slot * 8 + 4].copy_from_slice(&at.to_le_bytes());
            fnt[slot * 8 + 4..slot * 8 + 6].copy_from_slice(&file_id.to_le_bytes());
        }
        let fnt_at = 0x4000usize;
        let fat_at = fnt_at + fnt_size;
        let fat_size = 5 * 8;
        let data_at = 0x4100usize;
        let dummy = b"file0";
        let mut out = vec![0u8; image_len];
        out[0x0c..0x10].copy_from_slice(b"IREO");
        out[0x40..0x44].copy_from_slice(&(fnt_at as u32).to_le_bytes());
        out[0x44..0x48].copy_from_slice(&(fnt_size as u32).to_le_bytes());
        out[0x48..0x4c].copy_from_slice(&(fat_at as u32).to_le_bytes());
        out[0x4c..0x50].copy_from_slice(&(fat_size as u32).to_le_bytes());
        out[0x80..0x84].copy_from_slice(&used_size.to_le_bytes());
        out[fnt_at..fnt_at + fnt_size].copy_from_slice(&fnt);
        out[fat_at..fat_at + 4].copy_from_slice(&(data_at as u32).to_le_bytes());
        out[fat_at + 4..fat_at + 8]
            .copy_from_slice(&((data_at + dummy.len()) as u32).to_le_bytes());
        out[fat_at + 8..fat_at + 12].copy_from_slice(&(archive_at as u32).to_le_bytes());
        out[fat_at + 12..fat_at + 16].copy_from_slice(&(archive_end as u32).to_le_bytes());
        out[fat_at + 16..fat_at + 20].copy_from_slice(&(tail_at as u32).to_le_bytes());
        out[fat_at + 20..fat_at + 24].copy_from_slice(&(tail_end as u32).to_le_bytes());
        out[fat_at + 24..fat_at + 28].copy_from_slice(&(script_at as u32).to_le_bytes());
        out[fat_at + 28..fat_at + 32].copy_from_slice(&(script_end as u32).to_le_bytes());
        out[fat_at + 32..fat_at + 36].copy_from_slice(&(text_at as u32).to_le_bytes());
        out[fat_at + 36..fat_at + 40].copy_from_slice(&(text_end as u32).to_le_bytes());
        out[data_at..data_at + dummy.len()].copy_from_slice(dummy);
        out[archive_at..archive_end].copy_from_slice(&archive);
        out[script_at..script_end].copy_from_slice(&script_archive);
        out[text_at..text_end].copy_from_slice(&text_archive);
        out[tail_at..tail_end].copy_from_slice(tail);
        let crc = header_crc16(&out[..0x15e]);
        out[0x15e..0x160].copy_from_slice(&crc.to_le_bytes());
        out
    }

    fn build_rom(files: &[Vec<u8>], tail_at: usize, image_len: usize, used_size: u32) -> Vec<u8> {
        build_rom_with_script(
            files,
            tail_at,
            &default_script_files(),
            SCRIPT_ARCHIVE_AT,
            image_len,
            used_size,
        )
    }

    /// The three-fixture ROM: two zone event files (the first with every section non-empty, the
    /// second empty) and a four-byte zero file that is not a zone event file.
    fn sample_files() -> Vec<Vec<u8>> {
        vec![
            zone_file(1, &[(2, 77, 11, 16), (3, 78, 5, 6)], 1, 1, b"init-a"),
            zone_file(0, &[], 0, 0, b"init-b"),
            vec![0, 0, 0, 0],
        ]
    }

    fn sample_rom(used_size: u32) -> Vec<u8> {
        build_rom(&sample_files(), 0x6000, 0x20000, used_size)
    }

    // ---------------------------------------------------------------- rules

    #[test]
    fn an_unchanged_archive_reuses_its_original_slot_byte_identically() {
        // Only files the patcher skips: the rebuilt archive is the same length as the old one, so
        // it fits its own slot and stays there byte-identically.
        let files = vec![vec![0, 0, 0, 0], vec![0u8; 16]];
        let rom = build_rom(&files, 0x6000, 0x20000, 0x4010);
        let old = names::nds_file(&rom, ZONE_EVENTS_PATH)
            .expect("read")
            .expect("the zone archive")
            .to_vec();
        let patched = patch_rom(&rom).expect("patch");
        assert_eq!(patched.report.zones_patched, 0);
        assert_eq!(patched.report.skipped_not_event, vec![0, 1]);
        assert_eq!(patched.report.new_archive, patched.report.old_archive);
        let new = names::nds_file(&patched.image, ZONE_EVENTS_PATH)
            .expect("read")
            .expect("the zone archive")
            .to_vec();
        assert_eq!(new, old, "no zone changed, so the rebuilt archive is identical");
    }

    #[test]
    fn every_zone_gets_the_six_ghost_entries_and_keeps_the_rest_intact() {
        let rom = sample_rom(0x5000);
        let old_narc = names::nds_file(&rom, ZONE_EVENTS_PATH).unwrap().unwrap().to_vec();
        let patched = patch_rom(&rom).expect("patch");
        assert_eq!(patched.report.files, 3);
        assert_eq!(patched.report.zones_patched, 2);
        assert_eq!(patched.report.skipped_not_event, vec![2]);
        assert_eq!(patched.report.skipped_conflict, Vec::<usize>::new());

        let new_narc = names::nds_file(&patched.image, ZONE_EVENTS_PATH)
            .expect("read")
            .expect("the moved zone archive");
        let old_files = names::narc_files(&old_narc).expect("old files");
        let new_files = names::narc_files(new_narc).expect("new files");
        assert_eq!(new_files.len(), 3);
        assert_eq!(new_files[2], old_files[2], "not an event file: left byte-identical");

        for (index, old) in old_files.iter().enumerate().take(2) {
            let new = new_files[index];
            let bg = usize::from(old[4]);
            let npc = usize::from(old[5]);
            let npc_start = ZONE_HEADER_SIZE + bg * ZONE_BG_SIZE;
            let npc_end = npc_start + npc * ZONE_NPC_SIZE;
            assert_eq!(new.len(), old.len() + ADDED, "zone {index}: six entries appended");
            let old_init = u32::from_le_bytes(old[0..4].try_into().unwrap());
            let new_init = u32::from_le_bytes(new[0..4].try_into().unwrap());
            assert_eq!(new_init, old_init + ADDED as u32, "zone {index}: initOffset adjusted");
            assert_eq!(new[4], old[4], "zone {index}: BG count unchanged");
            assert_eq!(usize::from(new[5]), npc + 6, "zone {index}: NPC count + 6");
            assert_eq!(new[6..8], old[6..8], "zone {index}: warp/trigger counts unchanged");
            assert_eq!(
                &new[ZONE_HEADER_SIZE..npc_end],
                &old[ZONE_HEADER_SIZE..npc_end],
                "zone {index}: BG and existing NPC bytes intact"
            );
            let expected = [
                expected_ghost(0xc0, 239),
                expected_ghost(0xc1, 240),
                expected_ghost(0xc2, 239),
                expected_ghost(0xc3, 240),
                expected_ghost(0xc4, 239),
                expected_ghost(0xc5, 240),
            ];
            for (slot, bytes) in expected.iter().enumerate() {
                let at = npc_end + slot * ZONE_NPC_SIZE;
                assert_eq!(
                    &new[at..at + ZONE_NPC_SIZE],
                    bytes.as_slice(),
                    "zone {index}: ghost slot {slot} bytes"
                );
            }
            assert_eq!(
                &new[npc_end + ADDED..],
                &old[npc_end..],
                "zone {index}: warps, triggers and init scripts shift intact"
            );
            // The patched header still obeys the format's relation.
            let new_sections_end = ZONE_HEADER_SIZE
                + bg * ZONE_BG_SIZE
                + (npc + 6) * ZONE_NPC_SIZE
                + usize::from(old[6]) * ZONE_WARP_SIZE
                + usize::from(old[7]) * ZONE_TRIGGER_SIZE;
            assert_eq!(new_init + 4, new_sections_end as u32);
        }
    }

    /// Every byte outside the three new archives, their FAT entries and the header used-size /
    /// checksum fields must stay identical to the source ROM.
    fn assert_only_patch_bytes_changed(rom: &[u8], patched: &PatchedRom) {
        let mut excluded = vec![(0x80usize, 0x84usize), (0x15e, 0x160)];
        for path in [ZONE_EVENTS_PATH, crate::world::link::GLOBAL_SCRIPTS_PATH, SCRIPT_TEXT_PATH] {
            let old = names::nds_rom_file(rom, path).unwrap().expect("old archive");
            let new = names::nds_rom_file(&patched.image, path)
                .unwrap()
                .expect("new archive");
            excluded.push((old.fat_at, old.fat_at + 8));
            excluded.push((new.start, new.end));
        }
        excluded.sort_unstable();
        let mut cursor = 0usize;
        for (start, end) in excluded {
            if start > cursor {
                assert_eq!(
                    &patched.image[cursor..start],
                    &rom[cursor..start],
                    "bytes 0x{cursor:X}..0x{start:X} changed outside the allowed patch ranges"
                );
            }
            cursor = cursor.max(end).min(rom.len());
        }
        if cursor < rom.len() {
            assert_eq!(
                &patched.image[cursor..],
                &rom[cursor..],
                "bytes 0x{cursor:X}..0x{:X} changed outside the allowed patch ranges",
                rom.len()
            );
        }
    }

    /// The script file's offset table: relative s32 entries ending in 0xFD13, each pointing inside
    /// the file.
    fn assert_script_table_valid(file: &[u8]) {
        assert!(file.len() >= 6, "script file too short: {}", file.len());
        let mut at = 0usize;
        loop {
            assert!(at + 4 <= file.len(), "offset table runs past the file");
            let relative = i32::from_le_bytes(file[at..at + 4].try_into().unwrap());
            let target = (at + 4) as i64 + i64::from(relative);
            assert!(
                target >= (at + 4) as i64 && target < file.len() as i64,
                "offset entry at {at} points to {target} outside the script"
            );
            at += 4;
            assert!(at + 2 <= file.len(), "offset table has no 0xFD13 terminator");
            if file[at..at + 2] == 0xFD13u16.to_le_bytes() {
                at += 2;
                break;
            }
        }
        assert!(at < file.len(), "the script has no code after its offset table");
    }

    #[test]
    fn the_archive_moves_to_the_first_fitting_free_gap_and_updates_fat_and_header() {
        // Tail right after the old archive makes its slot too small for the grown archive; the
        // first gap after the FAT's data file is too small too (used size + RSA sits at 0x4200).
        let rom = build_rom(&sample_files(), 0x5100, 0x20000, 0x4200);
        let old = names::nds_rom_file(&rom, ZONE_EVENTS_PATH).unwrap().unwrap();
        let patched = patch_rom(&rom).expect("patch");
        assert_eq!(patched.report.file_id, old.id);
        assert_eq!(patched.report.old_archive, (old.start, old.end));
        let (start, end) = patched.report.new_archive;
        assert_eq!(start % 0x200, 0, "aligned to 0x200");
        assert_eq!(start, 0x4400, "first aligned position after the occupied RSA signature");
        assert_eq!(patched.image.len(), rom.len(), "never grows the image");

        let moved = names::nds_rom_file(&patched.image, ZONE_EVENTS_PATH)
            .expect("read")
            .expect("the archive");
        assert_eq!((moved.start, moved.end), (start, end));
        assert_eq!(moved.id, old.id);
        assert_eq!(moved.fat_at, old.fat_at, "same FAT entry");
        assert_eq!(
            &patched.image[moved.fat_at..moved.fat_at + 8],
            &[
                start as u8,
                (start >> 8) as u8,
                (start >> 16) as u8,
                (start >> 24) as u8,
                end as u8,
                (end >> 8) as u8,
                (end >> 16) as u8,
                (end >> 24) as u8
            ]
        );
        let used = u32::from_le_bytes(patched.image[0x80..0x84].try_into().unwrap());
        assert_eq!(
            used as usize,
            end.max(patched.report.script_new_archive.1)
                .max(patched.report.text_new_archive.1),
            "used size raised to cover all three new archive ends"
        );
        assert!(patched.report.used_size_updated);
        assert_only_patch_bytes_changed(&rom, &patched);
    }

    #[test]
    fn a_gap_smaller_than_the_archive_is_skipped() {
        let mut rom = build_rom(&sample_files(), 0x5100, 0x20000, 0x4010);
        // Block the large gap before the old archive with ARM9; the earlier gap is too small.
        let arm9_at = 0x4200usize;
        let arm9_len = 0xE00usize;
        rom[0x20..0x24].copy_from_slice(&(arm9_at as u32).to_le_bytes());
        rom[0x2c..0x30].copy_from_slice(&(arm9_len as u32).to_le_bytes());
        rom[arm9_at..arm9_at + arm9_len].fill(0xA9);
        fix_header_crc(&mut rom);
        let patched = patch_rom(&rom).expect("patch");
        assert_eq!(patched.report.new_archive.0, 0x5200, "gap after the tail file");
        assert!(patched.image[arm9_at..arm9_at + arm9_len].iter().all(|b| *b == 0xA9));
        assert_only_patch_bytes_changed(&rom, &patched);
    }

    #[test]
    fn the_rsa_signature_after_the_used_size_is_kept_clear() {
        let mut rom = build_rom(&sample_files(), 0x5100, 0x20000, 0x4010);
        let arm9_at = 0x4200usize;
        let arm9_len = 0xE00usize;
        rom[0x20..0x24].copy_from_slice(&(arm9_at as u32).to_le_bytes());
        rom[0x2c..0x30].copy_from_slice(&(arm9_len as u32).to_le_bytes());
        // The used-size RSA signature occupies 0x5200..0x5288, blocking the first post-tail slot.
        rom[0x80..0x84].copy_from_slice(&0x5200u32.to_le_bytes());
        fix_header_crc(&mut rom);
        let patched = patch_rom(&rom).expect("patch");
        assert_eq!(patched.report.new_archive.0, 0x5400);
        assert_eq!(&patched.image[0x5200..0x5288], &rom[0x5200..0x5288]);
    }

    #[test]
    fn a_rom_with_no_free_gap_that_fits_is_refused() {
        let script_len = default_script_archive().len();
        let script_end = SCRIPT_ARCHIVE_AT + script_len;
        let text_at = ((script_end + 0x1ff) & !0x1ff) + SCRIPT_TEXT_GAP;
        let image_len = text_at + default_text_archive().len();
        let mut rom = build_rom_with_script(
            &sample_files(),
            0x5100,
            &default_script_files(),
            SCRIPT_ARCHIVE_AT,
            image_len,
            0x4010,
        );
        let arm9_at = 0x4200usize;
        let arm9_len = 0xE00usize;
        rom[0x20..0x24].copy_from_slice(&(arm9_at as u32).to_le_bytes());
        rom[0x2c..0x30].copy_from_slice(&(arm9_len as u32).to_le_bytes());
        rom[arm9_at..arm9_at + arm9_len].fill(0xA9);
        // Block the gap between the tail file and the script archive with ARM7.
        let arm7_at = 0x5200usize;
        let arm7_len = SCRIPT_ARCHIVE_AT - arm7_at;
        rom[0x30..0x34].copy_from_slice(&(arm7_at as u32).to_le_bytes());
        rom[0x3c..0x40].copy_from_slice(&(arm7_len as u32).to_le_bytes());
        rom[arm7_at..arm7_at + arm7_len].fill(0xA7);
        fix_header_crc(&mut rom);
        let err = patch_rom(&rom).expect_err("no gap fits");
        assert!(err.contains("no free space"), "clear error, got: {err}");
        assert!(err.contains("0x"), "mentions the sizes, got: {err}");
    }

    fn fix_header_crc(rom: &mut [u8]) {
        let crc = header_crc16(&rom[..0x15e]);
        rom[0x15e..0x160].copy_from_slice(&crc.to_le_bytes());
    }

    fn put_region(rom: &mut [u8], offset_at: usize, size_at: usize, at: usize, len: usize, fill: u8) {
        rom[offset_at..offset_at + 4].copy_from_slice(&(at as u32).to_le_bytes());
        rom[size_at..size_at + 4].copy_from_slice(&(len as u32).to_le_bytes());
        rom[at..at + len].fill(fill);
    }

    #[test]
    fn a_dsi_rom_places_the_archive_below_the_readable_limit_in_an_earlier_gap() {
        // DSiRegionStart=1 -> DSiBase=0x80000. Everything below the limit is occupied except the
        // earlier gap 0x4105..0x5100; the large free space above 0x80000 is unreadable in DS mode.
        // The global scripts archive sits at 0x70000, below the limit.
        let mut rom = build_rom_with_script(
            &sample_files(),
            0x5100,
            &default_script_files(),
            0x70000,
            0x90000,
            0x4010,
        );
        rom[0x12] = 2; // DSi-enhanced
        rom[0x92..0x94].copy_from_slice(&1u16.to_le_bytes()); // DSiBase = 0x80000
        let arm9_at = 0x5200usize;
        let arm9_len = 0x70000usize - arm9_at;
        rom[0x20..0x24].copy_from_slice(&(arm9_at as u32).to_le_bytes());
        rom[0x2c..0x30].copy_from_slice(&(arm9_len as u32).to_le_bytes());
        rom[arm9_at..arm9_at + arm9_len].fill(0xA9);
        fix_header_crc(&mut rom);
        let patched = patch_rom(&rom).expect("patch");
        let (start, end) = patched.report.new_archive;
        assert!(start < 0x80000, "archive at 0x{start:X} is at/above DSiBase");
        assert_eq!(start, 0x4200, "placed in the earlier gap between files");
        assert!(end <= 0x5100);
        assert!(patched.image[arm9_at..arm9_at + arm9_len].iter().all(|b| *b == 0xA9));
        assert_only_patch_bytes_changed(&rom, &patched);
    }

    #[test]
    fn a_non_dsi_rom_ignores_the_extended_regions_and_the_dsi_limit() {
        let mut rom = build_rom(&sample_files(), 0x5100, 0x90000, 0x4010);
        rom[0x12] = 1; // DS only
        rom[0x92..0x94].copy_from_slice(&1u16.to_le_bytes());
        let arm9_at = 0x4200usize;
        let arm9_len = 0xE00usize;
        rom[0x20..0x24].copy_from_slice(&(arm9_at as u32).to_le_bytes());
        rom[0x2c..0x30].copy_from_slice(&(arm9_len as u32).to_le_bytes());
        rom[arm9_at..arm9_at + arm9_len].fill(0xA9);
        // A DSi-only region below the "limit": ignored for a non-DSi header.
        put_region(&mut rom, 0x1C0, 0x1CC, 0x5200, 0x100, 0x77);
        fix_header_crc(&mut rom);
        let patched = patch_rom(&rom).expect("patch");
        assert!(patched.report.new_archive.0 >= 0x80000 || patched.report.new_archive.0 == 0x5200);
    }

    #[test]
    fn the_header_checksum_is_the_crc16_of_the_header_before_it() {
        assert_eq!(header_crc16(b"123456789"), 0x4b37, "CRC-16/MODBUS check value");
        let rom = sample_rom(0x800);
        assert_eq!(
            u16::from_le_bytes(rom[0x15e..0x160].try_into().unwrap()),
            header_crc16(&rom[..0x15e]),
            "the fixture header starts valid"
        );
        let patched = patch_rom(&rom).expect("patch");
        let stored = u16::from_le_bytes(patched.image[0x15e..0x160].try_into().unwrap());
        assert_eq!(stored, header_crc16(&patched.image[..0x15e]));
        assert_ne!(
            stored,
            u16::from_le_bytes(rom[0x15e..0x160].try_into().unwrap()),
            "the used size changed, so the checksum did too"
        );
    }

    #[test]
    fn patching_an_already_patched_rom_is_refused() {
        let rom = sample_rom(0x5000);
        let patched = patch_rom(&rom).expect("first patch");
        let err = patch_rom(&patched.image).expect_err("second patch");
        assert!(err.contains("already patched"), "clear error, got: {err}");
    }

    #[test]
    fn zones_that_cannot_take_the_ghosts_are_skipped_and_reported() {
        let full: Vec<(u16, u16, u16, u16)> =
            (0..250u16).map(|i| (0x100 + i, 77, 1, 1)).collect();
        let files = vec![
            zone_file(1, &[(2, 77, 11, 16)], 0, 0, b"a"),
            zone_file(0, &[(0xc0, 12, 1, 1)], 0, 0, b"uid-conflict"),
            zone_file(0, &full, 0, 0, b"full"),
            zone_file(0, &[(3, 78, 4, 4)], 0, 0, b"ok"),
        ];
        let rom = build_rom(&files, 0x8000, 0x20000, 0x4010);
        let old_narc = names::nds_file(&rom, ZONE_EVENTS_PATH).unwrap().unwrap().to_vec();
        let patched = patch_rom(&rom).expect("patch");
        assert_eq!(patched.report.zones_patched, 2);
        assert_eq!(patched.report.skipped_conflict, vec![1, 2]);
        assert_eq!(patched.report.skipped_not_event, Vec::<usize>::new());
        let new_narc = names::nds_file(&patched.image, ZONE_EVENTS_PATH).unwrap().unwrap();
        let old_files = names::narc_files(&old_narc).unwrap();
        let new_files = names::narc_files(new_narc).unwrap();
        assert_eq!(new_files[1], old_files[1], "uid-conflict zone left unchanged");
        assert_eq!(new_files[2], old_files[2], "full zone left unchanged");
        assert_eq!(new_files[0].len(), old_files[0].len() + ADDED);
        assert_eq!(new_files[3].len(), old_files[3].len() + ADDED);
    }

    #[test]
    fn the_global_scripts_archive_gets_the_link_menu_script_and_keeps_its_other_files() {
        let rom = sample_rom(0x5000);
        let old_archive = names::nds_file(&rom, crate::world::link::GLOBAL_SCRIPTS_PATH)
            .unwrap()
            .unwrap()
            .to_vec();
        let old_files = names::narc_files(&old_archive).unwrap();
        let patched = patch_rom(&rom).expect("patch");
        let new_archive = names::nds_file(
            &patched.image,
            crate::world::link::GLOBAL_SCRIPTS_PATH,
        )
        .unwrap()
        .expect("the global scripts archive by path");
        let new_files = names::narc_files(new_archive).unwrap();
        assert_eq!(new_files.len(), old_files.len());
        assert_eq!(new_files[1250], pinned_link_script().as_slice());
        assert_script_table_valid(new_files[1250]);
        for (index, (old, new)) in old_files.iter().zip(new_files.iter()).enumerate() {
            if index != 1250 {
                assert_eq!(new, old, "script file {index} changed");
            }
        }
    }

    #[test]
    fn the_text_archive_gets_the_link_texts_and_keeps_its_other_files() {
        let rom = sample_rom(0x5000);
        let old_meta = names::nds_rom_file(&rom, SCRIPT_TEXT_PATH).unwrap().unwrap();
        let old_archive = names::nds_file(&rom, SCRIPT_TEXT_PATH).unwrap().unwrap().to_vec();
        let old_files = names::narc_files(&old_archive).unwrap();
        let old_decoded = names::decode_gen5_text(old_files[SCRIPT_TEXT_FILE_INDEX]);
        assert_eq!(old_decoded, vec!["Hola", "Mundo"]);

        let patched = patch_rom(&rom).expect("patch");
        assert_eq!(patched.report.text_file_id, old_meta.id);
        assert_eq!(patched.report.text_old_archive, (old_meta.start, old_meta.end));
        assert_eq!(patched.report.text_ids, LINK_TEXT_IDS);

        let new_archive = names::nds_file(&patched.image, SCRIPT_TEXT_PATH)
            .unwrap()
            .expect("the script text archive by path");
        let new_files = names::narc_files(new_archive).unwrap();
        assert_eq!(new_files.len(), old_files.len());
        let mut want = old_decoded;
        want.extend(LINK_TEXTS.iter().map(|text| text.to_string()));
        assert_eq!(
            names::decode_gen5_text(new_files[SCRIPT_TEXT_FILE_INDEX]),
            want,
            "old entries decode as before and the three link texts are appended"
        );
        for (index, (old, new)) in old_files.iter().zip(new_files.iter()).enumerate() {
            if index != SCRIPT_TEXT_FILE_INDEX {
                assert_eq!(new, old, "text file {index} changed");
            }
        }
        let moved = names::nds_rom_file(&patched.image, SCRIPT_TEXT_PATH).unwrap().unwrap();
        assert_eq!(moved.id, old_meta.id);
        assert_eq!((moved.start, moved.end), patched.report.text_new_archive);
        assert_only_patch_bytes_changed(&rom, &patched);
    }

    #[test]
    fn a_script_10250_that_is_not_the_unused_stub_is_refused() {
        let mut cases = Vec::new();
        let mut changed_stub = default_script_files();
        changed_stub[1250][15] = 1;
        cases.push(changed_stub);
        let mut used_script = default_script_files();
        used_script[1250] =
            b"\x02\x00\x00\x00\x13\xfd\x2e\x00\x30\x00\x2f\x00\x02\x00\x01\x00".to_vec();
        cases.push(used_script);
        let mut real_script = default_script_files();
        real_script[1250] = vec![0x0a; 54];
        cases.push(real_script);
        for (case, files) in cases.into_iter().enumerate() {
            let rom = build_rom_with_script(
                &sample_files(),
                0x6000,
                &files,
                SCRIPT_ARCHIVE_AT,
                0x20000,
                0x5000,
            );
            let Err(err) = patch_rom(&rom) else {
                panic!("case {case}: a used script 10250 must be refused");
            };
            assert!(
                err.contains("10250") && err.contains("stub"),
                "case {case}: clear error naming script 10250 and the stub, got: {err}"
            );
        }
        // A ROM already carrying our link menu script is refused as already patched.
        let mut already = default_script_files();
        already[1250] = pinned_link_script();
        let rom = build_rom_with_script(
            &sample_files(),
            0x6000,
            &already,
            SCRIPT_ARCHIVE_AT,
            0x20000,
            0x5000,
        );
        let Err(err) = patch_rom(&rom) else {
            panic!("an already patched script must be refused");
        };
        assert!(
            err.contains("already patched") && err.contains("10250"),
            "clear error, got: {err}"
        );
    }

    #[test]
    fn the_script_archive_is_patched_in_its_own_slot_when_it_fits() {
        let rom = sample_rom(0x5000);
        let old = names::nds_rom_file(&rom, crate::world::link::GLOBAL_SCRIPTS_PATH)
            .unwrap()
            .unwrap();
        let patched = patch_rom(&rom).expect("patch");
        let new = names::nds_rom_file(&patched.image, crate::world::link::GLOBAL_SCRIPTS_PATH)
            .unwrap()
            .unwrap();
        assert_eq!(
            (new.start, new.end),
            (old.start, old.end + pinned_link_script().len() - STUB_SCRIPT_10250.len())
        );
        assert_eq!(
            &patched.image[new.fat_at..new.fat_at + 8],
            &patched.image[old.fat_at..old.fat_at + 8],
            "the archive stays in its own FAT slot"
        );
        assert_eq!(new.id, old.id);
        assert_eq!(patched.report.script_file_id, old.id);
        assert_eq!(patched.report.script_old_archive, (old.start, old.end));
        assert_eq!(patched.report.script_new_archive, (new.start, new.end));
    }

    #[test]
    fn the_script_archive_moves_to_a_free_gap_when_its_own_slot_is_too_small() {
        let script_len = default_script_archive().len();
        let tail_at = SCRIPT_ARCHIVE_AT + script_len;
        let tail_end = tail_at + b"tail-file".len();
        let text_at = (tail_end + 0x1ff) & !0x1ff;
        let image_len = text_at + default_text_archive().len() + 0x800;
        let rom = build_rom_with_script(
            &sample_files(),
            tail_at,
            &default_script_files(),
            SCRIPT_ARCHIVE_AT,
            image_len,
            0x4010,
        );
        let old = names::nds_rom_file(&rom, crate::world::link::GLOBAL_SCRIPTS_PATH)
            .unwrap()
            .unwrap();
        let patched = patch_rom(&rom).expect("patch");
        let new = names::nds_rom_file(&patched.image, crate::world::link::GLOBAL_SCRIPTS_PATH)
            .unwrap()
            .unwrap();
        assert_ne!(new.start, old.start, "the own slot is too small for the grown archive");
        assert_eq!(new.start % 0x200, 0);
        assert_eq!((new.start, new.end), patched.report.script_new_archive);
        assert_eq!(patched.report.script_old_archive, (old.start, old.end));
        assert_eq!(new.id, old.id);
        let moved_zone = names::nds_rom_file(&patched.image, ZONE_EVENTS_PATH)
            .unwrap()
            .unwrap();
        assert!(
            new.end <= moved_zone.start || moved_zone.end <= new.start,
            "archives overlap"
        );
        assert_eq!(patched.image.len(), rom.len());
        // The script file is our bytes and the other files stay byte-identical.
        let new_archive = names::nds_file(&patched.image, crate::world::link::GLOBAL_SCRIPTS_PATH)
            .unwrap()
            .unwrap();
        let new_files = names::narc_files(new_archive).unwrap();
        assert_eq!(new_files[1250], pinned_link_script().as_slice());
        assert_script_table_valid(new_files[1250]);
        assert_eq!(new_files[1249], b"neighbour-script");
        assert_only_patch_bytes_changed(&rom, &patched);
    }

    #[test]
    fn the_ghost_table_matches_the_appended_entries() {
        assert_eq!(GHOST_SLOTS.len(), 6);
        for (slot, ghost) in GHOST_SLOTS.iter().enumerate() {
            assert_eq!(ghost.uid, 0xc0 + slot as u16);
            assert_eq!(ghost.friend_slot, (slot / 2) as u8);
            assert_eq!(ghost.sprite, if slot % 2 == 0 { 239 } else { 240 });
            assert_eq!(ghost.sentinel, (SENTINEL_X, SENTINEL_Z));
        }
    }

    // ---------------------------------------------------------------- the real ROM

    #[test]
    #[ignore = "reads the ROM named by RYU_ROM (512 MB, read only)"]
    fn the_real_rom_resolves_the_zone_events_at_473_and_patches_cleanly() {
        let path = std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read");
        let rom = std::fs::read(&path).expect("the ROM");
        let source_sha = {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(&rom);
            digest.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        assert!(
            source_sha.starts_with("33b30ffd"),
            "the source ROM must be the Boundless Black 2 image, got sha256 {source_sha}"
        );
        let archive = names::nds_rom_file(&rom, ZONE_EVENTS_PATH)
            .expect("file system")
            .expect("the zone events archive by path");
        assert_eq!(archive.id, 473, "the archive resolves to FAT id 473");
        assert_eq!(names::narc_files(&rom[archive.start..archive.end]).unwrap().len(), 881);
        let script_archive = names::nds_rom_file(&rom, GLOBAL_SCRIPTS_PATH)
            .expect("file system")
            .expect("the global scripts archive by path");
        assert_eq!(script_archive.id, 403, "the archive resolves to FAT id 403");
        let old_script_files = names::narc_files(&rom[script_archive.start..script_archive.end]).unwrap();
        assert_eq!(old_script_files.len(), 1819);
        assert_eq!(old_script_files[TRADE_SCRIPT_FILE_INDEX], UNUSED_SCRIPT_10250);
        let text_archive = names::nds_rom_file(&rom, SCRIPT_TEXT_PATH)
            .expect("file system")
            .expect("the script text archive by path");
        assert_eq!(text_archive.id, 350, "the text archive resolves to FAT id 350");
        let old_text_files =
            names::narc_files(&rom[text_archive.start..text_archive.end]).unwrap();
        let old_text_decoded =
            names::decode_gen5_text(old_text_files[SCRIPT_TEXT_FILE_INDEX]);
        assert_eq!(old_text_decoded.len(), 28, "the bank before the patch holds 28 entries");
        assert_eq!(
            u16::from_le_bytes(rom[0x15e..0x160].try_into().unwrap()),
            header_crc16(&rom[..0x15e]),
            "the real header checksum"
        );

        let patched = patch_rom(&rom).expect("patch the real ROM");
        let dsi_base = (u16::from_le_bytes(rom[0x92..0x94].try_into().unwrap()) as usize) << 19;
        assert_eq!(rom[0x12], 2, "Boundless Black 2 is a DSi-enhanced ROM");
        assert_eq!(dsi_base, 0x1DB00000, "DS-mode readable limit");
        assert!(
            patched.report.new_archive.0 < dsi_base,
            "archive at 0x{:X} is at/above DSiBase 0x{dsi_base:X}",
            patched.report.new_archive.0
        );
        let occupied = occupied_intervals(&rom, names::nds_fat(&rom).unwrap(), archive.fat_at, dsi_base).unwrap();
        let (start_occ, end_occ) = patched.report.new_archive;
        assert!(
            occupied.iter().all(|&(s, e)| end_occ <= s || e <= start_occ),
            "new archive overlaps an occupied interval"
        );
        assert_eq!(patched.report.file_id, 473);
        assert_eq!(patched.report.files, 881);
        assert_eq!(patched.report.zones_patched, 880, "all but the four-byte empty file 615");
        assert_eq!(patched.report.skipped_not_event, vec![615]);
        assert!(patched.report.skipped_conflict.is_empty());
        assert_eq!(patched.report.old_archive, (archive.start, archive.end));
        assert_eq!(patched.report.script_file_id, 403);
        assert_eq!(
            patched.report.script_old_archive,
            (script_archive.start, script_archive.end)
        );
        assert_eq!(patched.report.script_new_archive.0, script_archive.start, "own slot");
        assert!(patched.report.script_new_archive.1 <= script_archive.end);
        assert_eq!(patched.report.text_file_id, 350);
        assert_eq!(
            patched.report.text_old_archive,
            (text_archive.start, text_archive.end)
        );
        assert_eq!(patched.report.text_new_archive.0, text_archive.start, "own slot");
        assert!(patched.report.text_new_archive.1 <= text_archive.end + 344);
        assert_eq!(patched.report.text_ids, [28, 29, 30]);
        assert_eq!(patched.image.len(), rom.len());
        assert_eq!(
            u16::from_le_bytes(patched.image[0x15e..0x160].try_into().unwrap()),
            header_crc16(&patched.image[..0x15e]),
            "the patched header checksum"
        );

        // Every other file stays byte-identical and untouched in the file table.
        let (fat_at, fat_size) = (0x363a00usize, 0x14b0usize);
        assert_eq!(
            u32::from_le_bytes(rom[0x48..0x4c].try_into().unwrap()) as usize, fat_at
        );
        for id in 0..fat_size / 8 {
            let at = fat_at + id * 8;
            if id == 473 || id == 403 || id == 350 {
                continue;
            }
            assert_eq!(
                &patched.image[at..at + 8],
                &rom[at..at + 8],
                "file {id} FAT entry untouched"
            );
            let start = u32::from_le_bytes(rom[at..at + 4].try_into().unwrap()) as usize;
            let end = u32::from_le_bytes(rom[at + 4..at + 8].try_into().unwrap()) as usize;
            if end > start {
                assert_eq!(
                    &patched.image[start..end],
                    &rom[start..end],
                    "file {id} bytes untouched"
                );
            }
        }
        let moved = names::nds_rom_file(&patched.image, ZONE_EVENTS_PATH).unwrap().unwrap();
        assert_eq!(moved.start % 0x200, 0);
        assert_eq!((moved.start, moved.end), patched.report.new_archive);
        let moved_scripts = names::nds_rom_file(&patched.image, GLOBAL_SCRIPTS_PATH)
            .unwrap()
            .unwrap();
        assert_eq!(
            (moved_scripts.start, moved_scripts.end),
            patched.report.script_new_archive
        );
        assert_eq!(moved_scripts.id, 403);
        assert_eq!(moved_scripts.start % 0x200, 0);
        assert!(patched.report.script_new_archive.1 < dsi_base);

        // Script 10250 is the link menu script built with the appended text ids; every other
        // script file stays byte-identical.
        let new_script_archive = &patched.image[moved_scripts.start..moved_scripts.end];
        let new_script_files = names::narc_files(new_script_archive).unwrap();
        assert_eq!(new_script_files.len(), old_script_files.len());
        let expected_script = crate::world::link::link_script_file(patched.report.text_ids);
        assert_eq!(
            new_script_files[TRADE_SCRIPT_FILE_INDEX],
            expected_script.as_slice()
        );
        assert_script_table_valid(new_script_files[TRADE_SCRIPT_FILE_INDEX]);
        for (index, (old, new)) in old_script_files.iter().zip(new_script_files.iter()).enumerate() {
            if index != TRADE_SCRIPT_FILE_INDEX {
                assert_eq!(new, old, "global script file {index} changed");
            }
        }

        // File 208 of the text archive holds the old 28 entries plus the three link texts.
        let moved_text = names::nds_rom_file(&patched.image, SCRIPT_TEXT_PATH)
            .unwrap()
            .unwrap();
        assert_eq!((moved_text.start, moved_text.end), patched.report.text_new_archive);
        assert_eq!(moved_text.id, 350);
        let new_text_archive = &patched.image[moved_text.start..moved_text.end];
        let new_text_files = names::narc_files(new_text_archive).unwrap();
        assert_eq!(new_text_files.len(), old_text_files.len());
        let decoded = names::decode_gen5_text(new_text_files[SCRIPT_TEXT_FILE_INDEX]);
        assert_eq!(decoded.len(), 31, "28 old entries plus 3 appended");
        assert_eq!(
            decoded[usize::from(crate::world::link::SAVE_MESSAGE_SAVING)],
            "Guardando... No apagues la consola.",
            "the actual ROM's autosave message survives the link-text append"
        );
        assert_eq!(&decoded[..28], old_text_decoded.as_slice(), "old 28 entries unchanged");
        assert_eq!(&decoded[28..], LINK_TEXTS.as_slice(), "the three link texts");
        for (index, (old, new)) in old_text_files.iter().zip(new_text_files.iter()).enumerate() {
            if index != SCRIPT_TEXT_FILE_INDEX {
                assert_eq!(new, old, "text file {index} changed");
            }
        }

        // Every byte outside the header used-size + checksum fields, the three archives' FAT
        // entries and the three new archive ranges stays identical to the source ROM.
        assert_only_patch_bytes_changed(&rom, &patched);
    }
}
