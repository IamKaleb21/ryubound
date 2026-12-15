//! Pure cleaning and validation of Boundless Black 2 save images.
//!
//! A whole Boundless Black 2 `.sav` is a doubled 1 MiB image (`0x100000` bytes) holding two
//! identical main copies: copy A at `0x0` and copy B at `0xC5000`. The current map's field
//! objects are snapshotted into save block 41 ("Overworld State", `0x1E200`, length `0x1400`,
//! 64 records of `0x50` bytes) in both copies. A ghost record carries a distinctive uid low
//! byte, player-protagonist sprite and the far sentinel grid tile, so only our records are
//! removed. Every affected checksum and the hack's `B2DEXEXT` seal are recomputed, and the
//! cleaned image is validated before it replaces the caller's bytes.
//!
//! Format references:
//!
//! - PKHeX `PKHeX.Core/Saves/Access/SaveBlockAccessor5B2W2.cs`, commit `934ec2afe773`:
//!   B2W2 block table (90 blocks); block 41 is `(0x1E200, 0x1400)`.
//! - PKHeX `PKHeX.Core/Saves/Util/BlockInfoNDS.cs`, commit `fc754b346bf7`: block checksum
//!   stored little-endian at the block footer and in the checksum table.
//! - PKHeX `PKHeX.Core/Util/Checksums.cs`, commit `3c6c7d71c20c`: CRC-16/CCITT-FALSE
//!   (poly `0x1021`, init `0xFFFF`, no final xor).
//! - Boundless Black 2 doubled-save layout (checksum table at `0x36200`, mirror at `+0xC5000`)
//!   and the `B2DEXEXT` binding/self-hash seal (live slot at `0x80000` or `0xA0000`): live
//!   evidence in `odd/spikes/shared-world-spike.md`, "Spike 4" (facts L9, L11; prototype
//!   outside the repo: `clean_save.py`).

use std::fmt;

use sha2::{Digest, Sha256};

/// Length in bytes of a whole Boundless Black 2 `.sav` image.
pub const SAVE_LEN: usize = 0x100_000;

/// Which of the two main save copies an error refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveCopy {
    /// Copy A at `0x0`.
    Primary,
    /// Copy B at `0xC5000`.
    Mirror,
}

impl fmt::Display for SaveCopy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveCopy::Primary => f.write_str("primary"),
            SaveCopy::Mirror => f.write_str("mirror"),
        }
    }
}

/// Why a save image failed validation, or why cleaning was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanError {
    /// The image is not a whole Boundless Black 2 save.
    Length { expected: usize, actual: usize },
    /// A block's CRC-16 does not match its block footer.
    BlockFooterCrc {
        copy: SaveCopy,
        block: usize,
        computed: u16,
        stored: u16,
    },
    /// A block's CRC-16 does not match its checksum table entry.
    BlockTableCrc {
        copy: SaveCopy,
        block: usize,
        computed: u16,
        stored: u16,
    },
    /// The checksum table's CRC-16 does not match its stored value.
    TableCrc {
        copy: SaveCopy,
        computed: u16,
        stored: u16,
    },
    /// No `B2DEXEXT` slot matches the save's table counter.
    SealMissing { counter: u32 },
    /// The live `B2DEXEXT` header declares a payload outside the image.
    SealMalformed,
    /// The `B2DEXEXT` binding digest does not match the save blocks and table.
    SealBinding,
    /// The `B2DEXEXT` self hash does not match its header and payload.
    SealHash,
}

impl fmt::Display for CleanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CleanError::Length { expected, actual } => write!(
                f,
                "save image is {actual} bytes, expected exactly {expected}"
            ),
            CleanError::BlockFooterCrc {
                copy,
                block,
                computed,
                stored,
            } => write!(
                f,
                "{copy} block {block} CRC is {computed:#06x}, footer says {stored:#06x}"
            ),
            CleanError::BlockTableCrc {
                copy,
                block,
                computed,
                stored,
            } => write!(
                f,
                "{copy} block {block} CRC is {computed:#06x}, table says {stored:#06x}"
            ),
            CleanError::TableCrc {
                copy,
                computed,
                stored,
            } => write!(
                f,
                "{copy} checksum table CRC is {computed:#06x}, stored value is {stored:#06x}"
            ),
            CleanError::SealMissing { counter } => {
                write!(f, "no B2DEXEXT slot for table counter {counter}")
            }
            CleanError::SealMalformed => f.write_str("B2DEXEXT header declares an invalid payload"),
            CleanError::SealBinding => f.write_str("B2DEXEXT binding digest does not match"),
            CleanError::SealHash => f.write_str("B2DEXEXT self hash does not match"),
        }
    }
}

impl std::error::Error for CleanError {}

/// What [`clean_ghosts`] did to a save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanReport {
    /// Ghost records removed from the primary copy's snapshot.
    pub primary_removed: usize,
    /// Ghost records removed from the mirror copy's snapshot.
    pub mirror_removed: usize,
    /// Total records removed from both copies.
    pub removed: usize,
}

const PRIMARY_BASE: usize = 0x0;
const MIRROR_BASE: usize = 0xC5000;

