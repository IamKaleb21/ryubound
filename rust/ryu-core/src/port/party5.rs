//! The Rust port of `rust/adapter/party5.ts`, which restates souldew's Gen 5 party reading
//! (`shared/live/parse.mjs:911–1160`) and its faint confirmation (`parse.mjs:2906–2943`).
//!
//! Ported from souldew (https://github.com/souldewapp/souldew), GPL-3.0.
//! Original file: `rust/party5-rs/src/port.rs`.
//!
//! Bytes cross as lowercase hex; tables and session state cross as plain JSON. The original readers
//! take a `read(addr, len)` closure and a mutable `state`; here one RAM window starts at the
//! PartyCore header, and `confirmFaints` takes and returns its state explicitly.
//!
//! `decrypt_bytes` and its helpers are souldew's PK4/PK5 crypto (the former Pk5 port): this module
//! carries its own copy of the decryption.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};

const FAKEMON: i64 = 20000;
const PK5: usize = 220;
/// `GEN5_TRAINER + 0x14` (`parse.mjs:1284`): the trainer block's TID/SID behind the party.
const GEN5_TRAINER_TID: usize = 0x600 + 0x14;
const SHINY_ODDS: f64 = 8.0;
/// `GEN_MAX_ABILITY[5]` (`shared/monstats.mjs:14`).
const GEN5_MAX_ABILITY: i64 = 164;
/// The ability cap when the tables give none (`pkMon`, `maxAbility: 298`; a deliberate adapter table input).
const HACK_MAX_ABILITY: f64 = 298.0;

const BLOCKS_START: usize = 8;
const BLOCKS_END: usize = 136;
const BLOCK_SIZE: usize = 32;

/// Block order per shuffle value (`shared/gen4save.mjs:18`).
const BLOCK_POSITION: [[usize; 4]; 24] = [
    [0, 1, 2, 3],
    [0, 1, 3, 2],
    [0, 2, 1, 3],
    [0, 3, 1, 2],
    [0, 2, 3, 1],
    [0, 3, 2, 1],
    [1, 0, 2, 3],
    [1, 0, 3, 2],
    [2, 0, 1, 3],
    [3, 0, 1, 2],
    [2, 0, 3, 1],
    [3, 0, 2, 1],
    [1, 2, 0, 3],
    [1, 3, 0, 2],
    [2, 1, 0, 3],
    [3, 1, 0, 2],
    [2, 3, 0, 1],
    [3, 2, 0, 1],
    [1, 2, 3, 0],
    [1, 3, 2, 0],
    [2, 1, 3, 0],
    [3, 1, 2, 0],
    [2, 3, 1, 0],
    [3, 2, 1, 0],
];

fn from_hex(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("TypeError: hex must be lowercase byte pairs".to_string());
    }
    (0..hex.len() / 2)
        .map(|i| {
            hex.get(i * 2..i * 2 + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| "TypeError: hex must be lowercase byte pairs".to_string())
        })
        .collect()
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

/// `b[o] | (b[o + 1] << 8)` as JS reads it: bytes past the end are `undefined`, which bitwise
/// operators turn into 0 (a boxed, 136-byte struct has no battle-stats block to read).
fn u16_at_js(b: &[u8], o: usize) -> u16 {
    let lo = b.get(o).copied().unwrap_or(0);
    let hi = b.get(o + 1).copied().unwrap_or(0);
    u16::from(lo) | (u16::from(hi) << 8)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// `cryptArray` (`shared/gen4save.mjs:53`).
fn crypt_array(b: &mut [u8], start: usize, end: usize, mut seed: u32) {
    for i in (start..end).step_by(2) {
        seed = seed.wrapping_mul(0x41c6_4e6d).wrapping_add(0x6073);
        let v = u16_at(b, i) ^ (seed >> 16) as u16;
        b[i..i + 2].copy_from_slice(&v.to_le_bytes());
    }
}

fn shuffle(src: &[u8], out: &mut [u8], row: [usize; 4]) {
    for (i, &from) in row.iter().enumerate() {
        let s = BLOCKS_START + from * BLOCK_SIZE;
        let d = BLOCKS_START + i * BLOCK_SIZE;
        out[d..d + BLOCK_SIZE].copy_from_slice(&src[s..s + BLOCK_SIZE]);
    }
}

fn checksum(b: &[u8]) -> u16 {
    (BLOCKS_START..BLOCKS_END)
        .step_by(2)
        .fold(0u16, |sum, i| sum.wrapping_add(u16_at(b, i)))
}

/// `decryptPK4` (`shared/gen4save.mjs:62`) on raw bytes.
fn decrypt_bytes(src: &[u8]) -> (Vec<u8>, bool) {
    let mut d = src.to_vec();
    let pid = u32_at(&d, 0);
    let chk = u16_at(&d, 6);
    crypt_array(&mut d, BLOCKS_START, BLOCKS_END, u32::from(chk));
    if d.len() > BLOCKS_END {
        let len = d.len();
        crypt_array(&mut d, BLOCKS_END, len, pid);
    }
    let mut out = d.clone();
    shuffle(
        &d,
        &mut out,
        BLOCK_POSITION[((pid >> 13) & 31) as usize % 24],
    );
    let ok = checksum(&out) == chk;
    (out, ok)
}

/// JS `ToInt32`, for `status & 0xff`.
fn js_to_int32(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    n.trunc().rem_euclid(4_294_967_296.0) as u32 as i32
}

/// `gen5Status` (`parse.mjs:928`).
pub fn gen5_status(status: f64) -> Result<f64, String> {
    let idx = (js_to_int32(status) & 0xff) as usize;
    Ok(f64::from(match idx {
        0 => 0u32,
        1 => 0x40,
        2 => 1,
        3 => 0x20,
        4 => 0x10,
        5 => 0x08,
        _ => 0,
    }))
}

/// `statusOk` (`parse.mjs:920`): the Gen 4/5 status word.
fn status_ok(s: u32) -> bool {
    s == 0
        || (s & !7u32) == 0
        || matches!(s, 8 | 16 | 32 | 64)
        || ((s & !0xf80u32) == 0 && s & 0x80 != 0)
}

/// `battleStatsOk` (`parse.mjs:939`): the battle-stats block decrypted in place reads as garbage.
fn battle_stats_ok(d: &[u8], is_egg: bool) -> bool {
    if !status_ok(u32_at(d, 0x88)) {
        return false;
    }
    let level = d[0x8c];
    let hp = u16_at(d, 0x8e);
    let max_hp = u16_at(d, 0x90);
    for o in (0x90..0x9c).step_by(2) {
        if u16_at(d, o) > 999 {
            return false;
        }
    }
    if is_egg {
        return level <= 100 && hp <= max_hp;
    }
    (1..=100).contains(&level) && max_hp > 0 && hp <= max_hp
}

/// JS truthiness for the table values the source tests with `||` and `?:`.
fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(_) => true,
    }
}

