//! The Rust port of `rust/adapter/battle5.ts` – souldew's Gen 5 battle-flag locator
//! (`shared/live/battle5.mjs` `gen5BattleCode`), with the ROM as the bytes the adapter hands it.
//!
//! Ported from souldew (https://github.com/souldewapp/souldew), GPL-3.0.
//! Original file: `rust/battle5-rs/src/port.rs`.
//!
//! A Black/White or Black 2/White 2 ROM loads its battle overlay (overlay 93, 167) over the field's code
//! for each battle, so the bytes of the battle's own code stand at the overlay's RAM address while a battle
//! runs, and the field's code is back when it ends. Where those bytes are in this ROM comes from the ROM's
//! ARM9 overlay table: 32 bytes per overlay (id, RAM address, size, …, file id, flags – compressed with
//! NitroSDK's backward LZ when bit 24 of the flags is set), each overlay's file found through the FAT.
//! The bytes of the battle code (Thumb, no address in them) must be in exactly one overlay, and no other
//! overlay that loads over that place may hold them there.

use serde_json::{Map, Value};

/// The battle code's bytes and the flag word's offset in them, per family (`BATTLE_CODE5`).
const BATTLE_CODE_BW: [u8; 16] = [
    0x00, 0x21, 0x21, 0x54, 0x92, 0x30, 0x21, 0x54, 0x01, 0x20, 0x28, 0x60, 0x75, 0x4e, 0x70, 0x1e,
];
const FLAG_BW: u32 = 0;
const BATTLE_CODE_B2W2: [u8; 20] = [
    0x30, 0x1c, 0xfc, 0x30, 0x03, 0x60, 0x20, 0x1f, 0x32, 0x50, 0x10, 0x1c, 0x00, 0x21, 0x03, 0x22,
    0x00, 0x23, 0x00, 0x24,
];
const FLAG_B2W2: u32 = 12;

/// The start of DS main RAM: a battle code outside it would never be read.
const RAM_START: u32 = 0x0200_0000;
/// The exclusive end of DS main RAM.
const RAM_END: u32 = 0x0240_0000;

/// A Gen 5 game's battle-code family (`gen5CodeFamily`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Bw,
    B2w2,
}

impl Family {
    fn bytes(self) -> &'static [u8] {
        match self {
            Family::Bw => &BATTLE_CODE_BW,
            Family::B2w2 => &BATTLE_CODE_B2W2,
        }
    }

    fn flag(self) -> u32 {
        match self {
            Family::Bw => FLAG_BW,
            Family::B2w2 => FLAG_B2W2,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Family::Bw => "bw",
            Family::B2w2 => "b2w2",
        }
    }
}

/// One ARM9 overlay of the ROM with the RAM address the game loads it at.
struct Overlay {
    id: u32,
    ram: u32,
    bytes: Vec<u8>,
}

/// Port of `battleCode5` (`rust/adapter/battle5.ts`): the ROM as lowercase hex, then `gen5_battle_code`.
pub fn battle_code5(rom_hex: String) -> Result<Option<Value>, String> {
    let mut rom = Vec::with_capacity(rom_hex.len() / 2);
    for pair in rom_hex.as_bytes().chunks(2) {
        let text = std::str::from_utf8(pair).unwrap_or_default();
        // (a pair the guard let through is two hex digits; anything else reads as 0, like `parseInt` → NaN)
        rom.push(u8::from_str_radix(text, 16).unwrap_or(0));
    }
    Ok(gen5_battle_code(&rom))
}

