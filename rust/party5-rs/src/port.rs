//! The Rust port of `rust/adapter/party5.ts`, which restates souldew's Gen 5 party reading
//! (`shared/live/parse.mjs:911–1160`) and its faint confirmation (`parse.mjs:2906–2943`).
//!
//! Bytes cross as lowercase hex; tables and session state cross as plain JSON. The original readers
//! take a `read(addr, len)` closure and a mutable `state`; here one RAM window starts at the
//! PartyCore header, and `confirmFaints` takes and returns its state explicitly.
//!
//! `decrypt_bytes` and its helpers are copied from the gated `pk5-rs` port: the crates are
//! standalone, so the PK4/PK5 crypto lives here too.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};

const FAKEMON: i64 = 20000;
const PK5: usize = 220;
/// `GEN5_TRAINER + 0x14` (`parse.mjs:1284`): the trainer block's TID/SID behind the party.
const GEN5_TRAINER_TID: usize = 0x600 + 0x14;
const SHINY_ODDS: f64 = 8.0;
/// `GEN_MAX_ABILITY[5]` (`shared/monstats.mjs:14`).
const GEN5_MAX_ABILITY: i64 = 164;
/// A Gen 5 hack's own highest ability (`pkMon`, `maxAbility: 298`).
const HACK_MAX_ABILITY: i64 = 298;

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
fn summary_pk45(d: &[u8], max_ability: i64) -> Value {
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
    if max_ability > 0 {
        let tag = d[0x44] == 0x42 && d[0x45] == 0x32 && d[0x46] == 0x41 && d[0x47] == 0x01;
        let id = i64::from(d[0x15]) | if tag { i64::from(d[0x43]) << 8 } else { 0 };
        if (1..=max_ability).contains(&id) {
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
    out.insert("species".to_string(), crate::js::number(species));
    out.insert("nickname".to_string(), crate::js::utf16_string(&units));
    out.insert("isEgg".to_string(), Value::Bool(is_egg));
    out.insert("item".to_string(), Value::from(item));
    if let Some(s) = sp5 {
        out.insert("itemOwn".to_string(), Value::Bool(true));
        if item != 0
            && let Some(name) = s
                .get("items")
                .and_then(Value::as_object)
                .and_then(|o| o.get(&item.to_string()))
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
            _ => crate::js::undefined(),
        },
    );
    let ot_id = (u32::from(sid) << 16) | u32::from(tid);
    out.insert("shiny".to_string(), Value::Bool(is_shiny(pid, ot_id, odds)));
    out.insert(
        "status".to_string(),
        crate::js::number(gen5_status(f64::from(d[0x88]))?),
    );
    out.insert("level".to_string(), Value::from(d[0x8c]));
    out.insert("hp".to_string(), Value::from(u16_at(&d, 0x8e)));
    out.insert("maxHp".to_string(), Value::from(u16_at(&d, 0x90)));
    let form = d[0x40] >> 3;
    if form != 0 {
        out.insert("form".to_string(), Value::from(form));
    }
    out.insert(
        "summary".to_string(),
        summary_pk45(&d, if sp5.is_some() { HACK_MAX_ABILITY } else { 0 }),
    );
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
        field(m, "species")
            .and_then(|v| int_of(&v).map(Value::from))
            .unwrap_or(Value::Null),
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
    pid_of(a) == pid_of(b) && clone_id(a) == clone_id(b)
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
    let trainer = opts.get("trainer").and_then(Value::as_str);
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
            copy.insert("hp".to_string(), crate::js::number(hp));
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
        let Some(id) = field(m, "key").and_then(|k| k.as_str().map(str::to_string)) else {
            out.push(m.clone());
            continue;
        };
        let hp = field(m, "hp").and_then(|v| v.as_f64());
        let max_hp = field(m, "maxHp").and_then(|v| v.as_f64());
        let down = max_hp.is_some_and(|x| x > 0.0) && hp == Some(0.0);
        if !down {
            next_hp.insert(
                id,
                hp.map(crate::js::number)
                    .unwrap_or_else(crate::js::undefined),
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
        next_hp.insert(id.clone(), crate::js::number(was));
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
}