fn table_number(tables: Option<&Value>, key: &str) -> Option<f64> {
    tables.and_then(|t| t.get(key)).and_then(Value::as_f64)
}

fn sp5_of(tables: Option<&Value>) -> Option<&Value> {
    tables.and_then(|t| t.get("sp5")).filter(|v| !v.is_null())
}

/// `isShiny` (`parse.mjs:214`) for Gen 5: the XOR of both ID halves below the threshold.
fn is_shiny(pid: u32, ot_id: u32, odds: f64) -> bool {
    let v = (pid >> 16) ^ (pid & 0xffff) ^ (ot_id >> 16) ^ (ot_id & 0xffff);
    f64::from(v) < odds
}

/// `ivsOfWord` (`shared/monstats.mjs:31`), in Showdown's order, as JSON integers.
fn ivs_of_word(w: u32) -> Value {
    let game: Vec<i64> = [0, 5, 10, 15, 20, 25]
        .iter()
        .map(|s| i64::from((w >> s) & 31))
        .collect();
    Value::Array(
        [game[0], game[1], game[2], game[4], game[5], game[3]]
            .iter()
            .map(|v| Value::from(*v))
            .collect(),
    )
}

/// `summaryPk45` (`shared/monstats.mjs:72`) for Gen 5.
fn summary_pk45(d: &[u8], max_ability: f64) -> Value {
    let mut out = Map::new();
    let nature = d[0x41];
    if nature < 25 {
        out.insert("nature".to_string(), Value::from(nature));
    }
    out.insert("ivs".to_string(), ivs_of_word(u32_at(d, 0x38)));
    let game: Vec<i64> = d[0x18..0x1e].iter().map(|b| i64::from(*b)).collect();
    out.insert(
        "evs".to_string(),
        Value::Array(
            [game[0], game[1], game[2], game[4], game[5], game[3]]
                .iter()
                .map(|v| Value::from(*v))
                .collect(),
        ),
    );
    // (`if (gen === 5 && maxAbility)`: 0 and NaN are falsy, the retail branch)
    if max_ability != 0.0 && !max_ability.is_nan() {
        let tag = d[0x44] == 0x42 && d[0x45] == 0x32 && d[0x46] == 0x41 && d[0x47] == 0x01;
        let id = i64::from(d[0x15]) | if tag { i64::from(d[0x43]) << 8 } else { 0 };
        if id >= 1 && (id as f64) <= max_ability {
            out.insert("ability".to_string(), Value::from(id));
        }
        return Value::Object(out);
    }
    let id = i64::from(d[0x15]);
    if (1..=GEN5_MAX_ABILITY).contains(&id) {
        out.insert("ability".to_string(), Value::from(id));
    }
    Value::Object(out)
}

