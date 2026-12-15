//! The in-game trade contract (odd task L13): constants shared by the ROM patcher and the app.
//!
//! The patched ROM replaces unused global script 10250 (file 1250 of `a/0/5/6`) with a script that
//! asks the game's party screen for a slot, waits for the driver to set a local variable, and then
//! runs the game's own in-game trade for offer record 24. The constants here are shared with the
//! driver so both sides agree on the script id and the local variables.

/// The ROM file-system path of the global scripts archive (the games' `/a/0/5/6`).
pub const GLOBAL_SCRIPTS_PATH: &str = "a/0/5/6";

/// The ROM file-system path of the in-game trade offer records (`/a/1/6/3`).
pub const TRADE_OFFERS_PATH: &str = "a/1/6/3";

/// Global script id the patched ROM replaces (range 10250..10259 -> file 1250).
pub const TRADE_SCRIPT_ID: u16 = 10250;

/// The subfile index of [`TRADE_SCRIPT_ID`] in [`GLOBAL_SCRIPTS_PATH`].
pub const TRADE_SCRIPT_FILE_INDEX: usize = 1250;

/// Trade offer record index passed to `FieldTradeStart`.
pub const TRADE_OFFER_INDEX: u16 = 24;

/// Local variable `CallPokemonSelect` writes the pick result to (0 = cancelled, nonzero = picked).
pub const VAR_PICKED: u16 = 0x8010;

/// Local variable `CallPokemonSelect` writes the 0-based party slot to.
pub const VAR_SLOT: u16 = 0x8020;

/// Local variable the driver writes to advance the waiting script.
pub const VAR_GO: u16 = 0x8021;

/// [`VAR_GO`] value: run the trade with the chosen party slot.
pub const VAR_GO_TRADE: u16 = 1;

/// [`VAR_GO`] value: end the script without trading.
pub const VAR_GO_CANCEL: u16 = 2;

/// Active `ScriptWork` is found in main RAM by this magic u32 (spike 1/2).
pub const SCRIPT_WORK_MAGIC: u32 = 0x0003_643F;

/// Offset of `localWork` (local variable `0x8000`) inside `ScriptWork`.
pub const SCRIPT_WORK_LOCAL_VARS: u32 = 0x7C;

/// The first local variable id stored at [`SCRIPT_WORK_LOCAL_VARS`].
pub const LOCAL_VAR_BASE: u16 = 0x8000;

/// The address of local variable `id` inside the `ScriptWork` whose base address is `script_work`.
pub fn local_var_address(script_work: u32, id: u16) -> Option<u32> {
    let offset = u32::from(id.checked_sub(LOCAL_VAR_BASE)?).checked_mul(2)?;
    script_work
        .checked_add(SCRIPT_WORK_LOCAL_VARS)?
        .checked_add(offset)
}

// ---------------------------------------------------------------- trade script bytes

/// The script command opcodes the trade script uses (fuddlesworth/pokebw2 field commands).
const CMD_CALL_POKEMON_SELECT: u16 = 0x0107;
const CMD_WORK_CMP_CONST: u16 = 0x0019;
const CMD_JUMP_IF: u16 = 0x001F;
const CMD_SLEEP: u16 = 0x0003;
const CMD_JUMP: u16 = 0x001E;
const CMD_FIELD_TRADE_START: u16 = 0x01B4;
const CMD_HALT: u16 = 0x0002;

/// The comparison code `VMJumpIf` takes for equality.
const CMP_EQ: u8 = 1;
/// `CallPokemonSelect` first and last argument (the party screen has no side selection).
const CALL_SELECT_NONE: u16 = 0;
/// Frames the waiting loop sleeps between checks of [`VAR_GO`].
const WAIT_SLEEP_FRAMES: u16 = 15;
/// The 0 marker `WorkCmpConst` compares [`VAR_PICKED`] against.
const PICKED_CANCELLED: u16 = 0;
/// The script file's offset table terminator.
const SCRIPT_OFFSET_TABLE_END: u16 = 0xFD13;
/// Bytes before the code: one 4-byte relative offset entry and the 2-byte table terminator.
const SCRIPT_CODE_OFFSET: u32 = 6;
/// The single offset entry is relative to its entry end: `code offset - (entry offset + 4)`.
const SCRIPT_OFFSET_ENTRY: u32 = SCRIPT_CODE_OFFSET - 4;