/// `gen5BattleCode(rom)`: `{ addr, at, bytes, overlay, family }`, or `None`. Takes the ROM's own bytes, so
/// a caller with a whole 512 MB ROM never has to hand them over as hex (the frontend's path).
pub fn gen5_battle_code(rom: &[u8]) -> Option<Value> {
    if rom.len() < 0x200 {
        return None;
    }
    let family = gen5_code_family(&ascii(rom, 0x0c, 4))?;
    let sig = family.bytes();
    let overlays = nds_overlays_at(rom);
    let mut found: Vec<(&Overlay, usize)> = Vec::new();
    for o in &overlays {
        for k in find_all(&o.bytes, sig, 4) {
            found.push((o, k));
        }
    }
    if found.len() != 1 {
        return None;
    }
    let (o, k) = found[0];
    let at = o.ram.wrapping_add(k as u32);
    let n = sig.len() as u32;
    if at < RAM_START || at + n > RAM_END {
        return None;
    }
    // Another overlay that loads over the same place (the field's, a menu's): its bytes there must differ,
    // or they would say nothing about which code runs.
    for x in &overlays {
        if std::ptr::eq(x, o) || at < x.ram {
            continue;
        }
        let end = u64::from(x.ram) + x.bytes.len() as u64;
        if u64::from(at) + u64::from(n) > end {
            continue;
        }
        let from = (at - x.ram) as usize;
        if x.bytes[from..from + n as usize] == *sig {
            return None;
        }
    }
    let mut out = Map::new();
    out.insert("addr".to_string(), Value::from(at + family.flag()));
    out.insert("at".to_string(), Value::from(at));
    out.insert(
        "bytes".to_string(),
        Value::Array(sig.iter().map(|&b| Value::from(b)).collect()),
    );
    out.insert("overlay".to_string(), Value::from(o.id));
    out.insert("family".to_string(), Value::from(family.name()));
    Some(Value::Object(out))
}

/// `gen5CodeFamily`: a Gen 5 game code's family, a hack's by its base game's.
fn gen5_code_family(code: &str) -> Option<Family> {
    let base = base_code_of(code);
    let c: String = base.chars().take(3).collect::<String>().to_uppercase();
    match c.as_str() {
        "IRB" | "IRA" => Some(Family::Bw),
        "IRE" | "IRD" => Some(Family::B2w2),
        _ => None,
    }
}

/// `baseCodeOf` (`shared/hackprofiles.mjs`): the game code a reader should go by. `HACK_PROFILES` has one
/// NDS entry – Boundless Black 2's `IMWE` on Black 2's `IREO`.
fn base_code_of(code: &str) -> String {
    let c = code.trim().to_uppercase();
    if c == "IMWE" { "IREO".to_string() } else { c }
}

/// `ndsOverlaysAt`: the ARM9 overlays with their RAM addresses, decompressing the packed ones.
fn nds_overlays_at(rom: &[u8]) -> Vec<Overlay> {
    let mut out = Vec::new();
    if rom.len() < 0x200 {
        return out;
    }
    let off = u32_at(rom, 0x50) as usize;
    let size = u32_at(rom, 0x54) as usize;
    let fat = u32_at(rom, 0x48) as usize;
    let fat_size = u32_at(rom, 0x4c) as usize;
    if off == 0
        || off.checked_add(size).is_none_or(|end| end > rom.len())
        || fat.checked_add(fat_size).is_none_or(|end| end > rom.len())
    {
        return out;
    }
    let mut o = off;
    while o + 32 <= off + size {
        let file = u32_at(rom, o + 0x18) as usize;
        if file.checked_add(1).is_none_or(|n| n * 8 > fat_size) {
            o += 32;
            continue;
        }
        let start = u32_at(rom, fat + file * 8) as usize;
        let end = u32_at(rom, fat + file * 8 + 4) as usize;
        if end <= start || end > rom.len() {
            o += 32;
            continue;
        }
        let mut bytes = rom[start..end].to_vec();
        if u32_at(rom, o + 0x1c) & 0x0100_0000 != 0 {
            match blz_decompress(&bytes) {
                Ok(raw) => bytes = raw,
                Err(_) => {
                    o += 32;
                    continue;
                }
            }
        }
        out.push(Overlay {
            id: u32_at(rom, o),
            ram: u32_at(rom, o + 4),
            bytes,
        });
        o += 32;
    }
    out
}

