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

/// The ROM file-system path of the script message archive (`/a/0/0/3`).
pub const SCRIPT_TEXT_PATH: &str = "a/0/0/3";

/// The subfile index of `SCRIPT_TEXT_GLOBAL_COMMON` in [`SCRIPT_TEXT_PATH`].
pub const SCRIPT_TEXT_FILE_INDEX: usize = 208;

/// The texts the link menu appends to [`SCRIPT_TEXT_PATH`] file
/// [`SCRIPT_TEXT_FILE_INDEX`], in message-id order: the trade entry, the battle entry and the
/// waiting message.
pub const LINK_TEXTS: [&str; 3] = ["Intercambiar", "Combatir", "Esperando a tu amigo..."];

/// Index in [`LINK_TEXTS`] of the trade menu text (`Intercambiar`).
pub const LINK_TEXT_TRADE: usize = 0;

/// Index in [`LINK_TEXTS`] of the battle menu text (`Combatir`).
pub const LINK_TEXT_BATTLE: usize = 1;

/// Index in [`LINK_TEXTS`] of the battle waiting text (`Esperando a tu amigo...`).
pub const LINK_TEXT_WAIT: usize = 2;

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

/// Local variable the link menu writes the chosen entry's value to (`0xFFFE` on B cancel).
pub const VAR_CHOICE: u16 = 0x8022;

/// Local variable `SaveDataWrite` writes its result to (`1` = saved, `0` = failed). Scratch in
/// our script context (the live spike ran the save sequence with this var; nothing else uses it).
pub const VAR_SAVE_RESULT: u16 = 0x8029;

/// Message id in bank 208 for `Guardando... No apagues la consola.` (the bank's save text; the
/// link texts are appended with later ids, so this id stays valid).
pub const SAVE_MESSAGE_SAVING: u16 = 4;

/// [`VAR_CHOICE`] value: `Intercambiar` (run the trade body).
pub const CHOICE_TRADE: u16 = 1;

/// [`VAR_CHOICE`] value: `Combatir` (show the waiting text and wait for [`VAR_GO`]).
pub const CHOICE_BATTLE: u16 = 2;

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

/// The script command opcodes the link scripts use (fuddlesworth/pokebw2 field commands).
const CMD_CALL_POKEMON_SELECT: u16 = 0x0107;
const CMD_WORK_CMP_CONST: u16 = 0x0019;
const CMD_JUMP_IF: u16 = 0x001F;
const CMD_SLEEP: u16 = 0x0003;
const CMD_JUMP: u16 = 0x001E;
const CMD_FIELD_TRADE_START: u16 = 0x01B4;
const CMD_HALT: u16 = 0x0002;
const CMD_LIST_MENU_ANCHOR_TOP_LEFT: u16 = 0x00AE;
const CMD_LIST_MENU_ADD: u16 = 0x00AF;
const CMD_LIST_MENU_SHOW: u16 = 0x00B0;
const CMD_SYSTEM_MESSAGE_ASYNC: u16 = 0x0035;
const CMD_SYSTEM_MESSAGE_CLOSE: u16 = 0x0036;
const CMD_MESSAGE_SET_LOADING_SPINNER: u16 = 0x0037;
const CMD_SE_STOP: u16 = 0x00A7;
const CMD_SAVE_DATA_WRITE: u16 = 0x0137;

/// The comparison code `VMJumpIf` takes for equality.
const CMP_EQ: u8 = 1;
/// `CallPokemonSelect` first and last argument (the party screen has no side selection).
const CALL_SELECT_NONE: u16 = 0;
/// Frames the waiting loop sleeps between checks of [`VAR_GO`].
const WAIT_SLEEP_FRAMES: u16 = 15;
/// The 0 marker `WorkCmpConst` compares [`VAR_PICKED`] against, and the running [`VAR_GO`].
const WAIT_GO_RUNNING: u16 = 0;
/// The list menu's position and frame: `ListMenuAnchorTopLeft(x: u8, y: u8, cursor: u16,
/// flags: u8, resultVar: u16)` — the byte layout that ran live (pvp-spike.md, spike 5).
const MENU_X: u8 = 1;
const MENU_Y: u8 = 1;
const MENU_CURSOR: u16 = 0;
/// List menu flags: nonzero enables B cancel, which writes `0xFFFE` to the result variable.
const MENU_FLAGS_B_CANCEL: u8 = 1;
/// `ListMenuAdd` description marker: no description.
const MENU_NO_DESCRIPTION: u16 = 0xFFFF;
/// `SystemMessageAsync` position for the bottom message box.
const MESSAGE_POSITION_BOTTOM: u16 = 2;
/// `MessageSetLoadingSpinner` argument the game's own save script passes.
const LOADING_SPINNER_ON: u16 = 0;
/// Frames the game's own save script sleeps before writing (`VMSleep 1`).
const SAVE_SLEEP_FRAMES: u16 = 1;
/// The script file's offset table terminator.
const SCRIPT_OFFSET_TABLE_END: u16 = 0xFD13;
/// Bytes before the code: one 4-byte relative offset entry and the 2-byte table terminator.
const SCRIPT_CODE_OFFSET: u32 = 6;
/// The single offset entry is relative to its entry end: `code offset - (entry offset + 4)`.
const SCRIPT_OFFSET_ENTRY: u32 = SCRIPT_CODE_OFFSET - 4;