const TABLE_OFF: usize = 0x36200;
const TABLE_ENTRIES: usize = 90;
const TABLE_LEN: usize = TABLE_ENTRIES * 2;
const TABLE_CRC_OFF: usize = 0x362C2;
const TABLE_COUNTER_OFF: usize = 0x362B4;
/// Bytes hashed by the seal binding: the table, counter and table CRC (`0x36200..0x362C4`).
const TABLE_DIGEST_LEN: usize = 0xC4;

const DEXEXT_MAGIC: &[u8; 8] = b"B2DEXEXT";
const DEXEXT_SLOTS: [usize; 2] = [0x80000, 0xA0000];
const DEXEXT_HEADER_LEN: usize = 0x80;
const DEXEXT_PAYLOAD_LEN_OFF: usize = 0x0C;
const DEXEXT_COUNTER_OFF: usize = 0x14;
const DEXEXT_BINDING_OFF: usize = 0x34;
const DEXEXT_SELF_OFF: usize = 0x54;
const DIGEST_LEN: usize = 32;
const DIGEST_SALT: &[u8] = b"B2DEX-native-v2\0";

const SNAP_OFF: usize = 0x1E200;
const SNAP_LEN: usize = 0x1400;
const SNAP_RECORD_LEN: usize = 0x50;
const SNAP_RECORDS: usize = SNAP_LEN / SNAP_RECORD_LEN;
const SNAP_BLOCK: usize = 41;

/// The B2W2 90-block table: `(start, length)` for each block index.
/// From PKHeX `SaveBlockAccessor5B2W2.cs` (commit `934ec2afe773`), cross-checked in Spike 4.
const BLOCKS: [(usize, usize); TABLE_ENTRIES] = [
    (0x0, 0x3E0), (0x400, 0xFF0), (0x1400, 0xFF0), (0x2400, 0xFF0),
    (0x3400, 0xFF0), (0x4400, 0xFF0), (0x5400, 0xFF0), (0x6400, 0xFF0),
    (0x7400, 0xFF0), (0x8400, 0xFF0), (0x9400, 0xFF0), (0xA400, 0xFF0),
    (0xB400, 0xFF0), (0xC400, 0xFF0), (0xD400, 0xFF0), (0xE400, 0xFF0),
    (0xF400, 0xFF0), (0x10400, 0xFF0), (0x11400, 0xFF0), (0x12400, 0xFF0),
    (0x13400, 0xFF0), (0x14400, 0xFF0), (0x15400, 0xFF0), (0x16400, 0xFF0),
    (0x17400, 0xFF0), (0x18400, 0x9EC), (0x18E00, 0x534), (0x19400, 0xB0),
    (0x19500, 0xA8), (0x19600, 0x1338), (0x1AA00, 0x7C4), (0x1B200, 0xD54),
    (0x1C000, 0x94), (0x1C100, 0x658), (0x1C800, 0xA94), (0x1D300, 0x1AC),
    (0x1D500, 0x3EC), (0x1D900, 0x5C), (0x1DA00, 0x1E0), (0x1DC00, 0xA8),
    (0x1DD00, 0x460), (0x1E200, 0x1400), (0x1F700, 0x2A4), (0x1FA00, 0xE0),
    (0x1FB00, 0x34C), (0x1FF00, 0x4E0), (0x20400, 0xF8), (0x20500, 0x2FC),
    (0x20800, 0x94), (0x20900, 0x35C), (0x20D00, 0x1D4), (0x20F00, 0x1E0),
    (0x21100, 0xF0), (0x21200, 0x1B4), (0x21400, 0x4DC), (0x21900, 0x34),
    (0x21A00, 0x3C), (0x21B00, 0x1AC), (0x21D00, 0xB90), (0x22900, 0xAC),
    (0x22A00, 0x850), (0x23300, 0x284), (0x23600, 0x10), (0x23700, 0xA8),
    (0x23800, 0x16C), (0x23A00, 0x80), (0x23B00, 0xFC), (0x23C00, 0x16A8),
    (0x25300, 0x498), (0x25800, 0x60), (0x25900, 0xFC), (0x25A00, 0x3E4),
    (0x25E00, 0xF0), (0x25F00, 0xFF0), (0x26F00, 0xFF0), (0x27F00, 0xFF0),
    (0x28F00, 0xFF0), (0x29F00, 0xFF0), (0x2AF00, 0xFF0), (0x2BF00, 0xFF0),
    (0x2CF00, 0xFF0), (0x2DF00, 0xFF0), (0x2EF00, 0xFF0), (0x2FF00, 0xFF0),
    (0x30F00, 0xFF0), (0x31F00, 0xFF0), (0x32F00, 0xFF0), (0x33F00, 0xFF0),
    (0x34F00, 0xFF0), (0x35F00, 0x290),
];


/// Validate a whole Boundless Black 2 save image: every block CRC against its footer and table
/// entry in both main copies, both checksum table CRCs, and the live `B2DEXEXT` seal.
pub fn validate(save: &[u8]) -> Result<(), CleanError> {
    if save.len() != SAVE_LEN {
        return Err(CleanError::Length {
            expected: SAVE_LEN,
            actual: save.len(),
        });
    }
    validate_copy(save, PRIMARY_BASE, SaveCopy::Primary)?;
    validate_copy(save, MIRROR_BASE, SaveCopy::Mirror)?;
    validate_seal(save)
}