/// `pkMon` (`parse.mjs:955`) on one decrypted Gen 5 party struct.
fn pk_mon5(raw: &[u8], tables: Option<&Value>) -> Result<Option<Value>, String> {
    let (d, checksum_ok) = decrypt_bytes(raw);
    if !checksum_ok {
        return Ok(None);
    }
    let sp5 = sp5_of(tables);
    let num = u16_at(&d, 0x08);
    let max = match sp5 {
        Some(s) => s.get("max").and_then(Value::as_f64).unwrap_or(f64::NAN),
        None => 649.0,
    };
    if num == 0 || f64::from(num) > max {
        return Ok(None);
    }
    let species = match sp5 {
        None => f64::from(num),
        Some(s) => {
            let mapped = s
                .get("map")
                .and_then(Value::as_array)
                .and_then(|a| a.get(num as usize))
                .and_then(Value::as_f64)
                .filter(|v| *v != 0.0 && !v.is_nan())
                .unwrap_or(0.0);
            if mapped != 0.0 {
                mapped
            } else if s
                .get("fake")
                .and_then(Value::as_object)
                .and_then(|o| o.get(&num.to_string()))
                .is_some_and(js_truthy)
            {
                FAKEMON as f64 + f64::from(num)
            } else {
                0.0
            }
        }
    };
    if species == 0.0 {
        return Ok(None);
    }
    let iv32 = u32_at(&d, 0x38);
    let is_egg = iv32 & 0x4000_0000 != 0;
    if raw.len() > 136 && !battle_stats_ok(&d, is_egg) {
        return Ok(None);
    }
    let pid = u32_at(&d, 0);
    let tid = u16_at(&d, 0x0c);
    let sid = u16_at(&d, 0x0e);
    let mut units: Vec<u16> = Vec::new();
    for i in 0..11 {
        let c = u16_at(&d, 0x48 + i * 2);
        if c == 0xffff || c == 0 {
            break;
        }
        units.push(c);
    }
    let item = u16_at(&d, 0x0a);
    let odds = table_number(tables, "shinyOdds").unwrap_or(SHINY_ODDS);
    let mut out = Map::new();
    out.insert(
        "key".to_string(),
        Value::String(format!("{pid:08x}-{tid}-{sid}")),
    );
    out.insert("pid".to_string(), Value::from(pid));
    out.insert("species".to_string(), crate::port::js::number(species));
    out.insert("nickname".to_string(), crate::port::js::utf16_string(&units));
    out.insert("isEgg".to_string(), Value::Bool(is_egg));
    out.insert("item".to_string(), Value::from(item));
    if let Some(s) = sp5 {
        out.insert("itemOwn".to_string(), Value::Bool(true));
        if item != 0
            && let Some(name) = s
                .get("items")
                .and_then(|items| match items {
                    Value::Array(list) => list.get(usize::from(item)),
                    Value::Object(map) => map.get(&item.to_string()),
                    _ => None,
                })
                .filter(|v| js_truthy(v))
        {
            out.insert("itemName".to_string(), name.clone());
        }
    }
    let moves: Vec<Value> = [0x28usize, 0x2a, 0x2c, 0x2e]
        .iter()
        .map(|o| u16_at(&d, *o))
        .filter(|m| *m != 0 && (sp5.is_none() || *m <= 919))
        .map(Value::from)
        .collect();
    out.insert("moves".to_string(), Value::Array(moves));
    out.insert("metLocation".to_string(), Value::from(u16_at(&d, 0x80)));
    out.insert("eggLocation".to_string(), Value::from(u16_at(&d, 0x7e)));
    out.insert("metLevel".to_string(), Value::from(d[0x84] & 0x7f));
    out.insert(
        "gender".to_string(),
        match (d[0x40] >> 1) & 3 {
            0 => Value::String("M".to_string()),
            1 => Value::String("F".to_string()),
            2 => Value::String("-".to_string()),
            _ => crate::port::js::undefined(),
        },
    );
    let ot_id = (u32::from(sid) << 16) | u32::from(tid);
    out.insert("shiny".to_string(), Value::Bool(is_shiny(pid, ot_id, odds)));
    // (a boxed, 136-byte struct ends at 0x88: status reads as 0, level as `undefined`, HP as 0)
    out.insert(
        "status".to_string(),
        match d.get(0x88) {
            Some(s) => crate::port::js::number(gen5_status(f64::from(*s))?),
            None => crate::port::js::number(0.0),
        },
    );
    out.insert(
        "level".to_string(),
        match d.get(0x8c) {
            Some(l) => Value::from(*l),
            None => crate::port::js::undefined(),
        },
    );
    out.insert("hp".to_string(), Value::from(u16_at_js(&d, 0x8e)));
    out.insert("maxHp".to_string(), Value::from(u16_at_js(&d, 0x90)));
    let form = d[0x40] >> 3;
    if form != 0 {
        out.insert("form".to_string(), Value::from(form));
    }
    let max_ability = if sp5.is_some() {
        table_number(tables, "maxAbility").unwrap_or(HACK_MAX_ABILITY)
    } else {
        0.0
    };
    out.insert("summary".to_string(), summary_pk45(&d, max_ability));
    Ok(Some(Value::Object(out)))
}

/// Port of `parseMon5` (`rust/adapter/party5.ts:189`).
pub fn parse_mon5(hex: String, tables: Option<Value>) -> Result<Option<Value>, String> {
    let raw = from_hex(&hex)?;
    pk_mon5(&raw, tables.as_ref())
}

/// `readPartyCore` (`parse.mjs:998`) over a window that starts at the PartyCore header.
fn read_party_core(raw: &[u8], tables: Option<&Value>) -> Result<Option<Vec<Value>>, String> {
    if raw.len() < 8 {
        return Ok(None);
    }
    let count = u32_at(raw, 4) as usize;
    if !(1..=6).contains(&count) {
        return Ok(None);
    }
    let end = 8 + PK5 * count;
    if raw.len() < end {
        return Ok(None);
    }
    let mut party: Vec<Value> = Vec::with_capacity(count);
    for i in 0..count {
        let Some(m) = pk_mon5(&raw[8 + i * PK5..8 + (i + 1) * PK5], tables)? else {
            return Ok(None);
        };
        if party
            .iter()
            .any(|x| pid_of(x) == pid_of(&m) && !same_clone(x, &m))
        {
            return Ok(None);
        }
        party.push(m);
    }
    Ok(Some(party))
}

fn int_of(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().filter(|x| x.fract() == 0.0).map(|x| x as i64))
}

fn field(v: &Value, k: &str) -> Option<Value> {
    v.as_object().and_then(|o| o.get(k)).cloned()
}

fn or_null(v: Option<Value>) -> Value {
    v.filter(|x| !x.is_null()).unwrap_or(Value::Null)
}

fn truthy_field(v: &Value, k: &str) -> bool {
    v.as_object().and_then(|o| o.get(k)).is_some_and(js_truthy)
}

/// JSON equality, as `JSON.stringify` sees it (the original compares `cloneId` strings).
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => false,
    }
}

/// JS `===` over two readings of a field (`undefined === undefined`).
fn strict_eq(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => json_eq(x, y),
        _ => false,
    }
}

fn get<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(k))
}