#[derive(Clone, Copy)]
enum Target {
    Loop,
    Trade,
    End,
}

/// Builds the trade script bytecode, patching relative jump operands once targets are bound.
struct ScriptBuilder {
    code: Vec<u8>,
    loop_at: Option<usize>,
    trade_at: Option<usize>,
    end_at: Option<usize>,
    fixups: Vec<(usize, Target)>,
}

impl ScriptBuilder {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            loop_at: None,
            trade_at: None,
            end_at: None,
            fixups: Vec::new(),
        }
    }

    fn op(&mut self, opcode: u16) {
        self.code.extend_from_slice(&opcode.to_le_bytes());
    }

    fn u16_arg(&mut self, value: u16) {
        self.code.extend_from_slice(&value.to_le_bytes());
    }

    fn call_pokemon_select(&mut self, a0: u16, a1: u16, a2: u16, a3: u16) {
        self.op(CMD_CALL_POKEMON_SELECT);
        for value in [a0, a1, a2, a3] {
            self.u16_arg(value);
        }
    }

    fn work_cmp_const(&mut self, var: u16, value: u16) {
        self.op(CMD_WORK_CMP_CONST);
        self.u16_arg(var);
        self.u16_arg(value);
    }

    fn jump_if_eq(&mut self, target: Target) {
        self.op(CMD_JUMP_IF);
        self.code.push(CMP_EQ);
        self.relative_jump(target);
    }

    fn jump(&mut self, target: Target) {
        self.op(CMD_JUMP);
        self.relative_jump(target);
    }

    fn relative_jump(&mut self, target: Target) {
        let at = self.code.len();
        self.code.extend_from_slice(&0i32.to_le_bytes());
        self.fixups.push((at, target));
    }

    fn bind(&mut self, target: Target) {
        let at = self.code.len();
        match target {
            Target::Loop => self.loop_at = Some(at),
            Target::Trade => self.trade_at = Some(at),
            Target::End => self.end_at = Some(at),
        }
    }

    fn sleep(&mut self, frames: u16) {
        self.op(CMD_SLEEP);
        self.u16_arg(frames);
    }

    fn field_trade_start(&mut self, offer_index: u16, party_slot_var: u16) {
        self.op(CMD_FIELD_TRADE_START);
        self.u16_arg(offer_index);
        self.u16_arg(party_slot_var);
    }

    fn halt(&mut self) {
        self.op(CMD_HALT);
    }

    fn finish(mut self) -> Vec<u8> {
        for &(at, target) in &self.fixups {
            let position = match target {
                Target::Loop => self.loop_at,
                Target::Trade => self.trade_at,
                Target::End => self.end_at,
            }
            .expect("every bound target is resolved");
            let relative = position as i32 - (at + 4) as i32;
            self.code[at..at + 4].copy_from_slice(&relative.to_le_bytes());
        }
        let mut out = Vec::with_capacity(SCRIPT_CODE_OFFSET as usize + self.code.len());
        out.extend_from_slice(&SCRIPT_OFFSET_ENTRY.to_le_bytes());
        out.extend_from_slice(&SCRIPT_OFFSET_TABLE_END.to_le_bytes());
        out.extend_from_slice(&self.code);
        out
    }
}

/// The bytes of the script file 1250 the patcher places (odd task L13).
///
/// `CallPokemonSelect(0, VAR_PICKED, VAR_SLOT, 0)`; if `VAR_PICKED == 0` end; loop
/// `{ Sleep 15; VAR_GO == 1 -> FieldTradeStart(24, VAR_SLOT) then end; VAR_GO == 2 -> end }`.
pub(crate) fn trade_script_file() -> Vec<u8> {
    let mut script = ScriptBuilder::new();
    script.call_pokemon_select(CALL_SELECT_NONE, VAR_PICKED, VAR_SLOT, CALL_SELECT_NONE);
    script.work_cmp_const(VAR_PICKED, PICKED_CANCELLED);
    script.jump_if_eq(Target::End);
    script.bind(Target::Loop);
    script.sleep(WAIT_SLEEP_FRAMES);
    script.work_cmp_const(VAR_GO, VAR_GO_TRADE);
    script.jump_if_eq(Target::Trade);
    script.work_cmp_const(VAR_GO, VAR_GO_CANCEL);
    script.jump_if_eq(Target::End);
    script.jump(Target::Loop);
    script.bind(Target::Trade);
    script.field_trade_start(TRADE_OFFER_INDEX, VAR_SLOT);
    script.bind(Target::End);
    script.halt();
    script.finish()
}