/// Remove ghost records from the Overworld State snapshot in both main copies, recompute the
/// affected checksums and the `B2DEXEXT` seal, and validate the result before replacing `save`.
/// An already clean save is returned untouched with `removed == 0`; an invalid save is refused
/// and left untouched.
pub fn clean_ghosts(save: &mut [u8]) -> Result<CleanReport, CleanError> {
    validate(save)?;
    let mut working = save.to_vec();
    let primary_removed = clean_copy(&mut working, PRIMARY_BASE);
    let mirror_removed = clean_copy(&mut working, MIRROR_BASE);
    if primary_removed == 0 && mirror_removed == 0 {
        return Ok(CleanReport {
            primary_removed: 0,
            mirror_removed: 0,
            removed: 0,
        });
    }
    reseal(&mut working)?;
    validate(&working)?;
    save.copy_from_slice(&working);
    Ok(CleanReport {
        primary_removed,
        mirror_removed,
        removed: primary_removed + mirror_removed,
    })
}

// ---------------------------------------------------------------------------
// Implementation.
// ---------------------------------------------------------------------------

const _: () = {
    assert!(SNAP_OFF == BLOCKS[SNAP_BLOCK].0);
    assert!(SNAP_LEN == BLOCKS[SNAP_BLOCK].1);
    assert!(SNAP_RECORDS * SNAP_RECORD_LEN == SNAP_LEN);
};

/// CRC-16/CCITT-FALSE (poly `0x1021`, init `0xFFFF`, no final xor).
fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn read_u16(save: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([save[off], save[off + 1]])
}

fn write_u16(save: &mut [u8], off: usize, value: u16) {
    save[off..off + 2].copy_from_slice(&value.to_le_bytes());
}

fn read_u32(save: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([save[off], save[off + 1], save[off + 2], save[off + 3]])
}

fn validate_copy(save: &[u8], base: usize, copy: SaveCopy) -> Result<(), CleanError> {
    for (block, &(off, len)) in BLOCKS.iter().enumerate() {
        let computed = crc16(&save[base + off..base + off + len]);
        let footer = read_u16(save, base + off + len + 2);
        if computed != footer {
            return Err(CleanError::BlockFooterCrc {
                copy,
                block,
                computed,
                stored: footer,
            });
        }
        let table = read_u16(save, base + TABLE_OFF + block * 2);
        if computed != table {
            return Err(CleanError::BlockTableCrc {
                copy,
                block,
                computed,
                stored: table,
            });
        }
    }
    let table_crc = crc16(&save[base + TABLE_OFF..base + TABLE_OFF + TABLE_LEN]);
    let stored = read_u16(save, base + TABLE_CRC_OFF);
    if table_crc != stored {
        return Err(CleanError::TableCrc {
            copy,
            computed: table_crc,
            stored,
        });
    }
    Ok(())
}

fn binding_digest(save: &[u8], base: usize) -> [u8; DIGEST_LEN] {
    let mut h = Sha256::new();
    h.update(DIGEST_SALT);
    for (idx, &(off, len)) in BLOCKS.iter().enumerate() {
        h.update((idx as u32).to_le_bytes());
        h.update((len as u32).to_le_bytes());
        h.update(&save[base + off..base + off + len]);
    }
    h.update(&save[base + TABLE_OFF..base + TABLE_OFF + TABLE_DIGEST_LEN]);
    h.finalize().into()
}

fn self_digest(header: &[u8; DEXEXT_HEADER_LEN], payload: &[u8]) -> [u8; DIGEST_LEN] {
    let mut hdr = *header;
    hdr[DEXEXT_SELF_OFF..DEXEXT_SELF_OFF + DIGEST_LEN].fill(0);
    let mut h = Sha256::new();
    h.update(hdr);
    h.update(payload);
    h.finalize().into()
}

fn live_seal_slot(save: &[u8], counter: u32) -> Option<usize> {
    DEXEXT_SLOTS.iter().copied().find(|&slot| {
        save[slot..slot + 8] == *DEXEXT_MAGIC
            && read_u32(save, slot + DEXEXT_COUNTER_OFF) == counter
    })
}

fn validate_seal(save: &[u8]) -> Result<(), CleanError> {
    let counter = read_u32(save, PRIMARY_BASE + TABLE_COUNTER_OFF);
    let slot = live_seal_slot(save, counter).ok_or(CleanError::SealMissing { counter })?;
    let plen = read_u32(save, slot + DEXEXT_PAYLOAD_LEN_OFF) as usize;
    let payload_start = slot + DEXEXT_HEADER_LEN;
    let payload_end = payload_start
        .checked_add(plen)
        .ok_or(CleanError::SealMalformed)?;
    if payload_end > save.len() {
        return Err(CleanError::SealMalformed);
    }

    let binding = binding_digest(save, PRIMARY_BASE);
    if &save[slot + DEXEXT_BINDING_OFF..slot + DEXEXT_BINDING_OFF + DIGEST_LEN]
        != binding.as_slice()
    {
        return Err(CleanError::SealBinding);
    }

    let mut header = [0u8; DEXEXT_HEADER_LEN];
    header.copy_from_slice(&save[slot..slot + DEXEXT_HEADER_LEN]);
    let digest = self_digest(&header, &save[payload_start..payload_end]);
    if &save[slot + DEXEXT_SELF_OFF..slot + DEXEXT_SELF_OFF + DIGEST_LEN] != digest.as_slice() {
        return Err(CleanError::SealHash);
    }
    Ok(())
}