/// `(m.moves || []).join()`.
fn moves_joined(m: &Value) -> String {
    match get(m, "moves").and_then(Value::as_array) {
        Some(items) => items
            .iter()
            .map(|v| {
                v.as_f64()
                    .map(crate::port::js::number_to_string)
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(","),
        None => String::new(),
    }
}

/// `cloneId` (`parse.mjs:1525`): the fields two readings of one Pokémon have alike for good.
fn clone_id(m: &Value) -> Vec<Value> {
    let form = int_of(&field(m, "form").unwrap_or(Value::from(0)))
        .filter(|v| *v != 0)
        .unwrap_or(0);
    let summary = field(m, "summary");
    let ivs = summary
        .as_ref()
        .and_then(|s| s.get("ivs"))
        .cloned()
        .filter(|v| !v.is_null())
        .unwrap_or(Value::Null);
    let nature = summary
        .as_ref()
        .and_then(|s| s.get("nature"))
        .cloned()
        .filter(|v| !v.is_null())
        .unwrap_or(Value::Null);
    vec![
        or_null(field(m, "key")),
        or_null(field(m, "species")),
        Value::from(form),
        or_null(field(m, "metLocation")),
        or_null(field(m, "metLevel")),
        or_null(field(m, "eggLocation")),
        Value::Bool(truthy_field(m, "isEgg")),
        or_null(field(m, "gender")),
        Value::Bool(truthy_field(m, "shiny")),
        ivs,
        nature,
    ]
}

fn pid_of(m: &Value) -> Option<i64> {
    field(m, "pid").and_then(|v| int_of(&v))
}

/// `sameClone` (`parse.mjs:1528`).
fn same_clone(a: &Value, b: &Value) -> bool {
    if pid_of(a) != pid_of(b) {
        return false;
    }
    let (x, y) = (clone_id(a), clone_id(b));
    x.len() == y.len() && x.iter().zip(&y).all(|(p, q)| json_eq(p, q))
}

/// `cloneFp` (`parse.mjs:1535`): what tells two readings of a clone apart once they play.
fn clone_fp(m: &Value) -> Value {
    let member = |k: &str| field(m, k).unwrap_or_else(crate::port::js::undefined);
    let mut out = Map::new();
    for k in ["hp", "maxHp", "level", "status", "item"] {
        out.insert(k.to_string(), member(k));
    }
    out.insert("moves".to_string(), Value::String(moves_joined(m)));
    out.insert("nickname".to_string(), member("nickname"));
    Value::Object(out)
}

/// `cloneLikeness` (`parse.mjs:1530`): how alike this reading is to a clone's last one.
fn clone_likeness(m: &Value, f: &Value) -> i64 {
    let eq = |k: &str| i64::from(strict_eq(get(m, k), get(f, k)));
    eq("hp")
        + eq("maxHp")
        + eq("level")
        + eq("status")
        + eq("item")
        + i64::from(get(f, "moves").and_then(Value::as_str) == Some(moves_joined(m).as_str()))
        + eq("nickname")
}

/// Gives each clone in `idx` its own key, best match over every assignment (`pick`, parse.mjs:1577).
#[expect(
    clippy::too_many_arguments,
    reason = "a direct port of the original's recursive pick"
)]
fn assign_keys(
    party: &[Value],
    idx: &[usize],
    names: &[String],
    was: Option<&Vec<Value>>,
    best: &mut Option<(i64, Vec<String>)>,
    i: usize,
    used: &mut Vec<String>,
    chosen: &mut Vec<String>,
    score: i64,
) {
    if i == idx.len() {
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            *best = Some((score, chosen.clone()));
        }
        return;
    }
    for k in names {
        if used.contains(k) {
            continue;
        }
        let w = was.and_then(|ws| {
            ws.iter()
                .find(|x| get(x, "key").and_then(Value::as_str) == Some(k.as_str()))
        });
        let add = match w {
            Some(w) => {
                let fp = get(w, "fp").cloned().unwrap_or(Value::Null);
                clone_likeness(&party[idx[i]], &fp) * 2
                    + i64::from(get(w, "at").and_then(Value::as_f64) == Some(idx[i] as f64))
            }
            None => 0,
        };
        used.push(k.clone());
        chosen.push(k.clone());
        assign_keys(
            party,
            idx,
            names,
            was,
            best,
            i + 1,
            used,
            chosen,
            score + add,
        );
        chosen.pop();
        used.pop();
    }
}