/// The unused script 10250 the patcher replaces, exactly as the ROM holds it before the patch.
pub(crate) const UNUSED_SCRIPT_10250: [u8; 16] = [
    0x02, 0x00, 0x00, 0x00, 0x13, 0xfd, 0x2e, 0x00, 0x30, 0x00, 0x2f, 0x00, 0x02, 0x00, 0x00,
    0x00,
];

/// Length in bytes of one in-game trade offer record (`FieldTradeOfferData`).
pub const TRADE_OFFER_RECORD_LEN: usize = 0x6C;

/// Number of little-endian u32 words in one trade offer record.
pub const TRADE_OFFER_WORDS: usize = 27;

/// One in-game trade offer record from the ROM's `a/1/6/3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeOffer {
    /// The record's own offer index (`u32` word 0).
    pub index: u32,
    /// The species the trade gives (`u32` word 1).
    pub species: u32,
    /// The species' form (`u32` word 2).
    pub form: u32,
    /// The received Pokémon's level (`u32` word 3).
    pub level: u32,
    /// The six fixed IVs (`u32` words 4..10).
    pub ivs: [u32; 6],
    /// The ability slot (`u32` word 10).
    pub ability_slot: u32,
    /// The nature (`u32` word 11).
    pub nature: u32,
    /// The sex (`u32` word 12).
    pub sex: u32,
    /// The trainer ID word (`u32` word 13).
    pub tid: u32,
    /// The low 16 bits of [`Self::tid`], used to recognize the received Pokémon's OT TID.
    pub tid_low16: u16,
    /// The held item (`u32` word 19).
    pub held_item: u32,
    /// The trainer's gender (`u32` word 20).
    pub trainer_gender: u32,
    /// The region (`u32` word 22).
    pub region: u32,
    /// The species the trade asks for (`u32` word 23).
    pub wanted_species: u32,
    /// The sex the trade asks for (`u32` word 24).
    pub wanted_sex: u32,
    /// The received Pokémon's nickname message id (`u32` word 25).
    pub nickname_message: u32,
    /// The trainer's message id (`u32` word 26).
    pub trainer_message: u32,
    /// Every word of the record in its ROM order.
    pub raw: [u32; TRADE_OFFER_WORDS],
}

/// Reads offer record `index` from the ROM's `a/1/6/3`.
pub fn trade_offer(rom: &[u8], index: usize) -> Result<TradeOffer, String> {
    let archive = crate::names::nds_file(rom, TRADE_OFFERS_PATH)?
        .ok_or_else(|| format!("no {TRADE_OFFERS_PATH} (trade offers archive) in the ROM"))?;
    trade_offer_in(archive, index)
}

/// Reads offer record `index` straight from the ROM file at `path`, reading only the header, the
/// file system tables and `a/1/6/3` (a Gen 5 ROM is 512 MB).
pub fn trade_offer_from_file(path: &std::path::Path, index: usize) -> Result<TradeOffer, String> {
    let archive = crate::names::nds_file_from_path(path, TRADE_OFFERS_PATH)?;
    trade_offer_in(&archive, index)
}