fn reseal(save: &mut [u8]) -> Result<(), CleanError> {
    let counter = read_u32(save, PRIMARY_BASE + TABLE_COUNTER_OFF);
    let slot = live_seal_slot(save, counter).ok_or(CleanError::SealMissing { counter })?;
    let plen = read_u32(save, slot + DEXEXT_PAYLOAD_LEN_OFF) as usize;
    let payload_start = slot + DEXEXT_HEADER_LEN;
    let payload_end = payload_start
        .checked_add(plen)
        .ok_or(CleanError::SealMalformed)?;
    if payload_end > save.len() {
        return Err(CleanError::SealMalformed);
    }

    let mut header = [0u8; DEXEXT_HEADER_LEN];
    header.copy_from_slice(&save[slot..slot + DEXEXT_HEADER_LEN]);
    let binding = binding_digest(save, PRIMARY_BASE);
    header[DEXEXT_BINDING_OFF..DEXEXT_BINDING_OFF + DIGEST_LEN].copy_from_slice(&binding);
    let digest = self_digest(&header, &save[payload_start..payload_end]);
    header[DEXEXT_SELF_OFF..DEXEXT_SELF_OFF + DIGEST_LEN].copy_from_slice(&digest);
    save[slot..slot + DEXEXT_HEADER_LEN].copy_from_slice(&header);
    Ok(())
}

fn is_ghost_record(rec: &[u8]) -> bool {
    let flags = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
    if flags == 0 {
        return false;
    }
    let uid_low = rec[0x08];
    let sprite = u16::from_le_bytes([rec[0x12], rec[0x13]]);
    let grid_x = u16::from_le_bytes([rec[0x20], rec[0x21]]);
    let grid_z = u16::from_le_bytes([rec[0x24], rec[0x25]]);
    // One slot of the patcher's table must match all three: the save keeps only the uid's low byte.
    super::ghosts::ghost_slots().iter().any(|slot| {
        slot.uid.to_le_bytes()[0] == uid_low
            && slot.sprite == sprite
            && slot.sentinel == (grid_x, grid_z)
    })
}