/// `blzDecompress` (`shared/nds.mjs:144`): NitroSDK's backward LZ – the packed bytes at the end of the
/// buffer, a footer of 8 bytes (the packed length in its low 24 bits, the length increase above it).
fn blz_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let len = data.len();
    if len < 8 {
        return Ok(data.to_vec());
    }
    let inc = u32_at(data, len - 4);
    if inc == 0 {
        return Ok(data.to_vec());
    }
    let hdr = u32::from(data[len - 5]);
    let enc = u32_at(data, len - 8) & 0x00ff_ffff;
    if enc > len as u32 || hdr < 8 || hdr > enc || inc > 0x0400_0000 {
        return Err("bad BLZ footer".to_string());
    }
    let keep = len - enc as usize;
    let mut raw = vec![0u8; len + inc as usize];
    raw[..keep].copy_from_slice(&data[..keep]);
    let mut pak = len - hdr as usize;
    let mut r = raw.len();
    let mut mask = 0u32;
    let mut flags = 0u32;
    while r > keep {
        mask >>= 1;
        if mask == 0 {
            if pak <= keep {
                break;
            }
            pak -= 1;
            flags = u32::from(data[pak]);
            mask = 0x80;
        }
        if flags & mask == 0 {
            if pak <= keep {
                break;
            }
            pak -= 1;
            r -= 1;
            raw[r] = data[pak];
        } else {
            if pak < keep + 2 {
                break;
            }
            pak -= 1;
            let mut pos = u32::from(data[pak]) << 8;
            pak -= 1;
            pos |= u32::from(data[pak]);
            let mut l = (pos >> 12) as usize + 3;
            let pos = (pos & 0xfff) as usize + 3;
            if r < l + keep {
                l = r - keep;
            }
            for _ in 0..l {
                r -= 1;
                raw[r] = raw[r + pos];
            }
        }
    }
    Ok(raw)
}

/// `findAll`: the offsets of `needle` in `hay`, at most `max`.
fn find_all(hay: &[u8], needle: &[u8], max: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let n = needle.len();
    if n < 2 || hay.len() < n {
        return out;
    }
    for i in 0..=hay.len() - n {
        if hay[i] != needle[0] || hay[i + 1] != needle[1] {
            continue;
        }
        if hay[i..i + n] == *needle {
            out.push(i);
            if out.len() >= max {
                break;
            }
        }
    }
    out
}

/// `ascii(b, o, n)`: those bytes as characters (Latin-1), trailing NULs dropped.
fn ascii(b: &[u8], o: usize, n: usize) -> String {
    let from = o.min(b.len());
    let to = o.saturating_add(n).min(b.len());
    let text: String = b[from..to].iter().map(|&c| char::from(c)).collect();
    text.trim_end_matches('\0').to_string()
}