/// Port of `keyClones` (`rust/adapter/party5.ts:283`): each clone gets its own key and the clone
/// state (`clones` / `clonesPending`) comes back; `party` is null while a new clone waits a poll.
pub fn key_clones(party: Vec<Value>, prev: Value) -> Result<Value, String> {
    let prev_clones = prev
        .get("clones")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let pending_before = prev
        .get("clonesPending")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    // cloneId → the indexes it sits at, in first-seen order (`Map` keys keep insertion order).
    let mut groups: Vec<(Vec<Value>, Vec<usize>)> = Vec::new();
    for (i, m) in party.iter().enumerate() {
        if !get(m, "key")
            .and_then(Value::as_str)
            .is_some_and(|k| !k.is_empty())
        {
            continue;
        }
        let id = clone_id(m);
        match groups
            .iter_mut()
            .find(|(g, _)| g.len() == id.len() && g.iter().zip(&id).all(|(x, y)| json_eq(x, y)))
        {
            Some((_, idx)) => idx.push(i),
            None => groups.push((id, vec![i])),
        }
    }
    let mut next = Map::new();
    let mut pending = Map::new();
    let mut wait = false;
    let mut out = party.clone();
    for (_, idx) in groups {
        let base = get(&party[idx[0]], "key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let was: Option<Vec<Value>> = prev_clones.get(&base).and_then(Value::as_array).cloned();
        if idx.len() < 2 && was.is_none() {
            continue;
        }
        let was_len = was
            .as_ref()
            .map_or(1, |w| if w.is_empty() { 1 } else { w.len() });
        if idx.len() > was_len
            && pending_before.get(&base).and_then(Value::as_f64) != Some(idx.len() as f64)
        {
            pending.insert(base, Value::from(idx.len()));
            wait = true;
            continue;
        }
        let mut names: Vec<String> = was
            .as_ref()
            .map(|w| {
                w.iter()
                    .filter_map(|x| get(x, "key").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let mut n = 1usize;
        while names.len() < idx.len() {
            let k = if n == 1 {
                base.clone()
            } else {
                format!("{base}~{n}")
            };
            if !names.contains(&k) {
                names.push(k);
            }
            n += 1;
        }
        let mut best = None;
        assign_keys(
            &party,
            &idx,
            &names,
            was.as_ref(),
            &mut best,
            0,
            &mut Vec::new(),
            &mut Vec::new(),
            0,
        );
        let (_, chosen) = best.ok_or("keyClones: no key assignment")?;
        let mut entries = Vec::with_capacity(idx.len());
        for (j, &pi) in idx.iter().enumerate() {
            if get(&party[pi], "key").and_then(Value::as_str) != Some(chosen[j].as_str())
                && let Value::Object(o) = &party[pi]
            {
                let mut copy = o.clone();
                copy.insert("key".to_string(), Value::String(chosen[j].clone()));
                out[pi] = Value::Object(copy);
            }
            let mut entry = Map::new();
            entry.insert("key".to_string(), Value::String(chosen[j].clone()));
            entry.insert("at".to_string(), Value::from(pi));
            entry.insert("fp".to_string(), clone_fp(&party[pi]));
            entries.push(Value::Object(entry));
        }
        next.insert(base, Value::Array(entries));
    }
    let mut result = Map::new();
    result.insert(
        "party".to_string(),
        if wait { Value::Null } else { Value::Array(out) },
    );
    result.insert(
        "clones".to_string(),
        if wait {
            prev_clones
        } else {
            Value::Object(next)
        },
    );
    result.insert("clonesPending".to_string(), Value::Object(pending));
    Ok(Value::Object(result))
}

/// Port of `readParty5` (`rust/adapter/party5.ts:211`).
pub fn read_party5(ram_hex: String, tables: Option<Value>) -> Result<Option<Vec<Value>>, String> {
    let raw = from_hex(&ram_hex)?;
    read_party_core(&raw, tables.as_ref())
}

/// Port of `scanParty5` (`rust/adapter/party5.ts:217`): `0x02000000` plus the offset in the window.
pub fn scan_party5(ram_hex: String, tables: Option<Value>, limit: f64) -> Result<Vec<f64>, String> {
    let ram = from_hex(&ram_hex)?;
    let tables = tables.as_ref();
    let mut hits: Vec<f64> = Vec::new();
    let mut o = 0usize;
    while o + 8 + PK5 <= ram.len() && (hits.len() as f64) < limit {
        let cap = u32_at(&ram, o);
        let count = u32_at(&ram, o + 4);
        if (1..=6).contains(&count)
            && (cap == 6 || cap == 0)
            && pk_mon5(&ram[o + 8..o + 8 + PK5], tables)?.is_some()
        {
            hits.push(f64::from(0x0200_0000u32) + o as f64);
        }
        o += 4;
    }
    Ok(hits)
}

/// Port of `ownedCopy5` (`rust/adapter/party5.ts:234`).
pub fn owned_copy5(ram_hex: String, tables: Option<Value>) -> Result<Value, String> {
    let ram = from_hex(&ram_hex)?;
    let party = read_party_core(&ram, tables.as_ref())?;
    let has_trainer = ram.len() >= GEN5_TRAINER_TID + 4;
    let (t0, t1) = if has_trainer {
        (
            u16_at(&ram, GEN5_TRAINER_TID),
            u16_at(&ram, GEN5_TRAINER_TID + 2),
        )
    } else {
        (0, 0)
    };
    let mut out = Map::new();
    if party.is_none() || !has_trainer || (t0 == 0 && t1 == 0) {
        out.insert("owned".to_string(), Value::Bool(false));
        out.insert("trainer".to_string(), Value::Null);
        return Ok(Value::Object(out));
    }
    let ot = format!("{t0}-{t1}");
    let suffix = format!("-{ot}");
    let owned = party.is_some_and(|p| {
        p.iter().any(|m| {
            field(m, "key")
                .and_then(|k| k.as_str().map(|s| s.ends_with(&suffix)))
                .unwrap_or(false)
        })
    });
    out.insert("owned".to_string(), Value::Bool(owned));
    out.insert(
        "trainer".to_string(),
        if owned {
            Value::String(ot)
        } else {
            Value::Null
        },
    );
    Ok(Value::Object(out))
}

fn includes_number(list: Option<&Value>, n: Option<i64>) -> bool {
    match (list, n) {
        (Some(Value::Array(items)), Some(n)) => items.iter().any(|v| int_of(v) == Some(n)),
        _ => false,
    }
}

/// `demoMon` (`parse.mjs:2477`) over the game's `DS_DEMOS` row as plain data.
fn demo_mon(demo: Option<&Value>, m: &Value, trainer: Option<&str>) -> bool {
    let Some(demo) = demo.filter(|v| !v.is_null()) else {
        return false;
    };
    let level = field(m, "level").and_then(|v| v.as_f64());
    let species = field(m, "species").and_then(|v| int_of(&v));
    if level == Some(2.0) && includes_number(demo.get("wild"), species) {
        return true;
    }
    let tutor = includes_number(demo.get("tutor"), species);
    let own = trainer.is_some_and(|tr| {
        field(m, "key")
            .and_then(|k| k.as_str().map(|s| s.ends_with(&format!("-{tr}"))))
            .unwrap_or(false)
    });
    level.is_some_and(|l| l >= 5.0) && tutor && !(trainer.is_some() && own)
}

/// Port of `playerParty5` (`rust/adapter/party5.ts:255`).
pub fn player_party5(party: Vec<Value>, opts: Value) -> Result<bool, String> {
    let last = opts.get("lastKeys").filter(|v| !v.is_null());
    if let Some(Value::Array(keys)) = last
        && party.iter().any(|m| {
            field(m, "key")
                .and_then(|k| {
                    k.as_str()
                        .map(|s| keys.iter().any(|x| x.as_str() == Some(s)))
                })
                .unwrap_or(false)
        })
    {
        return Ok(true);
    }
    let trainer = opts
        .get("trainer")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    let demo = opts.get("demo");
    if party.len() == 1 && demo_mon(demo, &party[0], trainer) {
        return Ok(false);
    }
    Ok(match trainer {
        None => true,
        Some(tr) => party.iter().any(|m| {
            field(m, "key")
                .and_then(|k| k.as_str().map(|s| s.ends_with(&format!("-{tr}"))))
                .unwrap_or(false)
        }),
    })
}

/// JS `Math.min` for two HP numbers.
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a < b {
        a
    } else {
        b
    }
}

fn push_zero(zero: &mut Vec<String>, id: &str) {
    if !zero.iter().any(|z| z == id) {
        zero.push(id.to_string());
    }
}

fn with_hp(m: &Value, hp: f64) -> Value {
    match m {
        Value::Object(o) => {
            let mut copy = o.clone();
            copy.insert("hp".to_string(), crate::port::js::number(hp));
            Value::Object(copy)
        }
        other => other.clone(),
    }
}

/// Port of `confirmFaints` (`rust/adapter/party5.ts:268`): state in and out as plain JSON.
pub fn confirm_faints(party: Vec<Value>, prev: Value, held: bool) -> Result<Value, String> {
    let before: Map<String, Value> = prev
        .get("hp")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let zero: Vec<String> = prev
        .get("zero")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut next_hp = Map::new();
    let mut next_zero: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::with_capacity(party.len());
    for m in &party {
        let Some(id) = field(m, "key")
            .and_then(|k| k.as_str().map(str::to_string))
            .filter(|k| !k.is_empty())
        else {
            out.push(m.clone());
            continue;
        };
        let hp = field(m, "hp").and_then(|v| v.as_f64());
        let max_hp = field(m, "maxHp").and_then(|v| v.as_f64());
        let down = max_hp.is_some_and(|x| x > 0.0) && hp == Some(0.0);
        if !down {
            next_hp.insert(
                id,
                hp.map(crate::port::js::number)
                    .unwrap_or_else(crate::port::js::undefined),
            );
            out.push(m.clone());
            continue;
        }
        let was = before.get(&id).and_then(Value::as_f64);
        if !was.is_some_and(|w| w > 0.0) {
            push_zero(&mut next_zero, &id);
            next_hp.insert(id, Value::from(0));
            out.push(m.clone());
            continue;
        }
        let was = was.unwrap_or(0.0);
        if held {
            if zero.contains(&id) {
                push_zero(&mut next_zero, &id);
            }
        } else if zero.contains(&id) {
            push_zero(&mut next_zero, &id);
            next_hp.insert(id, Value::from(0));
            out.push(m.clone());
            continue;
        } else {
            push_zero(&mut next_zero, &id);
        }
        next_hp.insert(id.clone(), crate::port::js::number(was));
        let max = max_hp.unwrap_or(f64::NAN);
        out.push(with_hp(m, js_min(was, max)));
    }
    let mut result = Map::new();
    result.insert("party".to_string(), Value::Array(out));
    result.insert("hp".to_string(), Value::Object(next_hp));
    result.insert(
        "zero".to_string(),
        Value::Array(next_zero.iter().map(|z| Value::String(z.clone())).collect()),
    );
    Ok(Value::Object(result))
}

/// Port of `settled` (`rust/adapter/party5.ts`): a known mon's level or max HP changes only on a
/// level-up, an evolution or a loaded savestate, so a new value counts once two reads in a row agree.
/// The reader state's `dsStats` / `dsPending` cross as plain JSON (`stats`, `pending`).
pub fn settled(party: Vec<Value>, prev: Value) -> Result<Value, String> {
    let known: Vec<(String, String)> = prev
        .get("stats")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|e| {
                    let pair = e.as_array()?;
                    Some((
                        pair.first()?.as_str()?.to_string(),
                        pair.get(1)?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let pending_before = prev
        .get("pending")
        .and_then(Value::as_str)
        .map(str::to_string);
    // `new Map(party.map(..))`: one entry per key, its last reading's value, its first place kept.
    let mut next: Vec<(String, String)> = Vec::new();
    for m in &party {
        let key = get(m, "key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let reading = format!(
            "{}:{}",
            js_number_field(m, "level"),
            js_number_field(m, "maxHp")
        );
        match next.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => *v = reading,
            None => next.push((key, reading)),
        }
    }
    let changed = party.iter().any(|m| {
        let Some(key) = get(m, "key").and_then(Value::as_str) else {
            return false;
        };
        let was = known
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str());
        let now = next.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        was.is_some() && was != now
    });
    let sig = next
        .iter()
        .map(|(k, v)| format!("{k},{v}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut out = Map::new();
    if changed && pending_before.as_deref() != Some(sig.as_str()) {
        let unchanged = prev.get("stats").cloned().unwrap_or(Value::Null);
        out.insert("settled".to_string(), Value::Bool(false));
        out.insert(
            "stats".to_string(),
            if unchanged.is_null() {
                Value::Array(Vec::new())
            } else {
                unchanged
            },
        );
        out.insert("pending".to_string(), Value::String(sig));
        return Ok(Value::Object(out));
    }
    out.insert("settled".to_string(), Value::Bool(true));
    out.insert(
        "stats".to_string(),
        Value::Array(
            next.iter()
                .map(|(k, v)| {
                    Value::Array(vec![Value::String(k.clone()), Value::String(v.clone())])
                })
                .collect(),
        ),
    );
    out.insert("pending".to_string(), Value::Null);
    Ok(Value::Object(out))
}

/// `${m.<field>}`: a number the way JS prints it, `undefined` for anything else.
fn js_number_field(v: &Value, k: &str) -> String {
    match get(v, k).and_then(Value::as_f64) {
        Some(n) => crate::port::js::number_to_string(n),
        None => "undefined".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BLOCK_POSITION_INVERT: [usize; 24] = [
        0, 1, 2, 4, 3, 5, 6, 7, 12, 18, 13, 19, 8, 10, 14, 20, 16, 22, 9, 11, 15, 21, 17, 23,
    ];

    /// `encryptPK4` (`shared/gen4save.mjs:77`), for building party structs in tests.
    fn encrypt(plain: &[u8]) -> Vec<u8> {
        let mut d = plain.to_vec();
        let pid = u32_at(&d, 0);
        let sum = checksum(&d);
        d[6..8].copy_from_slice(&sum.to_le_bytes());
        let mut out = d.clone();
        shuffle(
            &d,
            &mut out,
            BLOCK_POSITION[BLOCK_POSITION_INVERT[((pid >> 13) & 31) as usize % 24]],
        );
        crypt_array(&mut out, BLOCKS_START, BLOCKS_END, u32::from(sum));
        if out.len() > BLOCKS_END {
            let len = out.len();
            crypt_array(&mut out, BLOCKS_END, len, pid);
        }
        out
    }

    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn sample(pid: u32, species: u16) -> Vec<u8> {
        let mut b = vec![0u8; PK5];
        b[0..4].copy_from_slice(&pid.to_le_bytes());
        b[0x08..0x0a].copy_from_slice(&species.to_le_bytes());
        b[0x0c..0x0e].copy_from_slice(&7u16.to_le_bytes());
        b[0x0e..0x10].copy_from_slice(&9u16.to_le_bytes());
        b[0x15] = 9;
        for (i, ch) in "PIKA".bytes().enumerate() {
            b[0x48 + i * 2..0x4a + i * 2].copy_from_slice(&u16::from(ch).to_le_bytes());
        }
        b[0x28..0x2a].copy_from_slice(&33u16.to_le_bytes());
        b[0x40] = 0; // gender M, form 0
        b[0x41] = 5; // nature
        b[0x8c] = 12; // level
        b[0x8e..0x90].copy_from_slice(&5u16.to_le_bytes());
        b[0x90..0x92].copy_from_slice(&20u16.to_le_bytes());
        for off in (0x92..0x9c).step_by(2) {
            b[off..off + 2].copy_from_slice(&10u16.to_le_bytes());
        }
        b
    }

    #[test]
    fn gen5_status_maps_the_six_status_numbers() {
        assert_eq!(gen5_status(0.0).unwrap(), 0.0);
        assert_eq!(gen5_status(1.0).unwrap(), 64.0);
        assert_eq!(gen5_status(2.0).unwrap(), 1.0);
        assert_eq!(gen5_status(3.0).unwrap(), 32.0);
        assert_eq!(gen5_status(4.0).unwrap(), 16.0);
        assert_eq!(gen5_status(5.0).unwrap(), 8.0);
        assert_eq!(gen5_status(6.0).unwrap(), 0.0);
        assert_eq!(gen5_status(256.0).unwrap(), 0.0);
        assert_eq!(gen5_status(257.0).unwrap(), 64.0);
    }

    #[test]
    fn torn_battle_stats_are_rejected() {
        let mut d = sample(1, 25);
        assert!(battle_stats_ok(&d, false));
        d[0x89] = 1; // status word 0x100: not a status the game writes
        assert!(!battle_stats_ok(&d, false));
        let mut high = sample(1, 25);
        high[0x92..0x94].copy_from_slice(&1000u16.to_le_bytes());
        assert!(!battle_stats_ok(&high, false));
    }

    #[test]
    fn parse_mon5_reads_the_party_fields() {
        let enc = encrypt(&sample(42, 25));
        assert!(decrypt_bytes(&enc).1, "the builder makes a valid checksum");
        let out = parse_mon5(to_hex(&enc), None).unwrap().unwrap();
        assert_eq!(out["key"], "0000002a-7-9");
        assert_eq!(out["species"], 25);
        assert_eq!(out["level"], 12);
        assert_eq!(out["hp"], 5);
        assert_eq!(out["maxHp"], 20);
        assert_eq!(out["nickname"], "PIKA");
        assert_eq!(out["moves"], json!([33]));
        assert_eq!(out["gender"], "M");
        assert_eq!(out["status"], 0);
        assert_eq!(out["summary"]["nature"], 5);
    }

    #[test]
    fn read_party_core_rejects_bad_counts_and_duplicate_pids() {
        let one = encrypt(&sample(1, 25));
        let two = encrypt(&sample(2, 26));
        let mut window = vec![0u8; 8 + PK5 * 2];
        window[4..8].copy_from_slice(&2u32.to_le_bytes());
        window[8..8 + PK5].copy_from_slice(&one);
        window[8 + PK5..8 + PK5 * 2].copy_from_slice(&two);
        let party = read_party5(to_hex(&window), None).unwrap().unwrap();
        assert_eq!(party.len(), 2);
        assert_eq!(party[1]["species"], 26);
        window[4..8].copy_from_slice(&7u32.to_le_bytes());
        assert!(read_party5(to_hex(&window), None).unwrap().is_none());
        let mut dup = vec![0u8; 8 + PK5 * 2];
        dup[4..8].copy_from_slice(&2u32.to_le_bytes());
        dup[8..8 + PK5].copy_from_slice(&one);
        dup[8 + PK5..8 + PK5 * 2].copy_from_slice(&one);
        assert_eq!(read_party5(to_hex(&dup), None).unwrap().unwrap().len(), 2);
    }

    #[test]
    fn scan_finds_a_party_core_at_its_bus_address() {
        let mut ram = vec![0u8; 300];
        ram[4..8].copy_from_slice(&6u32.to_le_bytes());
        ram[8..12].copy_from_slice(&1u32.to_le_bytes());
        ram[12..12 + PK5].copy_from_slice(&encrypt(&sample(3, 27)));
        let hits = scan_party5(to_hex(&ram), None, 8.0).unwrap();
        assert_eq!(hits, vec![f64::from(0x0200_0004u32)]);
    }

    #[test]
    fn parse_mon5_reads_a_boxed_struct_past_its_end_as_js_does() {
        // A 136-byte struct has no battle-stats block: level is `undefined`, HP and status are 0.
        let mut plain = sample(21, 25);
        plain.truncate(136);
        let enc = encrypt(&plain);
        assert!(decrypt_bytes(&enc).1, "the builder makes a valid checksum");
        let out = parse_mon5(to_hex(&enc), None).unwrap().unwrap();
        assert_eq!(out["species"], 25);
        assert_eq!(out["level"], crate::port::js::undefined());
        assert_eq!(out["hp"], 0);
        assert_eq!(out["maxHp"], 0);
        assert_eq!(out["status"], 0);
    }

    #[test]
    fn key_clones_waits_one_poll_then_gives_each_clone_its_key() {
        let one = json!({"key": "k", "pid": 1, "species": 25, "hp": 10, "maxHp": 20, "level": 8, "moves": [1]});
        let two = json!({"key": "k", "pid": 1, "species": 25, "hp": 10, "maxHp": 20, "level": 8, "moves": [1]});
        let party = vec![one, two];
        let first = key_clones(party.clone(), json!({"clones": {}, "clonesPending": {}})).unwrap();
        assert!(first["party"].is_null(), "a new clone waits one read");
        assert_eq!(first["clonesPending"], json!({"k": 2}));
        let second = key_clones(
            party,
            json!({"clones": first["clones"], "clonesPending": first["clonesPending"]}),
        )
        .unwrap();
        assert_eq!(second["party"][1]["key"], "k~2");
        assert_eq!(second["clones"]["k"][1]["at"], 1);
        assert_eq!(second["clonesPending"], json!({}));
    }

    #[test]
    fn confirm_faints_leaves_a_member_without_a_key_alone() {
        let party = vec![json!({"key": "", "hp": 0, "maxHp": 20})];
        let out = confirm_faints(party, json!({"hp": {}, "zero": []}), false).unwrap();
        assert_eq!(out["party"][0]["hp"], 0);
        assert_eq!(out["hp"], json!({}));
        assert_eq!(out["zero"], json!([]));
    }

    #[test]
    fn player_party5_reads_an_empty_trainer_as_no_trainer() {
        let party = vec![json!({"key": "00000001-1-1", "species": 25})];
        let opts = json!({"lastKeys": null, "trainer": "", "demo": null});
        assert!(player_party5(party, opts).unwrap());
    }

    #[test]
    fn confirm_faints_holds_the_first_zero_and_confirms_the_second() {
        let party = vec![
            json!({"key": "k1", "hp": 0, "maxHp": 20}),
            json!({"key": "k2", "hp": 10, "maxHp": 30}),
        ];
        let first = confirm_faints(
            party.clone(),
            json!({"hp": {"k1": 15, "k2": 10}, "zero": []}),
            false,
        )
        .unwrap();
        assert_eq!(first["party"][0]["hp"], 15);
        assert_eq!(first["zero"], json!(["k1"]));
        assert_eq!(first["hp"]["k1"], 15);
        let second = confirm_faints(
            party,
            json!({"hp": first["hp"].clone(), "zero": first["zero"].clone()}),
            false,
        )
        .unwrap();
        assert_eq!(second["party"][0]["hp"], 0);
        assert_eq!(second["hp"]["k1"], 0);
        assert_eq!(second["zero"], json!(["k1"]));
    }

    fn settled_party(pairs: &[(&str, i64, i64)]) -> Vec<Value> {
        pairs
            .iter()
            .map(|(key, level, max_hp)| json!({"key": key, "level": level, "maxHp": max_hp, "hp": max_hp}))
            .collect()
    }

    #[test]
    fn settled_waits_for_a_second_read_on_a_level_change() {
        let first = settled(
            settled_party(&[("a", 11, 33)]),
            json!({"stats": null, "pending": null}),
        )
        .unwrap();
        assert_eq!(first["settled"], json!(true));
        assert_eq!(first["stats"], json!([["a", "11:33"]]));
        assert_eq!(first["pending"], Value::Null);
        // A level-up is not stored on the first read that shows it.
        let waiting = settled(
            settled_party(&[("a", 12, 33)]),
            json!({"stats": [["a", "11:33"]], "pending": null}),
        )
        .unwrap();
        assert_eq!(waiting["settled"], json!(false));
        assert_eq!(waiting["pending"], json!("a,12:33"));
        assert_eq!(
            waiting["stats"],
            json!([["a", "11:33"]]),
            "the old readings stay"
        );
        // The next read that agrees stores it and clears the pending signature.
        let confirmed = settled(
            settled_party(&[("a", 12, 33)]),
            json!({"stats": [["a", "11:33"]], "pending": "a,12:33"}),
        )
        .unwrap();
        assert_eq!(confirmed["settled"], json!(true));
        assert_eq!(confirmed["stats"], json!([["a", "12:33"]]));
        assert_eq!(confirmed["pending"], Value::Null);
    }

    #[test]
    fn settled_takes_a_hp_change_at_once() {
        // HP is not part of the signature: the team shows at once, the readings stay the same.
        let out = settled(
            settled_party(&[("a", 11, 33)]),
            json!({"stats": [["a", "11:33"]], "pending": null}),
        )
        .unwrap();
        assert_eq!(out["settled"], json!(true));
        assert_eq!(out["stats"], json!([["a", "11:33"]]));
    }

    #[test]
    fn settled_signature_follows_the_team_order() {
        let out = settled(
            settled_party(&[("b", 7, 22), ("a", 11, 33)]),
            json!({"stats": [["a", "11:33"], ["b", "7:22"]], "pending": null}),
        )
        .unwrap();
        assert_eq!(
            out["settled"],
            json!(true),
            "the same readings in another order"
        );
        assert_eq!(out["stats"], json!([["b", "7:22"], ["a", "11:33"]]));
        let changed = settled(
            settled_party(&[("b", 8, 22), ("a", 11, 33)]),
            json!({"stats": [["a", "11:33"], ["b", "7:22"]], "pending": null}),
        )
        .unwrap();
        assert_eq!(changed["pending"], json!("b,8:22,a,11:33"));
    }
}
