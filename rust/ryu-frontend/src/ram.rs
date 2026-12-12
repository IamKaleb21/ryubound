//! DS main-RAM address math and party-block extraction.
//!
//! Everything here is pure: it operates on a byte slice that starts at
//! [`DS_RAM_START`] (`0x02000000`), so it can be unit-tested without a core.

/// Base of DS main RAM. Address offsets in this module are relative to it.
pub const DS_RAM_START: u32 = 0x0200_0000;
/// Exclusive end of DS main RAM.
pub const DS_RAM_END: u32 = 0x0240_0000;

/// B2W2: pointer to the save block, stored as a `u32` at this address.
pub const PARTY_PTR_ADDR: u32 = 0x0200_0024;
/// Offset from the save block pointer to the party count (`u32`).
pub const PARTY_COUNT_OFFSET: u32 = 0x19724;
/// Offset from the save block pointer to the first raw party slot.
pub const PARTY_SLOTS_OFFSET: u32 = 0x19728;
/// Where the party sits behind the save-block pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartyLayout {
    /// Offset from the pointer to the party count (`u32`).
    pub count_offset: u32,
    /// Offset from the pointer to the first raw party slot.
    pub slots_offset: u32,
}

/// Retail Black 2 / White 2 (NDS-Ironmon-Tracker constants, as in souldew's addresses.json).
pub const B2W2: PartyLayout = PartyLayout {
    count_offset: PARTY_COUNT_OFFSET,
    slots_offset: PARTY_SLOTS_OFFSET,
};

/// Boundless Black 2 (game code `IMWE`): the PartyCore sits 0xD0 bytes later than in retail B2.
/// Found 2026-12-12 by scanning a live RAM dump for checksummed party blocks.
pub const BOUNDLESS: PartyLayout = PartyLayout {
    count_offset: PARTY_COUNT_OFFSET + 0xD0,
    slots_offset: PARTY_SLOTS_OFFSET + 0xD0,
};

/// Party layout for a ROM header game code (bytes 0x0C..0x10 of the `.nds`).
#[must_use]
pub fn layout_for_game_code(code: &[u8]) -> PartyLayout {
    match code {
        b"IMWE" => BOUNDLESS,
        _ => B2W2,
    }
}

/// Size of one raw party slot (encrypted PK5 record).
pub const PARTY_SLOT_LEN: usize = 220;
/// Number of party slots.
pub const PARTY_SLOT_COUNT: usize = 6;

/// Where the main-RAM bytes came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RamSource {
    /// Read through the core's libretro memory map (`memory_ref`).
    MemoryMap,
    /// Fell back to `system_ram_ref()`, treating index 0 as `0x02000000`.
    SystemRam,
}

impl RamSource {
    /// Stable label used in the periodic dump so the reader knows which path ran.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            RamSource::MemoryMap => "memory_map",
            RamSource::SystemRam => "system_ram",
        }
    }
}

/// A byte view of DS main RAM starting at [`DS_RAM_START`].
#[derive(Clone, Copy, Debug)]
pub struct RamView<'a> {
    pub data: &'a [u8],
    pub source: RamSource,
}

impl<'a> RamView<'a> {
    #[must_use]
    pub fn new(data: &'a [u8], source: RamSource) -> Self {
        Self { data, source }
    }

    /// Byte offset of `addr` inside [`Self::data`], or `None` outside main RAM.
    #[must_use]
    pub fn offset_of(addr: u32) -> Option<usize> {
        addr.checked_sub(DS_RAM_START).map(|d| d as usize)
    }

    /// Little-endian `u32` at `addr`, or `None` if it is not fully inside the view.
    #[must_use]
    pub fn u32_at(&self, addr: u32) -> Option<u32> {
        let off = Self::offset_of(addr)?;
        read_u32_le(self.data, off)
    }

    /// The B2W2 save-block pointer, or `None` if it could not be read.
    #[must_use]
    pub fn party_ptr(&self) -> Option<u32> {
        self.u32_at(PARTY_PTR_ADDR)
    }