/// A little-endian `u32`; a read past the end is `NaN >>> 0` in JS, which is 0.
fn u32_at(b: &[u8], o: usize) -> u32 {
    match b.get(o..o.saturating_add(4)) {
        Some(x) => {
            u32::from(x[0]) | u32::from(x[1]) << 8 | u32::from(x[2]) << 16 | u32::from(x[3]) << 24
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of the synthetic ROMs `gen/fixtures.mjs` builds and the recording's cases point at.
    fn fixture(bytes: &'static [u8]) -> Value {
        gen5_battle_code(bytes).unwrap_or(Value::Null)
    }

    const B2W2_PLAIN: &[u8] = include_bytes!("../../tests/fixtures/battle5/b2w2-plain.nds");
    const B2W2_BLZ: &[u8] = include_bytes!("../../tests/fixtures/battle5/b2w2-blz.nds");
    const BW_PLAIN: &[u8] = include_bytes!("../../tests/fixtures/battle5/bw-plain.nds");

    #[test]
    fn locates_the_battle_code_of_a_synthetic_rom() {
        let out = fixture(B2W2_PLAIN);
        assert_eq!(out["at"], Value::from(0x0219_9900u32));
        assert_eq!(
            out["addr"],
            Value::from(0x0219_990cu32),
            "at + the flag offset 12"
        );
        assert_eq!(out["overlay"], Value::from(167u32));
        assert_eq!(out["family"], Value::from("b2w2"));
    }

    #[test]
    fn reads_a_packed_overlay() {
        assert_eq!(
            fixture(B2W2_BLZ),
            fixture(B2W2_PLAIN),
            "the BLZ path finds the same place"
        );
    }

    #[test]
    fn takes_the_family_from_the_game_code() {
        assert_eq!(fixture(BW_PLAIN)["family"], Value::from("bw"));
        assert_eq!(
            fixture(BW_PLAIN)["addr"],
            Value::from(0x021b_6110u32),
            "flag offset 0"
        );
        // Boundless Black 2's own code, read as its base game (hackprofiles.mjs `baseCodeOf`).
        let hack = fixture(include_bytes!("../../tests/fixtures/battle5/boundless-code.nds"));
        assert_eq!(hack["family"], Value::from("b2w2"));
        assert_eq!(
            fixture(include_bytes!("../../tests/fixtures/battle5/other-game.nds")),
            Value::Null
        );
    }

    #[test]
    fn no_answer_is_none() {
        for (name, bytes) in [
            ("tiny.nds", &include_bytes!("../../tests/fixtures/battle5/tiny.nds")[..]),
            (
                "no-answer.nds",
                &include_bytes!("../../tests/fixtures/battle5/no-answer.nds")[..],
            ),
            (
                "two-places.nds",
                &include_bytes!("../../tests/fixtures/battle5/two-places.nds")[..],
            ),
            (
                "out-of-ram.nds",
                &include_bytes!("../../tests/fixtures/battle5/out-of-ram.nds")[..],
            ),
            (
                "bad-header.nds",
                &include_bytes!("../../tests/fixtures/battle5/bad-header.nds")[..],
            ),
            ("empty", &[][..]),
        ] {
            assert_eq!(gen5_battle_code(bytes), None, "{name} has no single answer");
        }
    }

    #[test]
    fn a_packed_overlay_that_does_not_decompress_is_skipped() {
        let out = fixture(include_bytes!("../../tests/fixtures/battle5/bad-blz.nds"));
        assert_eq!(
            out["overlay"],
            Value::from(167u32),
            "the plain overlay's code"
        );
    }

    #[test]
    fn a_hex_rom_reads_the_same_as_its_bytes() {
        let hex: String = B2W2_PLAIN.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(battle_code5(hex).expect("read"), Some(fixture(B2W2_PLAIN)));
        assert_eq!(battle_code5(String::new()).expect("read"), None);
    }

    // ------------------------------------------------ a real ROM

    /// The live check over the real ROM (never committed):
    ///
    /// ```text
    /// RYU_ROM="$HOME/.config/SoulLink Studio/runs/ae4dcefd/ImKaleb - Boundless Black 2.nds" \
    ///   cargo test -- --ignored --nocapture
    /// ```
    ///
    /// Boundless Black 2 keeps Black 2's battle overlay 167 at `0x021998C0`; its battle code is the retail
    /// bytes, so the flag word is at `0x02199900 + 12 = 0x021B5138` (addresses.json B2 `inBattle`).
    #[test]
    #[ignore = "needs the Boundless Black 2 ROM in RYU_ROM (see the doc comment)"]
    fn live_boundless_rom_has_the_retail_battle_code() {
        let path = std::env::var("RYU_ROM").expect("RYU_ROM=<the Boundless .nds>");
        let rom = std::fs::read(&path).expect("the ROM is not readable");
        let out = gen5_battle_code(&rom).unwrap_or_else(|| panic!("{path}: no battle code"));
        eprintln!("{path}: {out}");
        assert_eq!(out["at"], Value::from(0x0219_98c0u32 + 0x1b86cu32));
        assert_eq!(
            out["addr"],
            Value::from(0x021b_5138u32),
            "retail B2's battle flag word"
        );
        assert_eq!(out["overlay"], Value::from(167u32));
        assert_eq!(out["family"], Value::from("b2w2"));
    }
}
