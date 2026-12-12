//! Whether the running Gen 5 game is in a battle.
//!
//! Black/White and Black 2/White 2 load their battle overlay (overlay 93, 167) over the field's code for
//! each battle, so the bytes of the battle code stand at the overlay's RAM address while a battle runs and
//! the field's code is back when it ends (souldew `shared/live/battle5.mjs`, `codeFlag`). Where that code
//! is in this ROM comes from the ROM's own ARM9 overlay table – the gated `battle5-rs` port finds it, which
//! is how a hack with its own game code and shifted overlays (Boundless Black 2: `IMWE`, overlay 167
//! unchanged at `0x021998C0`, flag word `0x021B5138`) answers correctly where the English addresses.json
//! address alone would not.
//!
//! [`in_battle`] is the stateless half of souldew's `codeFlag`: the battle code matches – a battle; any
//! other bytes – none. `codeFlag` adds a few reads of hysteresis (a screen that loads over the code, a read
//! in the middle of a swap) on top of the same comparison; that memory belongs to whoever polls, so it is
//! not kept here.

use serde_json::Value;

/// Base of DS main RAM: the slice handed to [`in_battle`] starts here.
pub const DS_RAM_START: u32 = 0x0200_0000;
/// Exclusive end of DS main RAM.
pub const DS_RAM_END: u32 = 0x0240_0000;

/// Where this ROM's battle code stands, and therefore where the game's own battle flag word is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BattleFlag {
    /// The flag word's address: `at` + the code's own offset (0 for Black/White, 12 for Black 2/White 2).
    pub addr: u32,
    /// The RAM address of the battle code's own bytes while a battle runs.
    pub at: u32,
    /// Those bytes, as this ROM has them.
    pub bytes: Vec<u8>,
    /// The overlay that carries the battle code (93 or 167).
    pub overlay: u32,
    /// `"bw"` or `"b2w2"`.
    pub family: String,
}

impl BattleFlag {
    /// Locate the battle flag from the ROM's own bytes. `None` for another game, or where its overlays
    /// give no single answer.
    pub fn from_rom(rom: &[u8]) -> Option<Self> {
        let found = battle5_rs::port::gen5_battle_code(rom)?;
        Self::from_json(&found)
    }

    /// One `battle5_rs` answer (`{ addr, at, bytes, overlay, family }`) as plain fields. A number the
    /// answer cannot hold, or a byte list that is not bytes, is no flag.
    fn from_json(v: &Value) -> Option<Self> {
        let at = v["at"].as_f64().filter(|n| n.fract() == 0.0)? as u32;
        let addr = v["addr"].as_f64().filter(|n| n.fract() == 0.0)? as u32;
        let bytes: Vec<u8> = v["bytes"]
            .as_array()?
            .iter()
            .map(|b| b.as_f64().filter(|n| (0.0..=255.0).contains(n)).map(|n| n as u8))
            .collect::<Option<Vec<u8>>>()?;
        if bytes.is_empty() {
            return None;
        }
        Some(Self {
            addr,
            at,
            bytes,
            overlay: v["overlay"].as_f64()? as u32,
            family: v["family"].as_str()?.to_string(),
        })
    }
}