/// Reads offer record `index` out of the `a/1/6/3` NARC archive.
fn trade_offer_in(archive: &[u8], index: usize) -> Result<TradeOffer, String> {
    let files = crate::names::narc_files(archive)?;
    let record = files.get(index).ok_or_else(|| {
        format!(
            "trade offer record {index} is not in {TRADE_OFFERS_PATH}: the archive holds {} records",
            files.len()
        )
    })?;
    if record.len() != TRADE_OFFER_RECORD_LEN {
        return Err(format!(
            "trade offer record {index} in {TRADE_OFFERS_PATH} is 0x{:X} bytes, expected 0x{TRADE_OFFER_RECORD_LEN:X}",
            record.len()
        ));
    }
    let mut raw = [0u32; TRADE_OFFER_WORDS];
    for (word, chunk) in raw.iter_mut().zip(record.as_chunks::<4>().0) {
        *word = u32::from_le_bytes(*chunk);
    }
    Ok(TradeOffer {
        index: raw[0],
        species: raw[1],
        form: raw[2],
        level: raw[3],
        ivs: [raw[4], raw[5], raw[6], raw[7], raw[8], raw[9]],
        ability_slot: raw[10],
        nature: raw[11],
        sex: raw[12],
        tid: raw[13],
        tid_low16: raw[13] as u16,
        held_item: raw[19],
        trainer_gender: raw[20],
        region: raw[22],
        wanted_species: raw[23],
        wanted_sex: raw[24],
        nickname_message: raw[25],
        trainer_message: raw[26],
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .map(|b| match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                other => panic!("not hex: {}", other as char),
            })
            .collect();
        assert_eq!(digits.len() % 2, 0, "hex string has an even number of digits");
        digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect()
    }

    /// The script file bytes spike 2 ran and observed (`odd/spikes/link-spike.md`, "Spike 2").
    const SPIKE_TRADE_SCRIPT: &str = "0200000013fd\
        0701 0000 1080 2080 0000\
        1900 1080 0000\
        1f 00 01 2a000000\
        0300 0f00\
        1900 2180 0100\
        1f 00 01 13000000\
        1900 2180 0200\
        1f 00 01 0c000000\
        1e00 dcffffff\
        b401 1800 2080\
        0200";

    #[test]
    fn the_trade_constants_match_the_contract() {
        assert_eq!(TRADE_SCRIPT_ID, 10250);
        assert_eq!(TRADE_SCRIPT_FILE_INDEX, 1250);
        assert_eq!(TRADE_OFFER_INDEX, 24);
        assert_eq!(VAR_PICKED, 0x8010);
        assert_eq!(VAR_SLOT, 0x8020);
        assert_eq!(VAR_GO, 0x8021);
        assert_eq!(VAR_GO_TRADE, 1);
        assert_eq!(VAR_GO_CANCEL, 2);
        assert_eq!(UNUSED_SCRIPT_10250.to_vec(), hex("0200000013fd2e0030002f0002000000"));
    }

    #[test]
    fn local_var_address_matches_the_spike_script_work_layout() {
        // Spike 1/2: ScriptWork at 0x0228CB4C, 0x8010 at 0x0228CBE8, 0x8020 at 0x0228CC08 and
        // 0x8021 at 0x0228CC0A.
        let base = 0x0228_CB4C;
        assert_eq!(local_var_address(base, VAR_PICKED), Some(0x0228_CBE8));
        assert_eq!(local_var_address(base, VAR_SLOT), Some(0x0228_CC08));
        assert_eq!(local_var_address(base, VAR_GO), Some(0x0228_CC0A));
        assert_eq!(local_var_address(base, 0x7fff), None);
    }

    #[test]
    fn the_trade_script_file_is_exactly_the_bytes_the_spike_ran() {
        let script = trade_script_file();
        assert_eq!(script, hex(SPIKE_TRADE_SCRIPT));
        assert_eq!(script.len(), 73);
        // One relative offset entry, the 0xFD13 end marker, then the code at 0 + 4 + 2.
        assert_eq!(&script[0..4], &2u32.to_le_bytes());
        assert_eq!(&script[4..6], &0xFD13u16.to_le_bytes());
        let target = 4 + i32::from_le_bytes(script[0..4].try_into().unwrap());
        assert_eq!(target, 6);
    }

    #[test]
    fn the_script_header_and_jumps_stay_inside_the_file() {
        let script = trade_script_file();
        assert!(script.len() > 6);
        // The offset table ends with 0xFD13 and points to the first byte of code.
        assert_eq!(&script[4..6], &0xFD13u16.to_le_bytes());
        let entry = i32::from_le_bytes(script[0..4].try_into().unwrap());
        let code = 4 + entry;
        assert!(code >= 6 && code < script.len() as i32);
        // Every VM jump operand is relative to the end of its instruction and lands in the file.
        for (at, relative) in [(25usize, 0x2a), (42, 0x13), (55, 0x0c), (61, -0x24)] {
            let delta = i32::from_le_bytes(script[at..at + 4].try_into().unwrap());
            assert_eq!(delta, relative, "jump at {at}");
            let target = (at + 4) as i32 + delta;
            assert!(target >= code && target < script.len() as i32, "jump at {at}");
        }
    }

    // ---------------------------------------------------------------- trade offer records

    fn narc(files: &[&[u8]]) -> Vec<u8> {
        let btaf_size = 12 + files.len() * 8;
        let data_len: usize = files.iter().map(|f| f.len()).sum();
        let mut out = vec![0u8; 0x10];
        out[0..4].copy_from_slice(b"NARC");
        out[4..6].copy_from_slice(&0xfffeu16.to_le_bytes());
        out[6..8].copy_from_slice(&0x0100u16.to_le_bytes());
        out[0x0c..0x0e].copy_from_slice(&0x10u16.to_le_bytes());
        out[0x0e..0x10].copy_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(b"BTAF");
        out.extend_from_slice(&(btaf_size as u32).to_le_bytes());
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        let mut at = 0usize;
        for file in files {
            out.extend_from_slice(&(at as u32).to_le_bytes());
            at += file.len();
            out.extend_from_slice(&(at as u32).to_le_bytes());
        }
        out.extend_from_slice(b"GMIF");
        out.extend_from_slice(&((8 + data_len) as u32).to_le_bytes());
        for file in files {
            out.extend_from_slice(file);
        }
        let total = out.len();
        out[8..12].copy_from_slice(&(total as u32).to_le_bytes());
        out
    }

    fn record_words(index: u32) -> [u32; TRADE_OFFER_WORDS] {
        let base = 100 * (index + 1);
        let mut words = [0u32; TRADE_OFFER_WORDS];
        words[0] = index;
        words[1] = 500 + index;
        words[2] = 7;
        words[3] = 20;
        words[4..10].copy_from_slice(&[11, 12, 13, 14, 15, 16]);
        words[10] = 2;
        words[11] = 3;
        words[12] = 4;
        words[13] = base + 13;
        words[14..19].copy_from_slice(&[base + 14, base + 15, base + 16, base + 17, base + 18]);
        words[19] = 293;
        words[20] = 9;
        words[21] = 10;
        words[22] = 11;
        words[23] = 546;
        words[24] = 12;
        words[25] = 48;
        words[26] = 49;
        words
    }

    fn record_bytes(index: u32) -> Vec<u8> {
        record_words(index)
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    /// A synthetic ROM whose FNT path `a/1/6/3` is a NARC of `files`.
    fn trade_rom(records: &[Vec<u8>]) -> Vec<u8> {
        let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
        let archive = narc(&refs);
        // FNT: root, a, a/1, a/1/6; dir 6 holds file "3" (id 0).
        let mut fnt = vec![0u8; 32];
        fnt.extend_from_slice(&[0x81, b'a', 1, 0, 0]); // root -> a (1)
        fnt.extend_from_slice(&[0x81, b'1', 2, 0, 0]); // a -> 1 (2)
        fnt.extend_from_slice(&[0x81, b'6', 3, 0, 0]); // a/1 -> 6 (3)
        fnt.extend_from_slice(&[0x01, b'3', 0]); // a/1/6: file "3" (id 0)
        let fnt_size = fnt.len();
        for (slot, at) in [(0usize, 32usize), (1, 37), (2, 42), (3, 47)] {
            fnt[slot * 8..slot * 8 + 4].copy_from_slice(&(at as u32).to_le_bytes());
        }
        let fnt_at = 0x4000usize;
        let fat_at = fnt_at + fnt_size;
        let archive_at = 0x5000usize;
        let archive_end = archive_at + archive.len();
        let image_len = archive_end + 0x200;
        let mut out = vec![0u8; image_len];
        out[0x40..0x44].copy_from_slice(&(fnt_at as u32).to_le_bytes());
        out[0x44..0x48].copy_from_slice(&(fnt_size as u32).to_le_bytes());
        out[0x48..0x4c].copy_from_slice(&(fat_at as u32).to_le_bytes());
        out[0x4c..0x50].copy_from_slice(&8u32.to_le_bytes());
        out[fnt_at..fnt_at + fnt_size].copy_from_slice(&fnt);
        out[fat_at..fat_at + 4].copy_from_slice(&(archive_at as u32).to_le_bytes());
        out[fat_at + 4..fat_at + 8].copy_from_slice(&(archive_end as u32).to_le_bytes());
        out[archive_at..archive_end].copy_from_slice(&archive);
        out
    }

    #[test]
    fn trade_offer_reads_every_field_of_record_24() {
        let records: Vec<Vec<u8>> = (0..26).map(record_bytes).collect();
        let rom = trade_rom(&records);
        let offer = trade_offer(&rom, 24).expect("offer 24");
        let words = record_words(24);
        assert_eq!(offer.raw, words);
        assert_eq!(offer.index, 24);
        assert_eq!(offer.species, 500 + 24);
        assert_eq!(offer.form, 7);
        assert_eq!(offer.level, 20);
        assert_eq!(offer.ivs, [11, 12, 13, 14, 15, 16]);
        assert_eq!(offer.ability_slot, 2);
        assert_eq!(offer.nature, 3);
        assert_eq!(offer.sex, 4);
        assert_eq!(offer.tid, 100 * 25 + 13);
        assert_eq!(offer.tid_low16, (100 * 25 + 13) as u16);
        assert_eq!(offer.held_item, 293);
        assert_eq!(offer.trainer_gender, 9);
        assert_eq!(offer.region, 11);
        assert_eq!(offer.wanted_species, 546);
        assert_eq!(offer.wanted_sex, 12);
        assert_eq!(offer.nickname_message, 48);
        assert_eq!(offer.trainer_message, 49);
    }

    #[test]
    fn trade_offer_reads_a_later_record_and_rejects_missing_or_short_ones() {
        let records: Vec<Vec<u8>> = (0..26).map(record_bytes).collect();
        let rom = trade_rom(&records);
        assert_eq!(trade_offer(&rom, 25).expect("offer 25").index, 25);
        let err = trade_offer(&rom, 26).expect_err("no record 26");
        assert!(err.contains("26") && err.contains("trade"), "clear error, got: {err}");
        let mut short = records.clone();
        short[24].truncate(0x60);
        let rom = trade_rom(&short);
        let err = trade_offer(&rom, 24).expect_err("short record");
        assert!(err.contains("24") && err.contains("0x6C"), "clear error, got: {err}");
        let err = trade_offer(&trade_rom(&[]), 0).expect_err("no archive records");
        assert!(err.contains("a/1/6/3"), "names the archive, got: {err}");
        let empty = vec![0u8; 0x4000];
        let err = trade_offer(&empty, 0).expect_err("no file system");
        assert!(!err.is_empty());
    }

    #[test]
    #[ignore = "reads the ROM named by RYU_ROM (512 MB, read only)"]
    fn the_real_rom_trade_offer_24_is_the_petilil_trade() {
        let path = std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read");
        let rom = std::fs::read(&path).expect("the ROM");
        let offer = trade_offer(&rom, usize::from(TRADE_OFFER_INDEX)).expect("offer 24");
        let from_file =
            trade_offer_from_file(std::path::Path::new(&path), usize::from(TRADE_OFFER_INDEX))
                .expect("offer 24 from the file");
        assert_eq!(from_file, offer, "the file reader reads the same record");
        assert_eq!(offer.index, 24);
        assert_eq!(offer.species, 548, "Petilil");
        assert_eq!(offer.tid, 65217);
        assert_eq!(offer.tid_low16, 0xFEC1);
        assert_eq!(offer.level, 20);
        assert_eq!(offer.ivs, [20, 20, 20, 20, 31, 20]);
        assert_eq!(offer.ability_slot, 1);
        assert_eq!(offer.nature, 10);
        assert_eq!(offer.sex, 1);
        assert_eq!(offer.held_item, 293);
        assert_eq!(offer.trainer_gender, 1);
        assert_eq!(offer.region, 2);
        assert_eq!(offer.wanted_species, 546, "Cottonee");
        assert_eq!(offer.wanted_sex, 2);
        assert_eq!(offer.nickname_message, 48);
        assert_eq!(offer.trainer_message, 49);
        let mirror = trade_offer(&rom, 25).expect("offer 25");
        assert_eq!(mirror.species, 546);
        assert_eq!(mirror.wanted_species, 548);
    }
}