    /// Raw bytes of `len` starting at `addr`, or `None` if truncated.
    #[must_use]
    pub fn bytes_at(&self, addr: u32, len: usize) -> Option<&'a [u8]> {
        let off = Self::offset_of(addr)?;
        self.data.get(off..off.checked_add(len)?)
    }
}

/// Why a party dump was skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartyError {
    /// The pointer word itself was not mapped.
    NoPointer,
    /// The pointer is not a plausible save-block address.
    InvalidPointer(u32),
    /// The view is too short to hold the requested bytes.
    Truncated { addr: u32 },
}

/// Raw party block read out of RAM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartyDump {
    pub ptr: u32,
    pub count: u32,
    pub slots: Vec<[u8; PARTY_SLOT_LEN]>,
}

/// Little-endian `u32` at `off`, or `None` when out of bounds.
#[must_use]
pub fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let bytes = data.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// One past the last byte of the party block for `ptr`, or `None` on overflow.
#[must_use]
pub fn party_block_end(ptr: u32, layout: PartyLayout) -> Option<u32> {
    let span = layout.count_offset + 4 + (PARTY_SLOT_LEN * PARTY_SLOT_COUNT) as u32;
    ptr.checked_add(span)
}

/// True when `ptr` and its whole party block sit inside DS main RAM.
#[must_use]
pub fn valid_party_ptr(ptr: u32, layout: PartyLayout) -> bool {
    if ptr < DS_RAM_START {
        return false;
    }
    party_block_end(ptr, layout).is_some_and(|end| end <= DS_RAM_END)
}

/// Read the party count and the six raw slots through `view`.
pub fn read_party(view: &RamView<'_>, layout: PartyLayout) -> Result<PartyDump, PartyError> {
    let ptr = view.party_ptr().ok_or(PartyError::NoPointer)?;
    if !valid_party_ptr(ptr, layout) {
        return Err(PartyError::InvalidPointer(ptr));
    }
    let count_addr = ptr + layout.count_offset;
    let count = view
        .u32_at(count_addr)
        .ok_or(PartyError::Truncated { addr: count_addr })?;
    let slots_addr = ptr + layout.slots_offset;
    let raw = view
        .bytes_at(slots_addr, PARTY_SLOT_LEN * PARTY_SLOT_COUNT)
        .ok_or(PartyError::Truncated { addr: slots_addr })?;
    let (slots, _) = raw.as_chunks::<PARTY_SLOT_LEN>();
    let slots = slots.to_vec();
    Ok(PartyDump { ptr, count, slots })
}

/// Lowercase hex of a slot, no separators (440 chars for 220 bytes).
#[must_use]
pub fn hex_slot(slot: &[u8]) -> String {
    let mut out = String::with_capacity(slot.len() * 2);
    for byte in slot {
        out.push(char::from_digit((byte >> 4) as u32, 16).unwrap_or('0'));
        out.push(char::from_digit((byte & 0xf) as u32, 16).unwrap_or('0'));
    }
    out
}

/// Lines to print for one periodic dump.
#[must_use]
pub fn render_dump(view: &RamView<'_>, layout: PartyLayout, prefix: &str) -> Vec<String> {
    match read_party(view, layout) {
        Ok(dump) => {
            let mut lines = Vec::with_capacity(PARTY_SLOT_COUNT + 1);
            lines.push(format!(
                "{prefix} src={} ptr=0x{:08X} count={}",
                view.source.label(),
                dump.ptr,
                dump.count
            ));
            for (i, slot) in dump.slots.iter().enumerate() {
                lines.push(format!("{prefix} slot{i}={}", hex_slot(slot)));
            }
            lines
        }
        Err(err) => vec![format!(
            "{prefix} src={} skipped: {}",
            view.source.label(),
            describe_error(err)
        )],
    }
}