#[derive(Clone, Copy)]
enum Target {
    /// Trade wait loop.
    Loop,
    /// Trade start (`FieldTradeStart`).
    Trade,
    /// Cancel end: halt without saving (the player backed out or cancelled the trade).
    CancelEnd,
    /// Start of the L13 trade body inside the link menu script.
    TradeBody,
    /// Start of the battle wait branch.
    Battle,
    /// Battle wait loop.
    BattleLoop,
}

/// Builds the link script bytecode, patching relative jump operands once targets are bound.
struct ScriptBuilder {
    code: Vec<u8>,
    loop_at: Option<usize>,
    trade_at: Option<usize>,
    cancel_end_at: Option<usize>,
    trade_body_at: Option<usize>,
    battle_at: Option<usize>,
    battle_loop_at: Option<usize>,
    fixups: Vec<(usize, Target)>,
}

impl ScriptBuilder {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            loop_at: None,
            trade_at: None,
            cancel_end_at: None,
            trade_body_at: None,
            battle_at: None,
            battle_loop_at: None,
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
            Target::CancelEnd => self.cancel_end_at = Some(at),
            Target::TradeBody => self.trade_body_at = Some(at),
            Target::Battle => self.battle_at = Some(at),
            Target::BattleLoop => self.battle_loop_at = Some(at),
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

    fn list_menu_anchor_top_left(&mut self, x: u8, y: u8, cursor: u16, flags: u8, result_var: u16) {
        self.op(CMD_LIST_MENU_ANCHOR_TOP_LEFT);
        self.code.push(x);
        self.code.push(y);
        self.u16_arg(cursor);
        self.code.push(flags);
        self.u16_arg(result_var);
    }

    fn list_menu_add(&mut self, message: u16, description: u16, value: u16) {
        self.op(CMD_LIST_MENU_ADD);
        for arg in [message, description, value] {
            self.u16_arg(arg);
        }
    }

    fn list_menu_show(&mut self) {
        self.op(CMD_LIST_MENU_SHOW);
    }

    fn system_message_async(&mut self, message: u16, position: u16) {
        self.op(CMD_SYSTEM_MESSAGE_ASYNC);
        self.u16_arg(message);
        self.u16_arg(position);
    }

    fn system_message_close(&mut self) {
        self.op(CMD_SYSTEM_MESSAGE_CLOSE);
    }

    fn message_set_loading_spinner(&mut self, value: u16) {
        self.op(CMD_MESSAGE_SET_LOADING_SPINNER);
        self.u16_arg(value);
    }

    fn save_data_write(&mut self, result_var: u16) {
        self.op(CMD_SAVE_DATA_WRITE);
        self.u16_arg(result_var);
    }

    fn se_stop(&mut self) {
        self.op(CMD_SE_STOP);
    }

    fn halt(&mut self) {
        self.op(CMD_HALT);
    }

    /// The game's own save sequence from `System_Global_SaveGame`, verified live by the
    /// autosave spike: saving message, short sleep, loading spinner, `SaveDataWrite`, sound
    /// stop, message close. Runs after `FieldTradeStart` returns (party already updated).
    fn emit_auto_save(&mut self) {
        self.system_message_async(SAVE_MESSAGE_SAVING, MESSAGE_POSITION_BOTTOM);
        self.sleep(SAVE_SLEEP_FRAMES);
        self.message_set_loading_spinner(LOADING_SPINNER_ON);
        self.save_data_write(VAR_SAVE_RESULT);
        self.se_stop();
        self.system_message_close();
    }