/// Is the game in a battle? `Some(true)` when the battle code stands at its address in this RAM read,
/// `Some(false)` when other bytes do, and `None` when the window does not reach it.
pub fn in_battle(ram: &[u8], flag: &BattleFlag) -> Option<bool> {
    let start = flag.at.checked_sub(DS_RAM_START)? as usize;
    let end = start.checked_add(flag.bytes.len())?;
    let here = ram.get(start..end)?;
    Some(here == flag.bytes.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The synthetic ROMs `rust/battle5-rs/gen/fixtures.mjs` builds (the same ones its recording uses).
    const B2W2: &[u8] = include_bytes!("../../battle5-rs/gen/fixtures/b2w2-plain.nds");
    const BW: &[u8] = include_bytes!("../../battle5-rs/gen/fixtures/bw-plain.nds");
    const OTHER_GAME: &[u8] = include_bytes!("../../battle5-rs/gen/fixtures/other-game.nds");

    /// Main RAM with `bytes` standing at `at`.
    fn ram_with(at: u32, bytes: &[u8]) -> Vec<u8> {
        let mut ram = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        let start = (at - DS_RAM_START) as usize;
        ram[start..start + bytes.len()].copy_from_slice(bytes);
        ram
    }

    #[test]
    fn the_flag_comes_from_the_roms_own_overlays() {
        let flag = BattleFlag::from_rom(B2W2).expect("a Black 2 battle code");
        assert_eq!(flag.at, 0x0219_9900);
        assert_eq!(flag.addr, 0x0219_990c);
        assert_eq!((flag.overlay, flag.family.as_str()), (167, "b2w2"));
        assert_eq!(flag.bytes.len(), 20);
        let bw = BattleFlag::from_rom(BW).expect("a Black/White battle code");
        assert_eq!(bw.addr, bw.at, "Black/White's flag is the code's first byte");
        assert_eq!(BattleFlag::from_rom(OTHER_GAME), None);
    }

    #[test]
    fn the_battle_code_at_its_address_is_a_battle() {
        let flag = BattleFlag::from_rom(B2W2).unwrap();
        assert_eq!(in_battle(&ram_with(flag.at, &flag.bytes), &flag), Some(true));
    }

    #[test]
    fn other_bytes_there_are_no_battle() {
        let flag = BattleFlag::from_rom(B2W2).unwrap();
        // The field's code around it: same address, one byte different.
        let mut other = flag.bytes.clone();
        // The flag word's two bytes are 0x2100 in a battle (0x2101 too, in a transition); 0x2800 is the
        // overworld value (addresses.json `inBattle`), so these two bytes there are no battle.
        other[12] = 0x00;
        other[13] = 0x28;
        assert_eq!(in_battle(&ram_with(flag.at, &other), &flag), Some(false));
        // A short window, and a flag outside main RAM: nothing can be said about them.
        assert_eq!(in_battle(&[0u8; 16], &flag), None);
        let outside = BattleFlag {
            at: 0x0100_0000,
            ..flag.clone()
        };
        assert_eq!(in_battle(&ram_with(flag.at, &flag.bytes), &outside), None);
    }

    // ------------------------------------------------ a real dump

    /// The live check over a frontend dump (never committed):
    ///
    /// ```text
    /// RYU_RAM_DUMP=/tmp/ryu-t12-XXXX/dump.bin \
    ///   RYU_ROM="$HOME/.config/SoulLink Studio/runs/ae4dcefd/ImKaleb - Boundless Black 2.nds" \
    ///   cargo test -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "needs a real RAM dump in RYU_RAM_DUMP and the ROM in RYU_ROM (see the doc comment)"]
    fn live_dump_says_whether_a_battle_runs() {
        let dump = std::env::var("RYU_RAM_DUMP").expect("RYU_RAM_DUMP=<a --dump-ram file>");
        let rom_path = std::env::var("RYU_ROM").expect("RYU_ROM=<the Boundless .nds>");
        let rom = std::fs::read(&rom_path).expect("the ROM is not readable");
        let ram = std::fs::read(&dump).expect("the dump is not readable");
        let flag = BattleFlag::from_rom(&rom).expect("no battle code in the ROM");
        let at = flag.at as usize - DS_RAM_START as usize;
        let word = u16::from_le_bytes([ram[at + 12], ram[at + 13]]);
        let now = in_battle(&ram, &flag);
        eprintln!("{dump}: at 0x{:08x} word 0x{word:04x} in battle {now:?}", flag.at);
        assert!(now.is_some(), "{dump}: the dump does not reach the battle code");
    }
}