/// Human-readable reason for a skipped dump.
#[must_use]
pub fn describe_error(err: PartyError) -> String {
    match err {
        PartyError::NoPointer => format!("party pointer unreadable at 0x{PARTY_PTR_ADDR:08X}"),
        PartyError::InvalidPointer(ptr) => {
            format!(
                "invalid party pointer 0x{ptr:08X} outside 0x{DS_RAM_START:08X}..0x{DS_RAM_END:08X}"
            )
        }
        PartyError::Truncated { addr } => format!("main RAM truncated at 0x{addr:08X}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARTY_BLOCK_LEN: usize = PARTY_SLOTS_OFFSET as usize + PARTY_SLOT_LEN * PARTY_SLOT_COUNT;

    fn ram_len() -> usize {
        PARTY_BLOCK_LEN
    }

    /// Build a synthetic main-RAM view: pointer at 0x24, count and slots filled.
    fn fake_ram(ptr: u32, count: u32) -> Vec<u8> {
        let base = ptr.checked_sub(DS_RAM_START).unwrap_or(0) as usize;
        let mut ram = vec![0u8; base + ram_len()];
        let ptr_off = (PARTY_PTR_ADDR - DS_RAM_START) as usize;
        ram[ptr_off..ptr_off + 4].copy_from_slice(&ptr.to_le_bytes());
        if ptr >= DS_RAM_START {
            let count_off = base + PARTY_COUNT_OFFSET as usize;
            ram[count_off..count_off + 4].copy_from_slice(&count.to_le_bytes());
            let slots_off = base + PARTY_SLOTS_OFFSET as usize;
            for i in 0..PARTY_SLOT_LEN * PARTY_SLOT_COUNT {
                ram[slots_off + i] = (i % 256) as u8;
            }
        }
        ram
    }

    #[test]
    fn reads_little_endian_u32() {
        let data = [0x24, 0x00, 0x00, 0x02];
        assert_eq!(read_u32_le(&data, 0), Some(0x0200_0024));
    }

    #[test]
    fn u32_read_out_of_bounds_is_none() {
        let data = [0u8; 3];
        assert_eq!(read_u32_le(&data, 0), None);
        assert_eq!(read_u32_le(&data, 1), None);
    }

    #[test]
    fn party_ptr_is_read_from_0x02000024() {
        let ram = fake_ram(0x0220_0000, 2);
        let view = RamView::new(&ram, RamSource::MemoryMap);
        assert_eq!(view.party_ptr(), Some(0x0220_0000));
    }

    #[test]
    fn pointer_validation_boundaries() {
        assert!(!valid_party_ptr(0x01FF_FFFF, B2W2), "below DS main RAM");
        assert!(valid_party_ptr(DS_RAM_START, B2W2), "base of main RAM");
        assert!(valid_party_ptr(0x023E_0000, B2W2), "still fits the block");
        assert!(
            !valid_party_ptr(0x023F_FFFF, B2W2),
            "block runs past 0x02400000"
        );
        assert!(!valid_party_ptr(DS_RAM_END, B2W2), "exclusive end");
        assert!(!valid_party_ptr(0xFFFF_FFFF, B2W2), "overflowing pointer");
    }

    #[test]
    fn reads_count_and_six_raw_slots() {
        let ram = fake_ram(0x0220_0000, 3);
        let view = RamView::new(&ram, RamSource::MemoryMap);
        let dump = read_party(&view, B2W2).expect("dump");
        assert_eq!(dump.ptr, 0x0220_0000);
        assert_eq!(dump.count, 3);
        assert_eq!(dump.slots.len(), PARTY_SLOT_COUNT);
        assert_eq!(dump.slots[0][0], 0);
        assert_eq!(dump.slots[0][1], 1);
        assert_eq!(dump.slots[1][0], PARTY_SLOT_LEN as u8);
        assert_eq!(dump.slots[5][PARTY_SLOT_LEN - 1], 39);
    }

    #[test]
    fn invalid_pointer_is_reported_not_dumped() {
        let ram = fake_ram(0x0100_0000, 1);
        let view = RamView::new(&ram, RamSource::SystemRam);
        assert_eq!(
            read_party(&view, B2W2),
            Err(PartyError::InvalidPointer(0x0100_0000))
        );
        let lines = render_dump(&view, B2W2, "[ram]");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("skipped"), "{}", lines[0]);
        assert!(lines[0].contains("0x01000000"), "{}", lines[0]);
        assert!(lines[0].contains("src=system_ram"), "{}", lines[0]);
    }

    #[test]
    fn unreadable_pointer_is_reported() {
        let ram = vec![0u8; 8];
        let view = RamView::new(&ram, RamSource::MemoryMap);
        assert_eq!(read_party(&view, B2W2), Err(PartyError::NoPointer));
        assert!(render_dump(&view, B2W2, "[ram]")[0].contains("unreadable"));
    }

    #[test]
    fn truncated_block_is_reported() {
        let mut ram = fake_ram(0x0220_0000, 1);
        let slots_off = (0x0220_0000 - DS_RAM_START) as usize + PARTY_SLOTS_OFFSET as usize;
        ram.truncate(slots_off + 10);
        let view = RamView::new(&ram, RamSource::MemoryMap);
        assert_eq!(
            read_party(&view, B2W2),
            Err(PartyError::Truncated {
                addr: 0x0220_0000 + PARTY_SLOTS_OFFSET
            })
        );
    }

    #[test]
    fn hex_slot_is_compact_lowercase() {
        let slot = [0x00u8, 0x0f, 0xa5, 0xff];
        assert_eq!(hex_slot(&slot), "000fa5ff");
        let full = [0xABu8; PARTY_SLOT_LEN];
        assert_eq!(hex_slot(&full).len(), PARTY_SLOT_LEN * 2);
    }

    #[test]
    fn dump_has_one_count_line_plus_six_slot_lines() {
        let ram = fake_ram(0x0220_0000, 6);
        let view = RamView::new(&ram, RamSource::MemoryMap);
        let lines = render_dump(&view, B2W2, "[ram]");
        assert_eq!(lines.len(), 1 + PARTY_SLOT_COUNT);
        assert!(lines[0].contains("ptr=0x02200000"), "{}", lines[0]);
        assert!(lines[0].contains("count=6"), "{}", lines[0]);
        assert!(lines[0].contains("src=memory_map"), "{}", lines[0]);
        for (i, line) in lines[1..].iter().enumerate() {
            assert!(line.starts_with(&format!("[ram] slot{i}=")), "{line}");
            assert_eq!(
                line.len(),
                "[ram] slot0=".len() + PARTY_SLOT_LEN * 2,
                "{line}"
            );
        }
    }

    #[test]
    fn picks_the_layout_from_the_game_code() {
        assert_eq!(layout_for_game_code(b"IMWE"), BOUNDLESS);
        assert_eq!(layout_for_game_code(b"IREO"), B2W2);
        assert_eq!(layout_for_game_code(b"IRDO"), B2W2);
        assert_eq!(layout_for_game_code(b""), B2W2);
        assert_eq!(BOUNDLESS.slots_offset, 0x197F8);
    }

    #[test]
    fn reads_the_boundless_party_block() {
        let ptr = DS_RAM_START + 0x100;
        let mut data = vec![
            0u8;
            (0x100 + BOUNDLESS.slots_offset) as usize
                + PARTY_SLOT_LEN * PARTY_SLOT_COUNT
        ];
        data[0x24..0x28].copy_from_slice(&ptr.to_le_bytes());
        let count_at = (0x100 + BOUNDLESS.count_offset) as usize;
        data[count_at..count_at + 4].copy_from_slice(&3u32.to_le_bytes());
        data[(0x100 + BOUNDLESS.slots_offset) as usize] = 0xAB;
        let view = RamView::new(&data, RamSource::MemoryMap);
        let dump = read_party(&view, BOUNDLESS).expect("dump");
        assert_eq!(dump.count, 3);
        assert_eq!(dump.slots[0][0], 0xAB);
    }
}