    /// The L13 trade body: `CallPokemonSelect`, cancel check, wait on [`VAR_GO`], then
    /// `FieldTradeStart`, the game's own save sequence and halt. Cancelled paths jump straight
    /// to the cancel halt without saving.
    fn emit_trade_body(&mut self) {
        self.call_pokemon_select(CALL_SELECT_NONE, VAR_PICKED, VAR_SLOT, CALL_SELECT_NONE);
        self.work_cmp_const(VAR_PICKED, WAIT_GO_RUNNING);
        self.jump_if_eq(Target::CancelEnd);
        self.bind(Target::Loop);
        self.sleep(WAIT_SLEEP_FRAMES);
        self.work_cmp_const(VAR_GO, VAR_GO_TRADE);
        self.jump_if_eq(Target::Trade);
        self.work_cmp_const(VAR_GO, VAR_GO_CANCEL);
        self.jump_if_eq(Target::CancelEnd);
        self.jump(Target::Loop);
        self.bind(Target::Trade);
        self.field_trade_start(TRADE_OFFER_INDEX, VAR_SLOT);
        self.emit_auto_save();
        self.halt();
        self.bind(Target::CancelEnd);
        self.halt();
    }

    fn finish(mut self) -> Vec<u8> {
        for &(at, target) in &self.fixups {
            let position = match target {
                Target::Loop => self.loop_at,
                Target::Trade => self.trade_at,
                Target::CancelEnd => self.cancel_end_at,
                Target::TradeBody => self.trade_body_at,
                Target::Battle => self.battle_at,
                Target::BattleLoop => self.battle_loop_at,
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

/// The bytes of the L13 trade script (its own file, before the link menu; odd task L13).
///
/// `CallPokemonSelect(0, VAR_PICKED, VAR_SLOT, 0)`; if `VAR_PICKED == 0` end; loop
/// `{ Sleep 15; VAR_GO == 1 -> FieldTradeStart(24, VAR_SLOT), the game's save sequence, end;
/// VAR_GO == 2 -> end }`. The cancel end halts without saving.
#[cfg(test)]
pub(crate) fn trade_script_file() -> Vec<u8> {
    let mut script = ScriptBuilder::new();
    script.emit_trade_body();
    script.finish()
}

/// The bytes of the link menu script the patcher places at global script 10250 (odd task L27).
///
/// The list menu offers `Intercambiar` ([`CHOICE_TRADE`]) and `Combatir` ([`CHOICE_BATTLE`]) and
/// writes the choice to [`VAR_CHOICE`] (B cancel yields `0xFFFE`, which falls through to halt).
/// Choice 1 runs the L13 trade body (which ends with the game's save sequence); choice 2 shows
/// the waiting text and waits, `Sleep 15` at a time, until [`VAR_GO`] is nonzero, then closes the
/// message and halts. `text_ids` are the message ids of [`LINK_TEXTS`] in that order.
pub(crate) fn link_script_file(text_ids: [u16; 3]) -> Vec<u8> {
    let [trade_text, battle_text, wait_text] = text_ids;
    let mut script = ScriptBuilder::new();
    script.list_menu_anchor_top_left(
        MENU_X,
        MENU_Y,
        MENU_CURSOR,
        MENU_FLAGS_B_CANCEL,
        VAR_CHOICE,
    );
    script.list_menu_add(trade_text, MENU_NO_DESCRIPTION, CHOICE_TRADE);
    script.list_menu_add(battle_text, MENU_NO_DESCRIPTION, CHOICE_BATTLE);
    script.list_menu_show();
    script.work_cmp_const(VAR_CHOICE, CHOICE_TRADE);
    script.jump_if_eq(Target::TradeBody);
    script.work_cmp_const(VAR_CHOICE, CHOICE_BATTLE);
    script.jump_if_eq(Target::Battle);
    script.halt();
    script.bind(Target::TradeBody);
    script.emit_trade_body();
    script.bind(Target::Battle);
    script.system_message_async(wait_text, MESSAGE_POSITION_BOTTOM);
    script.bind(Target::BattleLoop);
    script.sleep(WAIT_SLEEP_FRAMES);
    script.work_cmp_const(VAR_GO, WAIT_GO_RUNNING);
    script.jump_if_eq(Target::BattleLoop);
    script.system_message_close();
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

/// The ROM file-system path of the text archive holding the trade names (`TEXT_BANK_TRADE_NAMES`).
pub const TRADE_NAMES_PATH: &str = "a/0/0/2";

/// Subfile index of `TEXT_BANK_TRADE_NAMES` in [`TRADE_NAMES_PATH`].
pub const TRADE_NAMES_FILE_INDEX: usize = 37;

/// Reads the trainer display name of trade offer record `index`: the record's `trainer_message`
/// id (word 26) decoded out of `TEXT_BANK_TRADE_NAMES` ([`TRADE_NAMES_PATH`] file
/// [`TRADE_NAMES_FILE_INDEX`]), straight from the ROM file at `path`.
pub fn trade_trainer_name_from_file(
    path: &std::path::Path,
    index: usize,
) -> Result<String, String> {
    let offer = trade_offer_from_file(path, index)?;
    let archive = crate::names::nds_file_from_path(path, TRADE_NAMES_PATH)?;
    let files = crate::names::narc_files(&archive)?;
    let bank = files.get(TRADE_NAMES_FILE_INDEX).ok_or_else(|| {
        format!(
            "trade names file {TRADE_NAMES_FILE_INDEX} is not in {TRADE_NAMES_PATH}: the archive holds {} files",
            files.len()
        )
    })?;
    let names = crate::names::decode_gen5_text(bank);
    let id = usize::try_from(offer.trainer_message).map_err(|_| {
        format!(
            "trade offer record {index}: trainer message {} is out of range",
            offer.trainer_message
        )
    })?;
    names
        .get(id)
        .filter(|name| !name.is_empty())
        .cloned()
        .ok_or_else(|| {
            format!(
                "trade offer record {index}: trainer message {id} is not in {TRADE_NAMES_PATH} file {TRADE_NAMES_FILE_INDEX}"
            )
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

    /// One decoded script instruction: file offset, opcode and raw argument bytes.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Instruction {
        at: usize,
        op: u16,
        args: Vec<u8>,
    }

    /// Walks the instruction stream from the first code byte after the header.
    fn instructions(script: &[u8]) -> Vec<Instruction> {
        let mut out = Vec::new();
        let mut at = 6usize;
        while at < script.len() {
            let op = u16::from_le_bytes(script[at..at + 2].try_into().unwrap());
            let len = match op {
                0x00ae => 9, // ListMenuAnchorTopLeft
                0x00af => 8, // ListMenuAdd
                0x00b0 | 0x0036 | 0x0002 | 0x00a7 => 2, // show, message close, halt, SEStop
                0x0019 | 0x0035 | 0x01b4 => 6, // cmp, SystemMessageAsync, FieldTradeStart
                0x0037 | 0x0137 | 0x0003 => 4, // spinner, SaveDataWrite, sleep
                0x001f => 7, // jump_if
                0x001e => 6, // jump
                0x0107 => 10, // CallPokemonSelect
                other => panic!("unexpected opcode 0x{other:04X} at {at}"),
            };
            out.push(Instruction {
                at,
                op,
                args: script[at + 2..at + len].to_vec(),
            });
            at += len;
        }
        assert_eq!(at, script.len(), "the walk ends exactly at the file end");
        out
    }

    /// The trade script bytes: the spike 2 body (`odd/spikes/link-spike.md`) plus the autosave
    /// sequence from `odd/spikes/autosave-spike.md` after `FieldTradeStart`, then the trade halt
    /// and the cancel halt.
    const EXPECTED_TRADE_SCRIPT: &str = "0200000013fd\
        0701 0000 1080 2080 0000\
        1900 1080 0000\
        1f 00 01 42000000\
        0300 0f00\
        1900 2180 0100\
        1f 00 01 13000000\
        1900 2180 0200\
        1f 00 01 24000000\
        1e00 dcffffff\
        b401 1800 2080\
        3500 0400 0200\
        0300 0100\
        3700 0000\
        3701 2980\
        a700\
        3600\
        0200\
        0200";

    #[test]
    fn the_trade_constants_match_the_contract() {
        assert_eq!(TRADE_SCRIPT_ID, 10250);
        assert_eq!(TRADE_SCRIPT_FILE_INDEX, 1250);
        assert_eq!(TRADE_OFFER_INDEX, 24);
        assert_eq!(VAR_PICKED, 0x8010);
        assert_eq!(VAR_SLOT, 0x8020);
        assert_eq!(VAR_GO, 0x8021);
        assert_eq!(VAR_CHOICE, 0x8022);
        assert_eq!(VAR_GO_TRADE, 1);
        assert_eq!(VAR_GO_CANCEL, 2);
        assert_eq!(VAR_SAVE_RESULT, 0x8029);
        assert_eq!(SAVE_MESSAGE_SAVING, 4);
        assert_eq!(CHOICE_TRADE, 1);
        assert_eq!(CHOICE_BATTLE, 2);
        assert_eq!(UNUSED_SCRIPT_10250.to_vec(), hex("0200000013fd2e0030002f0002000000"));
        assert_eq!(SCRIPT_TEXT_PATH, "a/0/0/3");
        assert_eq!(SCRIPT_TEXT_FILE_INDEX, 208);
        assert_eq!(LINK_TEXTS, ["Intercambiar", "Combatir", "Esperando a tu amigo..."]);
    }

    #[test]
    fn the_trade_path_saves_after_the_trade_and_before_its_halt() {
        // Opcodes from the B2W2 command table (`odd/spikes/autosave-spike.md`, section 1).
        const OP_SYSTEM_MESSAGE_ASYNC: u16 = 0x0035;
        const OP_SLEEP: u16 = 0x0003;
        const OP_SPINNER: u16 = 0x0037;
        const OP_SAVE_DATA_WRITE: u16 = 0x0137;
        const OP_SE_STOP: u16 = 0x00a7;
        const OP_SYSTEM_MESSAGE_CLOSE: u16 = 0x0036;
        const OP_HALT: u16 = 0x0002;
        const OP_FIELD_TRADE_START: u16 = 0x01b4;
        let expected: Vec<(u16, Vec<u8>)> = vec![
            (OP_SYSTEM_MESSAGE_ASYNC, vec![4, 0, 2, 0]), // "Guardando...", bottom box
            (OP_SLEEP, vec![1, 0]),
            (OP_SPINNER, vec![0, 0]),
            (OP_SAVE_DATA_WRITE, vec![0x29, 0x80]), // result var 0x8029
            (OP_SE_STOP, vec![]),
            (OP_SYSTEM_MESSAGE_CLOSE, vec![]),
            (OP_HALT, vec![]),
        ];
        for script in [link_script_file([28, 29, 30]), trade_script_file()] {
            let code = instructions(&script);
            let starts: Vec<usize> = code
                .iter()
                .enumerate()
                .filter(|(_, instruction)| instruction.op == OP_FIELD_TRADE_START)
                .map(|(index, _)| index)
                .collect();
            assert_eq!(starts.len(), 1, "exactly one trade start");
            let trade = starts[0];
            assert_eq!(
                code[trade].args,
                vec![0x18, 0x00, 0x20, 0x80],
                "offer 24 and VAR_SLOT"
            );
            let after: Vec<(u16, Vec<u8>)> = code[trade + 1..trade + 1 + expected.len()]
                .iter()
                .map(|instruction| (instruction.op, instruction.args.clone()))
                .collect();
            assert_eq!(after, expected, "the save sequence follows FieldTradeStart");
            assert_eq!(
                code[trade + 1 + expected.len()].op,
                OP_HALT,
                "the trade path halts right after the save"
            );
            assert_eq!(
                code.iter()
                    .filter(|instruction| instruction.op == OP_SAVE_DATA_WRITE)
                    .count(),
                1,
                "only the trade path saves"
            );
        }
    }

    #[test]
    fn a_cancelled_selection_halts_without_saving() {
        const OP_WORK_CMP_CONST: u16 = 0x0019;
        const OP_JUMP_IF: u16 = 0x001f;
        const OP_SAVE_DATA_WRITE: u16 = 0x0137;
        const OP_HALT: u16 = 0x0002;
        let arg_pair = |a: u16, b: u16| vec![a as u8, (a >> 8) as u8, b as u8, (b >> 8) as u8];
        let script = link_script_file([28, 29, 30]);
        let code = instructions(&script);
        let save_at = code
            .iter()
            .find(|instruction| instruction.op == OP_SAVE_DATA_WRITE)
            .expect("the trade path saves")
            .at;
        let mut checked = 0;
        for (index, instruction) in code.iter().enumerate() {
            if instruction.op != OP_JUMP_IF {
                continue;
            }
            let Some(previous) = index.checked_sub(1).and_then(|prev| code.get(prev)) else {
                continue;
            };
            if previous.op != OP_WORK_CMP_CONST {
                continue;
            }
            let is_cancel = previous.args == arg_pair(VAR_PICKED, 0)
                || previous.args == arg_pair(VAR_GO, VAR_GO_CANCEL);
            if !is_cancel {
                continue;
            }
            let delta = i32::from_le_bytes(instruction.args[1..5].try_into().unwrap());
            let target = (instruction.at + 7) as i32 + delta;
            let landing = code
                .iter()
                .find(|candidate| candidate.at == target as usize)
                .expect("the cancel jump lands on an instruction start");
            assert_eq!(landing.op, OP_HALT, "a cancel lands on a halt");
            assert!(
                (target as usize) > save_at,
                "the cancel halt skips the save at {save_at}"
            );
            checked += 1;
        }
        assert_eq!(checked, 2, "both cancel checks were verified");
    }

    /// Encrypts `entries` into a one-language Gen 5 text bank (the `/a/0/0/3` message format).
    fn one_language_text_bank(entries: &[&str]) -> Vec<u8> {
        let table_end = 4 + entries.len() * 8;
        let mut table = Vec::new();
        let mut strings = Vec::new();
        for (id, text) in entries.iter().enumerate() {
            let encoded = crate::names::encode_gen5_text(id as u16, text).expect("encode");
            let offset = table_end + strings.len();
            table.extend_from_slice(&(offset as u32).to_le_bytes());
            table.extend_from_slice(&((encoded.len() / 2) as u16).to_le_bytes());
            table.extend_from_slice(&0u16.to_le_bytes());
            strings.extend_from_slice(&encoded);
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
    fn the_save_text_ids_still_resolve_after_the_link_texts_are_appended() {
        const SAVE_TEXT_SAVING: u16 = 4;
        let mut entries: Vec<String> = (0..28).map(|id| format!("msg {id}")).collect();
        entries[4] = "Guardando... No apagues la consola.".into();
        entries[5] = "<player> ha guardado la partida.".into();
        entries[7] = "Error al guardar.".into();
        entries[10] = "Guardando muchos datos... No apagues la consola.".into();
        let refs: Vec<&str> = entries.iter().map(String::as_str).collect();
        let (bank, ids) =
            crate::names::append_gen5_text_bank(&one_language_text_bank(&refs), &LINK_TEXTS)
                .expect("append the link texts");
        assert_eq!(ids, vec![28, 29, 30], "the link texts get ids after the bank");
        let decoded = crate::names::decode_gen5_text(&bank);
        assert_eq!(&decoded[..28], entries.as_slice(), "the old 28 entries are unchanged");
        assert_eq!(&decoded[28..], LINK_TEXTS.as_slice(), "the appended link texts");
        assert_eq!(decoded[usize::from(SAVE_TEXT_SAVING)], entries[4]);
        assert!(
            ids.iter().all(|&id| id > 10),
            "the link texts do not shadow the save messages 4/5/7/10"
        );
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
    fn the_trade_script_file_is_exactly_the_expected_trade_bytes() {
        let script = trade_script_file();
        assert_eq!(script, hex(EXPECTED_TRADE_SCRIPT));
        assert_eq!(script.len(), 97);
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
        for (at, relative) in [(25usize, 0x42), (42, 0x13), (55, 0x24), (61, -0x24)] {
            let delta = i32::from_le_bytes(script[at..at + 4].try_into().unwrap());
            assert_eq!(delta, relative, "jump at {at}");
            let target = (at + 4) as i32 + delta;
            assert!(target >= code && target < script.len() as i32, "jump at {at}");
        }
    }

    /// The link menu script, pinned byte for byte. `[28, 29, 30]` are the three appended text
    /// ids; jumps were computed by hand:
    /// - file 42 delta +15 -> 61 (menu dispatch to the trade body)
    /// - file 55 delta +93 -> 152 (menu dispatch to the battle wait)
    /// - file 80 delta +66 -> 150 (trade cancel -> cancel halt, no save)
    /// - file 97 delta +19 -> 120 (trade start)
    /// - file 110 delta +36 -> 150 (trade cancel -> cancel halt, no save)
    /// - file 116 delta -36 -> 84 (trade wait loop)
    /// - file 147 delta -17 -> 134 (battle wait loop)
    const EXPECTED_LINK_SCRIPT: &str = "0200000013fd\
        ae00 01 01 0000 01 2280\
        af00 1c00 ffff 0100\
        af00 1d00 ffff 0200\
        b000\
        1900 2280 0100\
        1f00 01 0f000000\
        1900 2280 0200\
        1f00 01 5d000000\
        0200\
        0701 0000 1080 2080 0000\
        1900 1080 0000\
        1f00 01 42000000\
        0300 0f00\
        1900 2180 0100\
        1f00 01 13000000\
        1900 2180 0200\
        1f00 01 24000000\
        1e00 dcffffff\
        b401 1800 2080\
        3500 0400 0200\
        0300 0100\
        3700 0000\
        3701 2980\
        a700\
        3600\
        0200\
        0200\
        3500 1e00 0200\
        0300 0f00\
        1900 2180 0000\
        1f00 01 efffffff\
        3600\
        0200";

    /// The 75-byte menu script that ran live in odd/spikes/pvp-spike.md "Spike 5" (choice var
    /// 0x8010 there; Intercambiar just halted).
    const SPIKE5_MENU_SCRIPT: &str = "0200000013fdae00010100000110 80af001c00ffff0100af001d00ffff0200b0001900108002001f000102000000020035001e00020003000f001900218000001f0001efffffff36000200";

    #[test]
    fn the_link_menu_uses_the_argument_layout_that_ran_live() {
        let spike = hex(SPIKE5_MENU_SCRIPT);
        let script = link_script_file([28, 29, 30]);
        // Header + menu (anchor, two entries, show): the spike's bytes with the choice var 0x8022.
        let mut menu = spike[..33].to_vec();
        menu[13..15].copy_from_slice(&VAR_CHOICE.to_le_bytes());
        assert_eq!(&script[..33], menu.as_slice(), "menu header bytes");
        // The Combatir branch (wait text, loop on VAR_GO, close, halt) is the spike's tail.
        assert_eq!(&script[script.len() - 27..], &spike[48..], "battle branch bytes");
    }

    #[test]
    fn the_link_script_file_is_exactly_the_expected_menu_bytes() {
        let script = link_script_file([28, 29, 30]);
        assert_eq!(script, hex(EXPECTED_LINK_SCRIPT));
        assert_eq!(script.len(), 179);
        // Header: one relative offset entry and the 0xFD13 end marker, code at 6.
        assert_eq!(&script[0..4], &2u32.to_le_bytes());
        assert_eq!(&script[4..6], &0xFD13u16.to_le_bytes());
        // The jumps pinned above, checked against the file offsets.
        let deltas = [
            (42usize, 15i32, 61usize),
            (55, 93, 152),
            (80, 66, 150),
            (97, 19, 120),
            (110, 36, 150),
            (116, -36, 84),
            (171, -17, 158),
        ];
        for (operand, delta, target) in deltas {
            let stored = i32::from_le_bytes(script[operand..operand + 4].try_into().unwrap());
            assert_eq!(stored, delta, "jump operand at {operand}");
            assert_eq!((operand + 4) as i32 + stored, target as i32, "jump at {operand}");
        }
    }

    #[test]
    fn the_link_script_jumps_land_on_instruction_starts() {
        let script = link_script_file([28, 29, 30]);
        let mut starts = Vec::new();
        let mut at = 6usize;
        while at < script.len() {
            starts.push(at);
            let op = u16::from_le_bytes(script[at..at + 2].try_into().unwrap());
            let len = match op {
                0x00ae => 2 + 1 + 1 + 2 + 1 + 2,
                0x00af => 2 + 3 * 2,
                0x00b0 | 0x0036 | 0x0002 | 0x00a7 => 2,
                0x0019 => 2 + 2 * 2,
                0x001f => 2 + 1 + 4,
                0x0003 | 0x0037 | 0x0137 => 2 + 2,
                0x0107 => 2 + 4 * 2,
                0x01b4 => 2 + 2 * 2,
                0x0035 => 2 + 2 * 2,
                0x001e => 2 + 4,
                other => panic!("unexpected opcode 0x{other:04X} at {at}"),
            };
            at += len;
        }
        assert_eq!(at, script.len(), "the walk ends exactly at the file end");
        let mut jumps = Vec::new();
        for &start in &starts {
            let op = u16::from_le_bytes(script[start..start + 2].try_into().unwrap());
            let (operand, next) = match op {
                0x001f => (start + 3, start + 7),
                0x001e => (start + 2, start + 6),
                _ => continue,
            };
            let delta = i32::from_le_bytes(script[operand..operand + 4].try_into().unwrap());
            jumps.push((start, (next as i32 + delta) as usize));
        }
        assert_eq!(
            jumps,
            vec![
                (39, 61),
                (52, 152),
                (77, 150),
                (94, 120),
                (107, 150),
                (114, 84),
                (168, 158),
            ]
        );
        for (start, target) in jumps {
            assert!(
                starts.contains(&target),
                "jump at {start} lands at {target}, not an instruction start"
            );
        }
    }

    #[test]
    fn the_link_script_keeps_the_trade_body_bytes_identical() {
        let menu = link_script_file([28, 29, 30]);
        let trade = trade_script_file();
        assert_eq!(
            &menu[61..menu.len() - 27],
            &trade[6..],
            "the L13 trade body is unchanged"
        );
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
        assert_eq!(
            trade_trainer_name_from_file(std::path::Path::new(&path), usize::from(TRADE_OFFER_INDEX)),
            Ok("Lilly".to_string()),
            "the name the trade animation shows unless the friend's name is written"
        );
        let mirror = trade_offer(&rom, 25).expect("offer 25");
        assert_eq!(mirror.species, 546);
        assert_eq!(mirror.wanted_species, 548);
    }

    /// A temporary ROM file, removed when dropped.
    struct TempRom(std::path::PathBuf);

    impl TempRom {
        fn new(bytes: &[u8]) -> TempRom {
            let path = std::env::temp_dir().join(format!(
                "ryu-link-{}-{}.nds",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::write(&path, bytes).expect("write the test ROM");
            TempRom(path)
        }
    }

    impl Drop for TempRom {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A synthetic ROM with `a/1/6/3` (offers) and `a/0/0/2` (texts; file 37 is the trade-name
    /// bank): file id 0 is the texts archive and file id 1 the offers archive.
    fn trade_names_rom(records: &[Vec<u8>], entries: &[&str]) -> Vec<u8> {
        let offer_refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
        let offers = narc(&offer_refs);
        let bank = one_language_text_bank(entries);
        let mut text_files: Vec<&[u8]> = vec![&[]; TRADE_NAMES_FILE_INDEX];
        text_files.push(&bank);
        let texts = narc(&text_files);
        // FNT slots: 0 = root (0xF000), 1 = a, 2 = a/0, 3 = a/1, 4 = a/0/0, 5 = a/1/6.
        let dirs: [Vec<u8>; 6] = [
            vec![0x81, b'a', 1, 0, 0],
            vec![0x81, b'0', 2, 0, 0x81, b'1', 3, 0, 0],
            vec![0x81, b'0', 4, 0, 0],
            vec![0x81, b'6', 5, 0, 0],
            vec![0x01, b'2', 0],
            vec![0x01, b'3', 0],
        ];
        let fnt_size = 6 * 8 + dirs.iter().map(Vec::len).sum::<usize>();
        let mut fnt = vec![0u8; fnt_size];
        let mut at = 6 * 8usize;
        for (slot, dir) in dirs.iter().enumerate() {
            fnt[slot * 8..slot * 8 + 4].copy_from_slice(&(at as u32).to_le_bytes());
            let first_file = match slot {
                4 => 0u16, // a/0/0: file "2" is file id 0
                5 => 1u16, // a/1/6: file "3" is file id 1
                _ => 0,
            };
            fnt[slot * 8 + 4..slot * 8 + 6].copy_from_slice(&first_file.to_le_bytes());
            fnt[at..at + dir.len()].copy_from_slice(dir);
            at += dir.len();
        }
        let fnt_at = 0x4000usize;
        let fat_at = fnt_at + fnt_size;
        let offers_at = 0x8000usize;
        let offers_end = offers_at + offers.len();
        let texts_at = offers_end + 0x40;
        let texts_end = texts_at + texts.len();
        let mut out = vec![0u8; texts_end];
        out[0x40..0x44].copy_from_slice(&(fnt_at as u32).to_le_bytes());
        out[0x44..0x48].copy_from_slice(&(fnt_size as u32).to_le_bytes());
        out[0x48..0x4c].copy_from_slice(&(fat_at as u32).to_le_bytes());
        out[0x4c..0x50].copy_from_slice(&16u32.to_le_bytes());
        out[fnt_at..fnt_at + fnt_size].copy_from_slice(&fnt);
        // FAT: file 0 = texts, file 1 = offers.
        out[fat_at..fat_at + 4].copy_from_slice(&(texts_at as u32).to_le_bytes());
        out[fat_at + 4..fat_at + 8].copy_from_slice(&(texts_end as u32).to_le_bytes());
        out[fat_at + 8..fat_at + 12].copy_from_slice(&(offers_at as u32).to_le_bytes());
        out[fat_at + 12..fat_at + 16].copy_from_slice(&(offers_end as u32).to_le_bytes());
        out[offers_at..offers_end].copy_from_slice(&offers);
        out[texts_at..texts_end].copy_from_slice(&texts);
        out
    }

    #[test]
    fn the_trade_trainer_name_comes_from_record_24s_trainer_message() {
        let records: Vec<Vec<u8>> = (0..26).map(record_bytes).collect();
        let mut entries: Vec<String> = (0..52).map(|id| format!("text {id}")).collect();
        entries[48] = "Pettulip".into();
        entries[49] = "Lilly".into();
        let refs: Vec<&str> = entries.iter().map(String::as_str).collect();
        let rom = trade_names_rom(&records, &refs);
        let file = TempRom::new(&rom);
        assert_eq!(
            trade_trainer_name_from_file(&file.0, 24),
            Ok("Lilly".to_string()),
            "record 24's trainer_message 49 decodes from a/0/0/2 file 37"
        );
        // A different record's trainer message is read by the same rule.
        let mut other: Vec<Vec<u8>> = (0..26).map(record_bytes).collect();
        let mut words = record_words(25);
        words[26] = 48;
        other[25] = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let rom = trade_names_rom(&other, &refs);
        let file = TempRom::new(&rom);
        assert_eq!(
            trade_trainer_name_from_file(&file.0, 25),
            Ok("Pettulip".to_string())
        );
        // A message id past the bank is an error, not a guessed name.
        let mut words = record_words(24);
        words[26] = 999;
        let mut missing = records.clone();
        missing[24] = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let rom = trade_names_rom(&missing, &refs);
        let file = TempRom::new(&rom);
        let err = trade_trainer_name_from_file(&file.0, 24).expect_err("missing message");
        assert!(err.contains("999"), "names the message id, got: {err}");
        // A ROM without a/0/0/2 is an error too.
        let file = TempRom::new(&trade_rom(&records));
        let err = trade_trainer_name_from_file(&file.0, 24).expect_err("no text archive");
        assert!(err.contains("a/0/0/2"), "names the archive, got: {err}");
    }
}
