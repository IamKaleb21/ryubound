//! Badges and current zone, read from DS main RAM.
//!
//! Ported from souldew's Gen 5 live reader (`shared/live/parse.mjs` `readBadgesGen5`,
//! `shared/live/location.mjs` `readB2W2`), with the offsets re-measured on a live dump of
//! Boundless Black 2 (`IMWE`).
//!
//! Both readers go through the save-block pointer the game keeps at `0x02000024`, masked to
//! 24 bits (`readB2W2`): the pointer is an address in main RAM, and its low three bytes plus
//! [`DS_RAM_START`] are the save data's base.
//!
//! - **Badges** — the game keeps the save blocks in RAM in the `.sav` order (the bag before the
//!   party, PKHeX `SaveBlockAccessor5B2W2`), so the Misc block (money `u32` @ +0, badge flags
//!   `u8` @ +4) sits a fixed step behind the party block: `0x21100 - 0x18E00` bytes after the
//!   PartyCore's start (`readBadgesGen5`), a bit per badge. Read only from a block that reads as
//!   a real party (count 1..=6), with the trainer's ID behind it filled in, and a real amount of
//!   money — the three things `readBadgesGen5` trusts it by; there is no party to match the
//!   trainer's ID against here, so the ID only has to be set at all.
//! - **Zone** — Black 2/White 2 keep a copy of the current zone's 48-byte header from the ROM's
//!   zone table (a/0/1/2), with the zone's own id after it (offset +0x30, NDS-Ironmon-Tracker's
//!   `childMapHeader`, parent zone at +0x18). The copy sits at main pointer + `0x41B2C` in retail
//!   B2W2 (`readB2W2`, checked live in Black 2/White 2 US) and at main pointer + `0x5232C` in
//!   Boundless Black 2.
//!
//! Live verification of the Boundless offsets (2026-12-12, RAM dump of the running game in
//! Floccesy Town's Pokémon Center, save pointer `0x02239CC4`): the party block sits at
//! pointer + `0x197F0` (retail + `0xD0`, as the frontend found), the Misc block behind it reads
//! money 3696 and badges `0x00` — byte for byte the `.sav` at `0x21100` — and the only copy of a
//! zone header in main RAM sits at pointer + `0x5232C`: it equals the ROM's own 48-byte header of
//! zone 443 byte for byte, followed by `443` (place "Pueblo Ocre"). Retail's + `0x41B2C` lands in
//! the encrypted party there, so the hack's static data is shifted as a whole. Not verified live:
//! the copy's address over a zone change (the frontend's `--tap` takes one button per run, so the
//! player never left the Center here); it is a static slot of the game's own map-header struct,
//! and a wrong slot reads as an id that is no zone (`None` only rejects 0, so the ROM's zone
//! table is the real validator — see `shared/live/location.mjs`).

/// Base of DS main RAM: the slice handed to [`badges`] and [`zone`] starts here.
pub const DS_RAM_START: u32 = 0x0200_0000;
/// Exclusive end of DS main RAM.
pub const DS_RAM_END: u32 = 0x0240_0000;

/// Where the game stores the save-block pointer (`readB2W2` `GEN5_MAIN_PTR`).
const SAVE_PTR_ADDR: u32 = 0x0200_0024;
/// The pointer's 24-bit address (a main-RAM offset added to [`DS_RAM_START`]).
const SAVE_PTR_MASK: u32 = 0x00FF_FFFF;
/// The PartyCore behind the save pointer: capacity `u32` @ +0, count `u32` @ +4, slots @ +8.
const PARTY_CORE: u32 = 0x19720;
/// The trainer data block behind the PartyCore, its TID at +0x14 (`GEN5_TRAINER`).
const TRAINER_BLOCK: u32 = 0x600;
const TRAINER_TID: u32 = TRAINER_BLOCK + 0x14;
const TRAINER_SID: u32 = TRAINER_BLOCK + 0x16;
/// Parties hold 6 Pokémon at most.
const PARTY_MAX: u32 = 6;
/// The Misc block after the PartyCore (`0x21100 - 0x18E00`, PKHeX `SaveBlockAccessor5B2W2`).
const MISC_BLOCK: u32 = 0x21100 - 0x18E00;
/// `u32` money at the start of the Misc block; anything above this is not a real amount.
const MONEY_MAX: u32 = 9_999_999;
/// Badge flags: a bit per badge, 8 badges.
const BADGE_BYTE: u32 = MISC_BLOCK + 4;
/// The zone id the game repeats after the copy of the zone's 48-byte header.
const ZONE_ID_AFTER_HEADER: u32 = 0x30;