/// Remove ghost records from one copy's snapshot (shift later records up, zero-fill the tail)
/// and refresh block 41's footer CRC, checksum table entry and table CRC. Returns the number of
/// records removed; leaves the copy untouched (and its checksums alone) when there are none.
fn clean_copy(save: &mut [u8], base: usize) -> usize {
    let start = base + SNAP_OFF;
    let mut kept = [[0u8; SNAP_RECORD_LEN]; SNAP_RECORDS];
    let mut kept_len = 0usize;
    for i in 0..SNAP_RECORDS {
        let rec_off = start + i * SNAP_RECORD_LEN;
        let rec = &save[rec_off..rec_off + SNAP_RECORD_LEN];
        if !is_ghost_record(rec) {
            kept[kept_len].copy_from_slice(rec);
            kept_len += 1;
        }
    }
    let removed = SNAP_RECORDS - kept_len;
    if removed == 0 {
        return 0;
    }
    for (i, rec) in kept[..kept_len].iter().enumerate() {
        let off = start + i * SNAP_RECORD_LEN;
        save[off..off + SNAP_RECORD_LEN].copy_from_slice(rec);
    }
    for i in kept_len..SNAP_RECORDS {
        let off = start + i * SNAP_RECORD_LEN;
        save[off..off + SNAP_RECORD_LEN].fill(0);
    }
    let crc = crc16(&save[start..start + SNAP_LEN]);
    write_u16(save, base + SNAP_OFF + SNAP_LEN + 2, crc);
    write_u16(save, base + TABLE_OFF + SNAP_BLOCK * 2, crc);
    let table_crc = crc16(&save[base + TABLE_OFF..base + TABLE_OFF + TABLE_LEN]);
    write_u16(save, base + TABLE_CRC_OFF, table_crc);
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: usize = 0x0;
    const MIRROR: usize = 0xC5000;
    const COPY_SPAN_T: usize = 0x36300;
    const TABLE_OFF_T: usize = 0x36200;
    const TABLE_ENTRIES_T: usize = 90;
    const TABLE_LEN_T: usize = TABLE_ENTRIES_T * 2;
    const TABLE_CRC_OFF_T: usize = 0x362C2;
    const TABLE_COUNTER_OFF_T: usize = 0x362B4;
    const TABLE_DIGEST_LEN_T: usize = 0xC4;
    const DEXEXT_MAGIC_T: &[u8; 8] = b"B2DEXEXT";
    const DEXEXT_SLOTS_T: [usize; 2] = [0x80000, 0xA0000];
    const DEXEXT_HEADER_LEN_T: usize = 0x80;
    const DEXEXT_PAYLOAD_LEN_OFF_T: usize = 0x0C;
    const DEXEXT_COUNTER_OFF_T: usize = 0x14;
    const DEXEXT_BINDING_OFF_T: usize = 0x34;
    const DEXEXT_SELF_OFF_T: usize = 0x54;
    const DIGEST_SALT_T: &[u8] = b"B2DEX-native-v2\0";
    const SNAP_OFF_T: usize = 0x1E200;
    const SNAP_LEN_T: usize = 0x1400;
    const SNAP_RECORD_LEN_T: usize = 0x50;
    const SNAP_RECORDS_T: usize = 64;
    const SNAP_BLOCK_T: usize = 41;
    const SNAP_FOOTER_T: usize = SNAP_OFF_T + SNAP_LEN_T + 2;
    const COUNTER_T: u32 = 7;
    const PAYLOAD_LEN_T: usize = 0x80;

    /// Independent CRC-16/CCITT-FALSE (nibble-wise, as in the spike prototype) so the tests do
    /// not cancel out an error in the production bitwise loop.
    fn test_crc16(data: &[u8]) -> u16 {
        let mut top: u8 = 0xFF;
        let mut bot: u8 = 0xFF;
        for &b in data {
            let mut x = b ^ top;
            x ^= x >> 4;
            top = bot ^ (x >> 3) ^ (x << 4);
            bot = x ^ (x << 5);
        }
        u16::from_be_bytes([top, bot])
    }

    fn write_u16_at(buf: &mut [u8], off: usize, value: u16) {
        buf[off..off + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn write_u32_at(buf: &mut [u8], off: usize, value: u32) {
        buf[off..off + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn read_u16_at(buf: &[u8], off: usize) -> u16 {
        u16::from_le_bytes([buf[off], buf[off + 1]])
    }

    fn read_u32_at(buf: &[u8], off: usize) -> u32 {
        u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    }

    fn test_binding_digest(save: &[u8], base: usize) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(DIGEST_SALT_T);
        for (idx, &(off, len)) in BLOCKS.iter().enumerate() {
            h.update((idx as u32).to_le_bytes());
            h.update((len as u32).to_le_bytes());
            h.update(&save[base + off..base + off + len]);
        }
        h.update(&save[base + TABLE_OFF_T..base + TABLE_OFF_T + TABLE_DIGEST_LEN_T]);
        h.finalize().into()
    }

    fn test_self_digest(header: &[u8], payload: &[u8]) -> [u8; 32] {
        let mut hdr = header.to_vec();
        hdr[DEXEXT_SELF_OFF_T..DEXEXT_SELF_OFF_T + 32].fill(0);
        let mut h = Sha256::new();
        h.update(&hdr);
        h.update(payload);
        h.finalize().into()
    }

    /// Recompute every block footer/table entry, mirror copy and the live seal from the raw
    /// block contents. Test-local, independent of the production helpers.
    fn refresh_checksums_and_seal(save: &mut [u8]) {
        for (idx, &(off, len)) in BLOCKS.iter().enumerate() {
            let crc = test_crc16(&save[off..off + len]);
            write_u16_at(save, off + len + 2, crc);
            write_u16_at(save, TABLE_OFF_T + idx * 2, crc);
        }
        let table_crc = test_crc16(&save[TABLE_OFF_T..TABLE_OFF_T + TABLE_LEN_T]);
        write_u16_at(save, TABLE_CRC_OFF_T, table_crc);
        let span = save[..COPY_SPAN_T].to_vec();
        save[MIRROR..MIRROR + COPY_SPAN_T].copy_from_slice(&span);

        let slot = DEXEXT_SLOTS_T[0];
        let binding = test_binding_digest(save, PRIMARY);
        save[slot + DEXEXT_BINDING_OFF_T..slot + DEXEXT_BINDING_OFF_T + 32]
            .copy_from_slice(&binding);
        let plen = read_u32_at(save, slot + DEXEXT_PAYLOAD_LEN_OFF_T) as usize;
        let digest = {
            let header = &save[slot..slot + DEXEXT_HEADER_LEN_T];
            let payload = &save[slot + DEXEXT_HEADER_LEN_T..slot + DEXEXT_HEADER_LEN_T + plen];
            test_self_digest(header, payload)
        };
        save[slot + DEXEXT_SELF_OFF_T..slot + DEXEXT_SELF_OFF_T + 32].copy_from_slice(&digest);
    }

    fn record(
        flags: u32,
        uid: u8,
        sprite: u16,
        grid_x: u16,
        grid_z: u16,
        marker: u8,
    ) -> [u8; SNAP_RECORD_LEN_T] {
        let mut rec = [0u8; SNAP_RECORD_LEN_T];
        rec[0x00..0x04].copy_from_slice(&flags.to_le_bytes());
        rec[0x08] = uid;
        rec[0x10..0x12].copy_from_slice(&443u16.to_le_bytes());
        rec[0x12..0x14].copy_from_slice(&sprite.to_le_bytes());
        rec[0x20..0x22].copy_from_slice(&grid_x.to_le_bytes());
        rec[0x24..0x26].copy_from_slice(&grid_z.to_le_bytes());
        rec[0x40] = marker;
        rec
    }

    /// Build a self-consistent synthetic save image with the given snapshot records laid out
    /// from index 0 in block 41 (zero tail), both copies, checksums and seal.
    fn build_save(records: &[[u8; SNAP_RECORD_LEN_T]]) -> Vec<u8> {
        assert!(records.len() <= SNAP_RECORDS_T);
        assert_eq!(test_crc16(b"123456789"), 0x29B1);
        let mut save = vec![0u8; SAVE_LEN];
        for (idx, &(off, len)) in BLOCKS.iter().enumerate() {
            if idx == SNAP_BLOCK_T {
                continue;
            }
            for (i, b) in save[off..off + len].iter_mut().enumerate() {
                *b = ((idx * 31 + i * 7 + 3) & 0xFF) as u8;
            }
        }
        for (i, rec) in records.iter().enumerate() {
            save[SNAP_OFF_T + i * SNAP_RECORD_LEN_T..SNAP_OFF_T + (i + 1) * SNAP_RECORD_LEN_T]
                .copy_from_slice(rec);
        }
        write_u32_at(&mut save, TABLE_COUNTER_OFF_T, COUNTER_T);
        write_u32_at(&mut save, PRIMARY + TABLE_COUNTER_OFF_T, COUNTER_T);

        // Live seal slot (counter matches the table counter); slot 0x80000.
        let slot = DEXEXT_SLOTS_T[0];
        save[slot..slot + 8].copy_from_slice(DEXEXT_MAGIC_T);
        write_u32_at(&mut save, slot + DEXEXT_PAYLOAD_LEN_OFF_T, PAYLOAD_LEN_T as u32);
        write_u32_at(&mut save, slot + DEXEXT_COUNTER_OFF_T, COUNTER_T);
        for (i, b) in save
            [slot + DEXEXT_HEADER_LEN_T..slot + DEXEXT_HEADER_LEN_T + PAYLOAD_LEN_T]
            .iter_mut()
            .enumerate()
        {
            *b = ((i * 13 + 5) & 0xFF) as u8;
        }
        // Stale seal slot with an older counter and stale (zero) digests.
        let stale = DEXEXT_SLOTS_T[1];
        save[stale..stale + 8].copy_from_slice(DEXEXT_MAGIC_T);
        write_u32_at(&mut save, stale + DEXEXT_PAYLOAD_LEN_OFF_T, PAYLOAD_LEN_T as u32);
        write_u32_at(&mut save, stale + DEXEXT_COUNTER_OFF_T, COUNTER_T - 1);

        refresh_checksums_and_seal(&mut save);
        save
    }

    fn expected_snapshot(records: &[[u8; SNAP_RECORD_LEN_T]]) -> Vec<u8> {
        let mut out = vec![0u8; SNAP_LEN_T];
        for (i, rec) in records.iter().enumerate() {
            out[i * SNAP_RECORD_LEN_T..(i + 1) * SNAP_RECORD_LEN_T].copy_from_slice(rec);
        }
        out
    }

    fn ghost_record(uid: u8, sprite: u16, marker: u8) -> [u8; SNAP_RECORD_LEN_T] {
        record(3, uid, sprite, 200, 200, marker)
    }

    // --- validate ---

    #[test]
    fn validate_accepts_consistent_image() {
        let save = build_save(&[
            record(3, 2, 77, 11, 16, 1),
            ghost_record(0xC0, 239, 2),
        ]);
        assert_eq!(validate(&save), Ok(()));
    }

    #[test]
    fn validate_rejects_corrupted_block_byte() {
        let save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        for (base, copy) in [(PRIMARY, SaveCopy::Primary), (MIRROR, SaveCopy::Mirror)] {
            let mut bad = save.clone();
            bad[base + SNAP_OFF_T + 0x40] ^= 0x01;
            match validate(&bad) {
                Err(CleanError::BlockFooterCrc {
                    copy: got_copy,
                    block,
                    ..
                }) => {
                    assert_eq!(got_copy, copy);
                    assert_eq!(block, SNAP_BLOCK_T);
                }
                other => panic!("expected block footer CRC error for {copy}, got {other:?}"),
            }
        }
    }

    #[test]
    fn validate_rejects_corrupted_footer_crc() {
        let mut save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        save[PRIMARY + SNAP_FOOTER_T] ^= 0x01;
        match validate(&save) {
            Err(CleanError::BlockFooterCrc {
                copy: SaveCopy::Primary,
                block,
                ..
            }) => assert_eq!(block, SNAP_BLOCK_T),
            other => panic!("expected block footer CRC error, got {other:?}"),
        }
        let mut save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        save[MIRROR + SNAP_FOOTER_T] ^= 0x01;
        match validate(&save) {
            Err(CleanError::BlockFooterCrc {
                copy: SaveCopy::Mirror,
                block,
                ..
            }) => assert_eq!(block, SNAP_BLOCK_T),
            other => panic!("expected mirror block footer CRC error, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_corrupted_table_entry() {
        let mut save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        save[PRIMARY + TABLE_OFF_T + SNAP_BLOCK_T * 2] ^= 0x01;
        match validate(&save) {
            Err(CleanError::BlockTableCrc {
                copy: SaveCopy::Primary,
                block,
                ..
            }) => assert_eq!(block, SNAP_BLOCK_T),
            other => panic!("expected block table CRC error, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_corrupted_table_crc() {
        let save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        for (base, copy) in [(PRIMARY, SaveCopy::Primary), (MIRROR, SaveCopy::Mirror)] {
            let mut bad = save.clone();
            bad[base + TABLE_CRC_OFF_T] ^= 0x01;
            match validate(&bad) {
                Err(CleanError::TableCrc { copy: got, .. }) => assert_eq!(got, copy),
                other => panic!("expected table CRC error for {copy}, got {other:?}"),
            }
        }
    }

    #[test]
    fn validate_rejects_corrupted_seal_binding() {
        let mut save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        save[DEXEXT_SLOTS_T[0] + DEXEXT_BINDING_OFF_T] ^= 0x01;
        assert!(matches!(validate(&save), Err(CleanError::SealBinding)));
    }

    #[test]
    fn validate_rejects_corrupted_seal_self_hash() {
        let mut save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        save[DEXEXT_SLOTS_T[0] + DEXEXT_SELF_OFF_T] ^= 0x01;
        assert!(matches!(validate(&save), Err(CleanError::SealHash)));
    }

    #[test]
    fn validate_rejects_missing_live_seal() {
        let mut save = build_save(&[record(3, 2, 77, 11, 16, 1)]);
        // Change the table counter in both copies so no slot matches; the table CRC does not
        // cover the counter (it sits after the 90 entries), and seal lookup fails first.
        write_u32_at(&mut save, PRIMARY + TABLE_COUNTER_OFF_T, 99);
        write_u32_at(&mut save, MIRROR + TABLE_COUNTER_OFF_T, 99);
        match validate(&save) {
            Err(CleanError::SealMissing { counter }) => assert_eq!(counter, 99),
            other => panic!("expected missing live seal, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_wrong_length() {
        assert_eq!(
            validate(&[]),
            Err(CleanError::Length {
                expected: SAVE_LEN,
                actual: 0,
            })
        );
        let short = vec![0u8; SAVE_LEN - 1];
        assert_eq!(
            validate(&short),
            Err(CleanError::Length {
                expected: SAVE_LEN,
                actual: SAVE_LEN - 1,
            })
        );
    }

    // --- clean ---

    #[test]
    fn a_ghost_uid_with_another_slots_sprite_is_not_a_ghost() {
        // 0xC0 is the first male slot (239): with the female sprite it is not one of ours.
        let mut save = build_save(&[record(3, 0xC0, 240, 200, 200, 2)]);
        let before = save.clone();
        assert_eq!(
            clean_ghosts(&mut save),
            Ok(CleanReport { primary_removed: 0, mirror_removed: 0, removed: 0 })
        );
        assert_eq!(save, before, "kept and untouched");
    }

    #[test]
    fn clean_removes_exactly_ghost_records_in_both_copies() {
        let kept_0 = record(3, 2, 77, 11, 16, 1);
        let ghost_1 = ghost_record(0xC0, 239, 2);
        let uid_only = record(3, 0xC2, 77, 11, 16, 3);
        let sprite_grid_wrong_uid = record(3, 2, 239, 200, 200, 4);
        let uid_sprite_wrong_grid = record(3, 0xC1, 239, 200, 201, 5);
        let ghost_5 = ghost_record(0xC5, 240, 6);
        let flags_zero = record(0, 0xC3, 240, 200, 200, 7);
        let player_like = record(0x23, 0x00, 240, 8, 14, 8);
        let ghost_special = record(0x23, 0xC0, 239, 200, 200, 9);
        let uid_low_edge = record(3, 0xBF, 240, 200, 200, 10);
        let uid_high_edge = record(3, 0xC6, 240, 200, 200, 11);
        let sprite_edge = record(3, 0xC0, 241, 200, 200, 12);

        let mut save = build_save(&[
            kept_0,
            ghost_1,
            uid_only,
            sprite_grid_wrong_uid,
            uid_sprite_wrong_grid,
            ghost_5,
            flags_zero,
            player_like,
            ghost_special,
            uid_low_edge,
            uid_high_edge,
            sprite_edge,
        ]);
        let original_seal = save[DEXEXT_SLOTS_T[0] + DEXEXT_BINDING_OFF_T
            ..DEXEXT_SLOTS_T[0] + DEXEXT_BINDING_OFF_T + 32]
            .to_vec();

        let report = clean_ghosts(&mut save).expect("clean must succeed on a valid save");
        assert_eq!(
            report,
            CleanReport { primary_removed: 3, mirror_removed: 3, removed: 6 }
        );
        assert_eq!(validate(&save), Ok(()));

        let expected = expected_snapshot(&[
            kept_0,
            uid_only,
            sprite_grid_wrong_uid,
            uid_sprite_wrong_grid,
            flags_zero,
            player_like,
            uid_low_edge,
            uid_high_edge,
            sprite_edge,
        ]);
        for base in [PRIMARY, MIRROR] {
            assert_eq!(
                &save[base + SNAP_OFF_T..base + SNAP_OFF_T + SNAP_LEN_T],
                expected.as_slice(),
                "snapshot copy at {base:#x} must be shifted and zero-filled"
            );
            let crc = test_crc16(&expected);
            assert_eq!(read_u16_at(&save, base + SNAP_FOOTER_T), crc);
            assert_eq!(read_u16_at(&save, base + TABLE_OFF_T + SNAP_BLOCK_T * 2), crc);
            let table_crc = test_crc16(&save[base + TABLE_OFF_T..base + TABLE_OFF_T + TABLE_LEN_T]);
            assert_eq!(read_u16_at(&save, base + TABLE_CRC_OFF_T), table_crc);
        }
        // Tail is zero-filled, not left over.
        assert!(save[PRIMARY + SNAP_OFF_T + 9 * SNAP_RECORD_LEN_T
            ..PRIMARY + SNAP_OFF_T + SNAP_LEN_T]
            .iter()
            .all(|&b| b == 0));

        // Seal was re-bound and self-hashed.
        let slot = DEXEXT_SLOTS_T[0];
        let seal = &save[slot + DEXEXT_BINDING_OFF_T..slot + DEXEXT_BINDING_OFF_T + 32];
        assert_ne!(seal, original_seal.as_slice());
        assert_eq!(seal, test_binding_digest(&save, PRIMARY));
        let self_digest = {
            let header = &save[slot..slot + DEXEXT_HEADER_LEN_T];
            let payload = &save[slot + DEXEXT_HEADER_LEN_T..slot + DEXEXT_HEADER_LEN_T + PAYLOAD_LEN_T];
            test_self_digest(header, payload)
        };
        assert_eq!(
            &save[slot + DEXEXT_SELF_OFF_T..slot + DEXEXT_SELF_OFF_T + 32],
            self_digest.as_slice()
        );
    }

    #[test]
    fn clean_leaves_no_ghost_image_untouched() {
        let mut save = build_save(&[
            record(3, 2, 77, 11, 16, 1),
            record(3, 0xC2, 77, 11, 16, 2), // uid only
            record(3, 2, 240, 200, 200, 3), // sprite + grid, normal uid
            record(3, 0xC0, 240, 200, 201, 4), // uid + sprite, normal grid
            record(0, 0xC0, 240, 200, 200, 5), // flags 0
        ]);
        let before = save.clone();
        let report = clean_ghosts(&mut save).expect("clean must succeed with no ghosts");
        assert_eq!(
            report,
            CleanReport { primary_removed: 0, mirror_removed: 0, removed: 0 }
        );
        assert_eq!(save, before, "no-ghost save must not be rewritten");
    }

    #[test]
    fn clean_refuses_invalid_save_unchanged() {
        let valid = build_save(&[ghost_record(0xC0, 239, 2)]);

        // Bad seal binding.
        let mut bad_seal = valid.clone();
        bad_seal[DEXEXT_SLOTS_T[0] + DEXEXT_BINDING_OFF_T] ^= 0x01;
        let before = bad_seal.clone();
        assert_eq!(
            clean_ghosts(&mut bad_seal),
            Err(CleanError::SealBinding)
        );
        assert_eq!(bad_seal, before);

        // Bad block byte (block CRC mismatch).
        let mut bad_block = valid.clone();
        bad_block[PRIMARY + SNAP_OFF_T + 0x40] ^= 0x01;
        let before = bad_block.clone();
        assert!(matches!(
            clean_ghosts(&mut bad_block),
            Err(CleanError::BlockFooterCrc { .. })
        ));
        assert_eq!(bad_block, before);
    }

    #[test]
    #[ignore = "needs RYU_SAV pointing at a copy of a real Boundless Black 2 save"]
    fn validates_real_save_copy() {
        let path = std::env::var("RYU_SAV").expect("set RYU_SAV to a copy of a real Boundless save");
        let mut img = std::fs::read(&path).expect("read RYU_SAV");
        validate(&img).expect("real save must validate");
        let original = img.clone();
        let report = clean_ghosts(&mut img).expect("clean real save copy");
        validate(&img).expect("cleaned real save must validate");
        if report.removed == 0 {
            assert_eq!(img, original);
        }
    }

    #[test]
    fn verifier_mirror_only_removal_reports_change() {
        let mut save = build_save(&[]);
        save[MIRROR + SNAP_OFF_T..MIRROR + SNAP_OFF_T + SNAP_RECORD_LEN_T]
            .copy_from_slice(&record(3, 0xc1, 240, 200, 200, 0));
        let start = MIRROR + SNAP_OFF_T;
        let crc = test_crc16(&save[start..start + SNAP_LEN_T]);
        write_u16_at(&mut save, MIRROR + SNAP_FOOTER_T, crc);
        write_u16_at(&mut save, MIRROR + TABLE_OFF_T + SNAP_BLOCK_T * 2, crc);
        let start = MIRROR + TABLE_OFF_T;
        let crc = test_crc16(&save[start..start + TABLE_LEN_T]);
        write_u16_at(&mut save, MIRROR + TABLE_CRC_OFF_T, crc);
        validate(&save).unwrap();
        let report = clean_ghosts(&mut save).unwrap();
        validate(&save).unwrap();
        assert_ne!(report.removed, 0);
    }
}