/// Offsets of the two readers behind the save pointer, per game build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    /// Start of the PartyCore (count at +4).
    party_core: u32,
    /// Start of the copy of the current zone's 48-byte header (id at +0x30).
    zone_copy: u32,
}

/// Retail Black 2 / White 2 (`IREO` and the other languages): souldew's constants, checked live
/// in the US games.
const B2W2: Layout = Layout {
    party_core: PARTY_CORE,
    zone_copy: 0x41B2C,
};

/// Boundless Black 2 (`IMWE`): the party block `0xD0` later than retail, the zone-header copy
/// `0x10800` later. Both measured on a live RAM dump, 2026-12-12 (see the module docs).
const BOUNDLESS: Layout = Layout {
    party_core: PARTY_CORE + 0xD0,
    zone_copy: 0x5232C,
};

/// The layout of a ROM header game code (bytes 0x0C..0x10 of the `.nds`); every code but the
/// hack's is read as retail Black 2 / White 2, as in the frontend.
fn layout_for(game_code: &[u8]) -> Layout {
    match game_code {
        b"IMWE" => BOUNDLESS,
        _ => B2W2,
    }
}

/// Little-endian `u16` at `addr`, or `None` outside the slice.
fn u16_at(ram: &[u8], addr: u32) -> Option<u16> {
    let off = addr.checked_sub(DS_RAM_START)? as usize;
    let bytes = ram.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// Little-endian `u32` at `addr`, or `None` outside the slice.
fn u32_at(ram: &[u8], addr: u32) -> Option<u32> {
    let off = addr.checked_sub(DS_RAM_START)? as usize;
    let bytes = ram.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Little-endian `u8` at `addr`, or `None` outside the slice.
fn u8_at(ram: &[u8], addr: u32) -> Option<u8> {
    let off = addr.checked_sub(DS_RAM_START)? as usize;
    ram.get(off).copied()
}

/// The main-RAM address of the save data, from the pointer at [`SAVE_PTR_ADDR`], or `None`
/// before the game wrote one (the pointer is 0 or points out of main RAM).
fn save_base(ram: &[u8]) -> Option<u32> {
    let ptr = u32_at(ram, SAVE_PTR_ADDR)?;
    let a24 = ptr & SAVE_PTR_MASK;
    if a24 == 0 {
        return None;
    }
    let base = DS_RAM_START.checked_add(a24)?;
    if base >= DS_RAM_END {
        return None;
    }
    Some(base)
}

/// The badges the player has (a bit per badge, 0..=8), read from the Misc block behind the
/// party block; `None` when `ram` holds no save data or no party to trust the block by.
///
/// `ram` starts at [`DS_RAM_START`]; `game_code` is the ROM header's code (`IMWE` for
/// Boundless Black 2, `IREO`/`IRDO`/... for retail Black 2 / White 2).
#[must_use]
pub fn badges(ram: &[u8], game_code: &[u8]) -> Option<u8> {
    let core = save_base(ram)?.checked_add(layout_for(game_code).party_core)?;
    let count = u32_at(ram, core.checked_add(4)?)?;
    if !(1..=PARTY_MAX).contains(&count) {
        return None;
    }
    // The trainer behind the party: a block that is not the save data's has none. (souldew also
    // matches the ID against the party's own trainer; with no party here, it only has to be set.)
    let tid = u16_at(ram, core.checked_add(TRAINER_TID)?)?;
    let sid = u16_at(ram, core.checked_add(TRAINER_SID)?)?;
    if (tid, sid) == (0, 0) || (tid, sid) == (u16::MAX, u16::MAX) {
        return None;
    }
    let misc = core.checked_add(MISC_BLOCK)?;
    if u32_at(ram, misc)? > MONEY_MAX {
        return None;
    }
    let bits = u8_at(ram, core.checked_add(BADGE_BYTE)?)?;
    Some(bits.count_ones() as u8)
}

/// The zone the player is in (the hack's and Black 2/White 2's own zone id, not a place id), or
/// `None` before the game set up the field (zeroed RAM reads as zone 0, Black City) or when no
/// zone header copy is behind the save pointer.
///
/// `ram` starts at [`DS_RAM_START`]; `game_code` is the ROM header's code (`IMWE` for
/// Boundless Black 2, `IREO`/`IRDO`/... for retail Black 2 / White 2).
#[must_use]
pub fn zone(ram: &[u8], game_code: &[u8]) -> Option<u16> {
    let base = save_base(ram)?;
    let copy = base.checked_add(layout_for(game_code).zone_copy)?;
    let id = u16_at(ram, copy.checked_add(ZONE_ID_AFTER_HEADER)?)?;
    if id == 0 {
        return None;
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::{badges, zone};

    /// Base of DS main RAM: the argument slice starts here.
    const BASE: u32 = 0x0200_0000;
    const RAM_LEN: usize = 0x40_0000;
    /// Pointer word the game stores the save data behind.
    const PTR_ADDR: u32 = 0x0200_0024;
    /// Save-block pointer used by the synthetic dumps.
    const PTR: u32 = 0x0220_0000;

    /// An all-zero main-RAM image with `PTR` in place.
    fn ram() -> Vec<u8> {
        let mut ram = vec![0u8; RAM_LEN];
        put_u32(&mut ram, PTR_ADDR, PTR);
        ram
    }

    fn off(addr: u32) -> usize {
        (addr - BASE) as usize
    }

    fn put_u16(ram: &mut [u8], addr: u32, v: u16) {
        ram[off(addr)..off(addr) + 2].copy_from_slice(&v.to_le_bytes());
    }

    fn put_u32(ram: &mut [u8], addr: u32, v: u32) {
        ram[off(addr)..off(addr) + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// Write a plausible party block (capacity, count, the trainer's ID behind it) at `core`.
    fn party_at(ram: &mut [u8], core: u32, count: u32) {
        put_u32(ram, core, 6);
        put_u32(ram, core + 4, count);
        put_u16(ram, core + 0x600 + 0x14, 1264);
        put_u16(ram, core + 0x600 + 0x16, 21239);
    }

    /// Write the Misc block (money, badge bits) at `core + 0x8300`.
    fn misc_at(ram: &mut [u8], core: u32, money: u32, badge_bits: u8) {
        put_u32(ram, core + 0x8300, money);
        ram[off(core + 0x8300 + 4)] = badge_bits;
    }

    // ------------------------------------------------ badges

    #[test]
    fn badges_boundless_counts_the_set_bits() {
        let mut ram = ram();
        let core = PTR + 0x197F0;
        party_at(&mut ram, core, 3);
        misc_at(&mut ram, core, 3696, 0b0000_0110);
        assert_eq!(badges(&ram, b"IMWE"), Some(2));
    }

    #[test]
    fn badges_boundless_eight_and_none_set_bits() {
        let mut ram = ram();
        let core = PTR + 0x197F0;
        party_at(&mut ram, core, 1);
        misc_at(&mut ram, core, 0, 0xFF);
        assert_eq!(badges(&ram, b"IMWE"), Some(8));
        misc_at(&mut ram, core, 0, 0);
        assert_eq!(badges(&ram, b"IMWE"), Some(0));
    }

    #[test]
    fn badges_retail_uses_the_retail_layout() {
        let mut ram = ram();
        let core = PTR + 0x19720;
        party_at(&mut ram, core, 3);
        misc_at(&mut ram, core, 12_345, 0b0000_0011);
        // Retail Black 2 / White 2 and the hack read different places.
        assert_eq!(badges(&ram, b"IREO"), Some(2));
        assert_eq!(badges(&ram, b"IMWE"), None);
        assert_eq!(badges(&ram, b"IRDO"), Some(2));
    }

    #[test]
    fn badges_boundless_does_not_read_the_retail_layout() {
        let mut ram = ram();
        let core = PTR + 0x197F0;
        party_at(&mut ram, core, 3);
        misc_at(&mut ram, core, 3696, 0b0000_0001);
        assert_eq!(badges(&ram, b"IMWE"), Some(1));
        assert_eq!(badges(&ram, b"IREO"), None);
    }

    #[test]
    fn badges_none_without_a_party() {
        let mut ram = ram();
        let core = PTR + 0x197F0;
        party_at(&mut ram, core, 0);
        misc_at(&mut ram, core, 3696, 0xFF);
        assert_eq!(badges(&ram, b"IMWE"), None);
        party_at(&mut ram, core, 7); // a count a party block cannot hold
        assert_eq!(badges(&ram, b"IMWE"), None);
    }

    #[test]
    fn badges_none_when_the_money_is_not_a_real_amount() {
        let mut ram = ram();
        let core = PTR + 0x197F0;
        party_at(&mut ram, core, 3);
        misc_at(&mut ram, core, 10_000_000, 0xFF);
        assert_eq!(badges(&ram, b"IMWE"), None);
        misc_at(&mut ram, core, u32::MAX, 0xFF);
        assert_eq!(badges(&ram, b"IMWE"), None);
        misc_at(&mut ram, core, 9_999_999, 0xFF); // the boundary is a real amount
        assert_eq!(badges(&ram, b"IMWE"), Some(8));
    }

    #[test]
    fn badges_none_when_the_trainer_id_is_missing() {
        let mut ram = ram();
        let core = PTR + 0x197F0;
        party_at(&mut ram, core, 3);
        misc_at(&mut ram, core, 3696, 0xFF);
        put_u16(&mut ram, core + 0x600 + 0x14, 0);
        put_u16(&mut ram, core + 0x600 + 0x16, 0);
        assert_eq!(badges(&ram, b"IMWE"), None);
    }

    #[test]
    fn badges_none_without_a_save_pointer() {
        let mut ram = ram();
        put_u32(&mut ram, PTR_ADDR, 0);
        assert_eq!(badges(&ram, b"IMWE"), None);
        // A pointer outside main RAM is not a save block either.
        put_u32(&mut ram, PTR_ADDR, 0x0800_0000);
        assert_eq!(badges(&ram, b"IMWE"), None);
        // Nor is one whose blocks would end past the slice.
        put_u32(&mut ram, PTR_ADDR, BASE + RAM_LEN as u32 - 0x1000);
        assert_eq!(badges(&ram, b"IMWE"), None);
    }

    #[test]
    fn badges_none_on_a_truncated_ram_slice() {
        let ram = vec![0u8; 0x100];
        assert_eq!(badges(&ram, b"IMWE"), None);
        assert_eq!(zone(&ram, b"IMWE"), None);
    }

    // ------------------------------------------------ zone

    /// Write a zone-header copy of zone `id` (48 bytes, the id after it) at `addr`.
    fn zone_copy_at(ram: &mut [u8], addr: u32, id: u16, parent: u16, place: u16) {
        for (i, b) in ram[off(addr)..off(addr) + 48].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(7).wrapping_add(3);
        }
        put_u16(ram, addr + 0x18, parent);
        put_u16(ram, addr + 0x1A, place);
        put_u16(ram, addr + 0x30, id);
    }

    #[test]
    fn zone_boundless_reads_the_copy_behind_the_pointer() {
        let mut ram = ram();
        zone_copy_at(&mut ram, PTR + 0x5232C, 443, 439, 122);
        assert_eq!(zone(&ram, b"IMWE"), Some(443));
        // The retail address holds something else in the hack's RAM.
        zone_copy_at(&mut ram, PTR + 0x41B2C, 428, 427, 117);
        assert_eq!(zone(&ram, b"IMWE"), Some(443));
    }

    #[test]
    fn zone_retail_reads_the_retail_copy() {
        let mut ram = ram();
        zone_copy_at(&mut ram, PTR + 0x41B2C, 437, 427, 124);
        assert_eq!(zone(&ram, b"IREO"), Some(437));
        assert_eq!(zone(&ram, b"IMWE"), None);
    }

    #[test]
    fn zone_none_before_the_field_is_set_up() {
        // Power-on: the pointer is set and the copy still zeroed – zone 0 would be Black City.
        let ram = ram();
        assert_eq!(zone(&ram, b"IMWE"), None);
        assert_eq!(zone(&ram, b"IREO"), None);
    }

    #[test]
    fn zone_none_without_a_save_pointer() {
        let mut ram = ram();
        zone_copy_at(&mut ram, PTR + 0x5232C, 443, 439, 122);
        put_u32(&mut ram, PTR_ADDR, 0);
        assert_eq!(zone(&ram, b"IMWE"), None);
        put_u32(&mut ram, PTR_ADDR, BASE + RAM_LEN as u32 - 0x100);
        assert_eq!(zone(&ram, b"IMWE"), None);
    }

    // ------------------------------------------------ a real dump

    /// The live check, over a dump from the frontend:
    ///
    /// ```text
    /// RYU_RAM_DUMP=/tmp/ryu-t6-fZsVp5/dump1.bin cargo test -- --ignored --nocapture
    /// ```
    ///
    /// On the 2026-12-12 Boundless dump (game in Floccesy Town's Pokémon Center) this reads
    /// badges 0 and zone 443.
    #[test]
    #[ignore = "needs a real RAM dump in RYU_RAM_DUMP (see the doc comment)"]
    fn live_dump_reads_badges_and_zone() {
        let path = std::env::var("RYU_RAM_DUMP").expect("RYU_RAM_DUMP=<dump from --dump-ram>");
        let ram = std::fs::read(&path).expect("the dump is not readable");
        let code = std::env::var("RYU_GAME_CODE").unwrap_or_else(|_| "IMWE".to_string());
        let badges = badges(&ram, code.as_bytes());
        let zone = zone(&ram, code.as_bytes());
        eprintln!("{path}: {code} badges={badges:?} zone={zone:?}");
        let badges = badges.unwrap_or_else(|| panic!("{path}: no badges read"));
        assert!(badges <= 8, "{path}: {badges} badges");
        let zone = zone.unwrap_or_else(|| panic!("{path}: no zone read"));
        assert_ne!(zone, 0, "{path}: zone 0 is zeroed RAM");
    }
}
