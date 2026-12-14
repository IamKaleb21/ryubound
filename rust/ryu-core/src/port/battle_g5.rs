//! The Rust port of `rust/adapter/battleg5.ts`, which restates souldew's Gen 5 battle reading
//! (`shared/live/parse.mjs`: the battle's own structs ~2508–2552, the battle orders ~2588–2676,
//! the heap copies' selection ~2244–2286 and the assembled battle ~2358–2417).
//!
//! Ported from souldew (https://github.com/souldewapp/souldew), GPL-3.0.
//! Original file: `rust/battle-g5-rs/src/port.rs`.
//!
//! The original reads through a `read(addr, len)` closure, a mutable per-session state, the save
//! party and `LiveTables`. Here one main-RAM window crosses as lowercase hex plus the address it
//! starts at, the party copies arrive already decoded (the `party5` module), and session
//! state crosses as plain JSON. Strings, objects and numbers are `serde_json::Value`s.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

const G5MON_MAX_HP: usize = 2;
const G5MON_HP: usize = 4;
const G5MON_LEVEL: usize = 12;
/// `G5MON.pp`: the struct's pointer word sits 0x0C before its species (read at `a + PP`).
const G5MON_PP: i64 = -0x0c;
/// `-G5MON.pp`: the species' offset in the window that starts at the pointer word.
const STRUCT_O: usize = 0x0c;
const G5MON_SICK: usize = 0x10;
/// `0x0c + G5MON.sick + 0x18`: the window `gen5Struct` reads.
const STRUCT_LEN: usize = 0x0c + G5MON_SICK + 0x18;
const G5_PK: i64 = 220;

/// `gen5Status` (`parse.mjs:928`): a Gen 5 status number → the Gen 3/4 bits the app reads.
fn gen5_status(s: i64) -> i64 {
    match s & 0xff {
        1 => 0x40,
        2 => 1,
        3 => 0x20,
        4 => 0x10,
        5 => 0x08,
        _ => 0,
    }
}

/// Lowercase byte pairs → bytes. The guard already refused anything else.
fn hex_bytes(hex: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let pair = std::str::from_utf8(&bytes[i..i + 2]).unwrap_or_default();
        // INFALLIBLE: the guard let through exactly two hex digits per pair (`/^(?:[0-9a-f]{2})*$/`).
        out.push(u8::from_str_radix(pair, 16).unwrap_or(0));
        i += 2;
    }
    out
}

/// `u16le(b, o)`: a read past the end is `undefined`, which JS bitwise coercion makes 0.
fn u16_at(b: &[u8], o: usize) -> i64 {
    let lo = u32::from(b.get(o).copied().unwrap_or(0));
    let hi = u32::from(b.get(o + 1).copied().unwrap_or(0));
    i64::from(lo | (hi << 8))
}

/// `u32le(b, o)`, with the same JS coercion for a read past the end.
fn u32_at(b: &[u8], o: usize) -> i64 {
    let mut v: u32 = 0;
    for k in 0..4 {
        v |= u32::from(b.get(o + k).copied().unwrap_or(0)) << (8 * k);
    }
    i64::from(v)
}

/// souldew's `read(region, len)`: bytes inside one window, `null` outside it.
struct Window<'a> {
    ram: &'a [u8],
    base: i64,
}

impl Window<'_> {
    fn read(&self, addr: i64, len: i64) -> Option<&[u8]> {
        if len < 0 {
            return None;
        }
        let off = addr - self.base;
        if off < 0 {
            return None;
        }
        let (o, l) = (usize::try_from(off).ok()?, usize::try_from(len).ok()?);
        let end = o.checked_add(l)?;
        if end > self.ram.len() {
            return None;
        }
        Some(&self.ram[o..end])
    }
}

/// One decoded party Pokémon (`Mon5`), the fields this reader touches.
#[derive(Clone, Debug)]
struct Mon {
    key: String,
    pid: i64,
    species: i64,
    hp: i64,
    max_hp: i64,
    level: i64,
    status: i64,
    is_egg: bool,
    shiny: bool,
    moves: Vec<Value>,
    gender: Option<String>,
    form: Option<i64>,
}

/// INFALLIBLE: the guard refused a non-integer for each field, so these defaults never apply.
fn int_of(v: &Value, name: &str) -> i64 {
    v.get(name).and_then(Value::as_i64).unwrap_or(0)
}

fn mon_of(v: &Value) -> Mon {
    Mon {
        key: v
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        pid: int_of(v, "pid"),
        species: int_of(v, "species"),
        hp: int_of(v, "hp"),
        max_hp: int_of(v, "maxHp"),
        level: int_of(v, "level"),
        status: int_of(v, "status"),
        is_egg: v.get("isEgg").and_then(Value::as_bool).unwrap_or(false),
        shiny: v.get("shiny").and_then(Value::as_bool).unwrap_or(false),
        moves: v
            .get("moves")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        gender: v.get("gender").and_then(Value::as_str).map(str::to_string),
        form: v.get("form").and_then(Value::as_i64),
    }
}

/// A JSON mon list in order (a missing/unknown field is the guard's job, never this port's).
fn mons_of(list: &[Value]) -> Vec<Mon> {
    list.iter().map(mon_of).collect()
}

/// Port of `battle5Status` (`rust/adapter/battleg5.ts`).
pub fn battle5_status(hex: String) -> Result<Option<f64>, String> {
    let b = hex_bytes(&hex);
    let o = STRUCT_O;
    let mut set: Vec<i64> = Vec::new();
    for k in 1..=5 {
        if u32_at(&b, o + G5MON_SICK + k * 4) != 0 {
            set.push(k as i64);
        }
    }
    if set.len() > 1 {
        return Ok(None);
    }
    Ok(Some(gen5_status(set.first().copied().unwrap_or(0)) as f64))
}

#[derive(Clone, Debug)]
struct StructNoAddrs {
    hp: i64,
    max_hp: i64,
    status: Option<i64>,
}

#[derive(Clone, Debug)]
struct Struct5 {
    hp: i64,
    max_hp: i64,
    status: Option<i64>,
    addrs: Vec<i64>,
}

/// `gen5Sick` on a struct window whose offset is already known.
fn gen5_sick(b: &[u8], o: usize) -> Option<i64> {
    let mut set: Vec<i64> = Vec::new();
    for k in 1..=5 {
        if u32_at(b, o + G5MON_SICK + k * 4) != 0 {
            set.push(k as i64);
        }
    }
    if set.len() > 1 {
        return None;
    }
    Some(gen5_status(set.first().copied().unwrap_or(0)))
}

/// `gen5Struct` (`parse.mjs:2536`): one battle struct at `a`, told by its PID read through `pp`.
fn gen5_struct(w: &Window<'_>, a: i64, m: &Mon, copies: &[(i64, i64)]) -> Option<StructNoAddrs> {
    let b = w.read(a + G5MON_PP, STRUCT_LEN as i64)?;
    let o = STRUCT_O;
    let max_hp = u16_at(b, o + G5MON_MAX_HP);
    let hp = u16_at(b, o + G5MON_HP);
    let level = i64::from(*b.get(o + G5MON_LEVEL)?);
    if u16_at(b, o) != m.species
        || max_hp == 0
        || max_hp > 999
        || hp > max_hp
        || !(1..=100).contains(&level)
    {
        return None;
    }
    let pp = u32_at(b, 0);
    let mut in_copy = false;
    for (c, n) in copies {
        let off = pp - c - 8;
        if off >= 0 && off % G5_PK == 0 && off / G5_PK < *n {
            in_copy = true;
        }
    }
    if !in_copy {
        return None;
    }
    let pid = w.read(pp, 4)?;
    if u32_at(pid, 0) != m.pid {
        return None;
    }
    Some(StructNoAddrs {
        hp,
        max_hp,
        status: gen5_sick(b, o),
    })
}

fn cache_get(cache: &[(i64, Vec<i64>)], pid: i64) -> Vec<i64> {
    cache
        .iter()
        .find(|(p, _)| *p == pid)
        .map(|(_, a)| a.clone())
        .unwrap_or_default()
}

fn cache_set(cache: &mut Vec<(i64, Vec<i64>)>, pid: i64, addrs: Vec<i64>) {
    if let Some(e) = cache.iter_mut().find(|(p, _)| *p == pid) {
        e.1 = addrs;
    } else {
        cache.push((pid, addrs));
    }
}

fn out_set(out: &mut Vec<(i64, Struct5)>, pid: i64, x: Struct5) {
    if let Some(e) = out.iter_mut().find(|(p, _)| *p == pid) {
        e.1 = x;
    } else {
        out.push((pid, x));
    }
}

/// Port of `battle5Structs` (`rust/adapter/battleg5.ts`): `gen5Structs`, the battle's structs by PID.
pub fn battle5_structs(
    heap_hex: String,
    base: f64,
    mons: Vec<Value>,
    copies: Vec<Value>,
    prev: Option<Value>,
    scan: bool,
) -> Result<Value, String> {
    let heap = hex_bytes(&heap_hex);
    let base = base as i64;
    let w = Window { ram: &heap, base };
    let party = mons_of(&mons);
    let copies: Vec<(i64, i64)> = copies
        .iter()
        .filter_map(|c| {
            let a = c.get(0)?.as_i64()?;
            let n = c.get(1)?.as_i64()?;
            Some((a, n))
        })
        .collect();
    let mut cache: Vec<(i64, Vec<i64>)> = prev
        .as_ref()
        .and_then(|p| p.get("byPid"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let pid = e.get(0)?.as_i64()?;
                    let addrs: Vec<i64> = e
                        .get(1)?
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_i64)
                        .collect();
                    Some((pid, addrs))
                })
                .collect()
        })
        .unwrap_or_default();

    let want = &party;
    let mut out: Vec<(i64, Struct5)> = Vec::new();
    let mut missing: Vec<usize> = Vec::new();
    for (i, m) in want.iter().enumerate() {
        let mut ok: Vec<(i64, StructNoAddrs)> = Vec::new();
        for a in cache_get(&cache, m.pid) {
            if let Some(x) = gen5_struct(&w, a, m, &copies) {
                ok.push((a, x));
            }
        }
        if let Some(first) = ok.first() {
            out_set(
                &mut out,
                m.pid,
                Struct5 {
                    hp: first.1.hp,
                    max_hp: first.1.max_hp,
                    status: first.1.status,
                    addrs: ok.iter().map(|(a, _)| *a).collect(),
                },
            );
        }
        if ok.is_empty() {
            missing.push(i);
        }
    }
    if !missing.is_empty() && !copies.is_empty() && scan {
        let mut by_species: Vec<(i64, Vec<usize>)> = Vec::new();
        for &i in &missing {
            let sp = want[i].species;
            if let Some(e) = by_species.iter_mut().find(|(s, _)| *s == sp) {
                e.1.push(i);
            } else {
                by_species.push((sp, vec![i]));
            }
        }
        let mut found: Vec<(i64, Vec<i64>)> = Vec::new();
        for &i in &missing {
            if !found.iter().any(|(p, _)| *p == want[i].pid) {
                found.push((want[i].pid, Vec::new()));
            }
        }
        let mut o = 0x0c;
        while o + 14 <= heap.len() {
            let sp = u16_at(&heap, o);
            if let Some((_, ms)) = by_species.iter().find(|(s, _)| *s == sp)
                && u16_at(&heap, o + G5MON_HP) <= u16_at(&heap, o + G5MON_MAX_HP)
                && u16_at(&heap, o + G5MON_MAX_HP) <= 999
            {
                for &i in ms {
                    let m = &want[i];
                    if gen5_struct(&w, base + o as i64, m, &copies).is_some()
                        && let Some((_, list)) = found.iter_mut().find(|(p, _)| *p == m.pid)
                    {
                        list.push(base + o as i64);
                    }
                }
            }
            o += 2;
        }
        for &i in &missing {
            let m = &want[i];
            let addrs: Vec<i64> = found
                .iter()
                .find(|(p, _)| *p == m.pid)
                .map(|(_, l)| l.iter().take(4).copied().collect())
                .unwrap_or_default();
            cache_set(&mut cache, m.pid, addrs);
            let mut ok = false;
            for a in cache_get(&cache, m.pid) {
                if gen5_struct(&w, a, m, &copies).is_some() {
                    ok = true;
                }
            }
            if ok {
                let mut got: Vec<(i64, StructNoAddrs)> = Vec::new();
                for a in cache_get(&cache, m.pid) {
                    if let Some(x) = gen5_struct(&w, a, m, &copies) {
                        got.push((a, x));
                    }
                }
                if let Some(first) = got.first() {
                    out_set(
                        &mut out,
                        m.pid,
                        Struct5 {
                            hp: first.1.hp,
                            max_hp: first.1.max_hp,
                            status: first.1.status,
                            addrs: got.iter().map(|(a, _)| *a).collect(),
                        },
                    );
                }
            }
        }
        while cache.len() > 32 {
            cache.remove(0);
        }
    }

    let structs: Vec<Value> = out
        .iter()
        .map(|(pid, s)| {
            json!([
                pid,
                {
                    "hp": s.hp,
                    "maxHp": s.max_hp,
                    "status": s.status.map(Value::from).unwrap_or(Value::Null),
                    "addrs": s.addrs,
                }
            ])
        })
        .collect();
    let by_pid: Vec<Value> = cache
        .iter()
        .map(|(pid, addrs)| json!([pid, addrs]))
        .collect();
    Ok(json!({ "structs": structs, "byPid": by_pid }))
}

fn str_field(v: &Value, name: &str) -> String {
    v.get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn copy_key(addr: i64, mons: &[Mon]) -> String {
    let body: Vec<String> = mons.iter().map(|m| format!("{}:{}", m.pid, m.hp)).collect();
    format!("{addr}#{}", body.join(","))
}

fn is_demo_wild(species: i64) -> bool {
    matches!(species, 504 | 506 | 509)
}

fn is_demo_tutor(species: i64) -> bool {
    matches!(species, 572 | 506)
}

/// `catchingDemo` (`parse.mjs:2460`) for the Gen 5 row.
fn catching_demo(foreign: &[Vec<Mon>], demo: bool) -> Option<Value> {
    if !demo {
        return None;
    }
    let ones: Vec<&Mon> = foreign
        .iter()
        .filter(|mons| mons.len() == 1)
        .map(|mons| &mons[0])
        .collect();
    if ones.len() < 2 {
        return None;
    }
    let wild_idx = ones
        .iter()
        .position(|m| m.level == 2 && is_demo_wild(m.species))?;
    let tutor_idx = (0..ones.len())
        .find(|&i| i != wild_idx && ones[i].level >= 5 && is_demo_tutor(ones[i].species))?;
    let wild = ones[wild_idx];
    let tutor = ones[tutor_idx];
    let every = foreign
        .iter()
        .all(|mons| mons.len() == 1 && (mons[0].pid == wild.pid || mons[0].pid == tutor.pid));
    if !every {
        return None;
    }
    Some(json!({
        "species": wild.species,
        "level": wild.level,
        "hp": wild.hp,
        "maxHp": wild.max_hp,
        "shiny": wild.shiny,
        "moves": wild.moves,
    }))
}

/// Port of `battle5Enemy` (`rust/adapter/battleg5.ts`): the opponent selection of `battleDS`.
pub fn battle5_enemy(
    party: Vec<Value>,
    copies: Vec<Value>,
    prev: Option<Value>,
    demo: bool,
) -> Result<Value, String> {
    let party = mons_of(&party);
    let copies: Vec<(i64, Vec<Value>, Vec<Mon>)> = copies
        .iter()
        .filter_map(|c| {
            let addr = c.get("addr")?.as_i64()?;
            let values = c.get("mons")?.as_array()?.clone();
            let mons = values.iter().map(mon_of).collect();
            Some((addr, values, mons))
        })
        .collect();
    let mut seen: Vec<(i64, String)> = prev
        .as_ref()
        .and_then(|p| p.get("seen"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|e| Some((e.get(0)?.as_i64()?, e.get(1)?.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let mut stale: Vec<String> = Vec::new();
    if let Some(list) = prev
        .as_ref()
        .and_then(|p| p.get("stale"))
        .and_then(Value::as_array)
    {
        for s in list.iter().filter_map(Value::as_str) {
            if !stale.iter().any(|x| x == s) {
                stale.push(s.to_string());
            }
        }
    }
    let ours = |m: &Mon| {
        party
            .iter()
            .any(|p| p.pid == m.pid && p.species == m.species)
    };
    let mut mine: Option<(i64, Vec<Value>, bool, i64)> = None;
    let mut enemy: Option<(i64, Vec<Value>, i64, String, bool)> = None;
    let mut kept: Vec<(i64, i64)> = Vec::new();
    let mut foreign: Vec<Vec<Mon>> = Vec::new();
    for (addr, values, mons) in &copies {
        let ck = copy_key(*addr, mons);
        if stale.contains(&ck) {
            continue;
        }
        kept.push((*addr, mons.len() as i64));
        if !seen.iter().any(|(a, _)| a == addr) {
            seen.push((*addr, ck.clone()));
        }
        let changed = seen
            .iter()
            .find(|(a, _)| a == addr)
            .map(|(_, k)| k != &ck)
            .unwrap_or(false);
        if mons.iter().all(ours) {
            let diff = mons.iter().any(|m| {
                party
                    .iter()
                    .find(|p| p.pid == m.pid)
                    .map(|p| p.hp != m.hp)
                    .unwrap_or(false)
            });
            let rank = i64::from(changed) * 2 + i64::from(diff);
            if mine.as_ref().is_none_or(|(_, _, _, r)| rank >= *r) {
                mine = Some((*addr, values.clone(), diff, rank));
            }
        } else if !mons.iter().any(ours) {
            foreign.push(mons.clone());
            let hp: i64 = mons.iter().map(|m| m.hp).sum();
            let lone = mons.len() == 1 && mons[0].key.ends_with("-0-0");
            let sig: Vec<String> = mons.iter().map(|m| m.pid.to_string()).collect();
            let sig = sig.join(",");
            let replace = match &enemy {
                None => true,
                Some((_, _, old_hp, old_sig, old_lone)) => {
                    (*old_lone && !lone) || (*old_lone == lone && *old_sig == sig && hp < *old_hp)
                }
            };
            if replace {
                enemy = Some((*addr, values.clone(), hp, sig, lone));
            }
        }
    }
    let demo_pick = if mine.as_ref().map(|(_, _, _, r)| *r).unwrap_or(0) == 0 && demo {
        catching_demo(&foreign, demo)
    } else {
        None
    };
    let mine_json = mine.map(|(addr, mons, diff, rank)| {
        json!({
            "addr": addr,
            "mons": Value::Array(mons),
            "diff": diff,
            "rank": rank,
        })
    });
    let enemy_json = enemy.map(|(addr, mons, hp, sig, lone)| {
        json!({
            "addr": addr,
            "mons": Value::Array(mons),
            "hp": hp,
            "sig": sig,
            "lone": lone,
        })
    });
    let seen_json: Vec<Value> = seen.iter().map(|(a, k)| json!([a, k])).collect();
    Ok(json!({
        "mine": mine_json.unwrap_or(Value::Null),
        "enemy": enemy_json.unwrap_or(Value::Null),
        "copies": kept.iter().map(|(a, n)| json!([a, n])).collect::<Vec<_>>(),
        "seen": seen_json,
        "stale": stale,
        "demo": demo_pick.unwrap_or(Value::Null),
    }))
}

/// `gen5Orders`'s state (`state[key]`), as plain data.
#[derive(Clone, Debug)]
struct OrderState {
    pids: String,
    arrays: Vec<i64>,
    last: Option<i64>,
    order: Option<Vec<i64>>,
}

fn order_state_of(v: &Value) -> OrderState {
    OrderState {
        pids: str_field(v, "pids"),
        arrays: v
            .get("arrays")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default(),
        last: v.get("last").and_then(Value::as_i64),
        order: v
            .get("order")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_i64).collect()),
    }
}

fn order_state_json(o: &OrderState) -> Value {
    let mut m = Map::new();
    m.insert("pids".into(), Value::from(o.pids.clone()));
    m.insert(
        "arrays".into(),
        Value::Array(o.arrays.iter().map(|a| Value::from(*a)).collect()),
    );
    m.insert(
        "last".into(),
        o.last.map(Value::from).unwrap_or(Value::Null),
    );
    if let Some(order) = &o.order {
        m.insert(
            "order".into(),
            Value::Array(order.iter().map(|i| Value::from(*i)).collect()),
        );
    }
    Value::Object(m)
}

/// `gen5Orders` (`parse.mjs:2603–2640`): the battle's pointer arrays of one team, read as indexes.
fn gen5_orders(
    w: &Window<'_>,
    team: &[Mon],
    structs: &[(i64, Struct5)],
    prev: Option<&OrderState>,
    scan: bool,
) -> (Option<OrderState>, Vec<Option<Vec<i64>>>) {
    let n = team.len() as i64;
    let mut ptrs: Vec<(i64, i64)> = Vec::new();
    for (i, m) in team.iter().enumerate() {
        if let Some((_, s)) = structs.iter().find(|(p, _)| *p == m.pid) {
            for a in &s.addrs {
                // (the pointer arrays hold the struct's `pp` word, 0x0C before its species)
                let ptr = a - 0x0c;
                if let Some(e) = ptrs.iter_mut().find(|(p, _)| *p == ptr) {
                    e.1 = i as i64;
                } else {
                    ptrs.push((ptr, i as i64));
                }
            }
        }
    }
    let pids: Vec<String> = team.iter().map(|m| m.pid.to_string()).collect();
    let pids = pids.join(",");
    let order_at = |addr: i64| -> Option<Vec<i64>> {
        let b = w.read(addr, n * 4)?;
        let mut order: Vec<i64> = Vec::new();
        for k in 0..n as usize {
            let i = ptrs
                .iter()
                .find(|(p, _)| *p == u32_at(b, k * 4))
                .map(|(_, i)| *i)?;
            if order.contains(&i) {
                return None;
            }
            order.push(i);
        }
        Some(order)
    };
    let mut o: Option<OrderState> = prev.map(|p| OrderState {
        pids: p.pids.clone(),
        arrays: p.arrays.clone(),
        last: p.last,
        order: p.order.clone(),
    });
    let mut list: Vec<Option<Vec<i64>>> = match &o {
        Some(o) if o.pids == pids => o.arrays.iter().map(|a| order_at(*a)).collect(),
        _ => Vec::new(),
    };
    if list.is_empty() || list.iter().any(Option::is_none) {
        if !scan && o.is_some() {
            return (o, Vec::new());
        }
        let last = o.as_ref().filter(|p| p.pids == pids).and_then(|p| p.last);
        o = Some(OrderState {
            pids: pids.clone(),
            arrays: Vec::new(),
            last,
            order: None,
        });
        if (ptrs.len() as i64) < n {
            return (o, Vec::new());
        }
        let size = (n * 4).max(0) as usize;
        let mut x = 0usize;
        while x + size <= w.ram.len() && o.as_ref().map(|s| s.arrays.len()).unwrap_or(0) < 8 {
            if ptrs.iter().any(|(p, _)| *p == u32_at(w.ram, x)) {
                let mut seen: Vec<i64> = Vec::new();
                for k in 0..n as usize {
                    if let Some((_, i)) = ptrs.iter().find(|(p, _)| *p == u32_at(w.ram, x + k * 4))
                    {
                        seen.push(*i);
                    } else {
                        seen.push(i64::MIN);
                    }
                }
                let distinct: Vec<i64> = {
                    let mut d: Vec<i64> = Vec::new();
                    for i in &seen {
                        if !d.contains(i) {
                            d.push(*i);
                        }
                    }
                    d
                };
                if distinct.len() as i64 == n
                    && !distinct.contains(&i64::MIN)
                    && let Some(s) = o.as_mut()
                {
                    s.arrays.push(w.base + x as i64);
                }
            }
            x += 4;
        }
        let arrays = o.as_ref().map(|s| s.arrays.clone()).unwrap_or_default();
        list = arrays.iter().map(|a| order_at(*a)).collect();
        list = list.into_iter().flatten().map(Some).collect();
    }
    (o, list)
}

fn hps_of(structs: &[(i64, Struct5)]) -> Vec<(i64, i64)> {
    structs.iter().map(|(pid, s)| (*pid, s.hp)).collect()
}

fn hp_of(hps: &[(i64, i64)], m: &Mon) -> i64 {
    hps.iter()
        .find(|(p, _)| *p == m.pid)
        .map(|(_, h)| *h)
        .unwrap_or(m.hp)
}

/// Port of `battle5Fight` (`rust/adapter/battleg5.ts`): the Gen 5 battle as `battleDS` assembles it.
#[expect(
    clippy::too_many_arguments,
    reason = "the JS export takes nine arguments; the port keeps its signature"
)]
pub fn battle5_fight(
    heap_hex: String,
    base: f64,
    party: Vec<Value>,
    enemy_mons: Vec<Value>,
    mine_mons: Option<Vec<Value>>,
    _copies: Vec<Value>,
    structs: Vec<Value>,
    prev: Option<Value>,
    scan: bool,
) -> Result<Value, String> {
    let heap = hex_bytes(&heap_hex);
    let w = Window {
        ram: &heap,
        base: base as i64,
    };
    let party = mons_of(&party);
    let enemy_mons = mons_of(&enemy_mons);
    let mine_mons = mine_mons.as_deref().map(mons_of);
    let structs: Vec<(i64, Struct5)> = structs
        .iter()
        .filter_map(|s| {
            let pid = s.get(0)?.as_i64()?;
            let x = s.get(1)?;
            Some((
                pid,
                Struct5 {
                    hp: x.get("hp")?.as_i64()?,
                    max_hp: x.get("maxHp")?.as_i64()?,
                    status: x.get("status").and_then(Value::as_i64),
                    addrs: x
                        .get("addrs")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_i64).collect())
                        .unwrap_or_default(),
                },
            ))
        })
        .collect();
    let prev_active = prev
        .as_ref()
        .and_then(|p| p.get("active"))
        .filter(|v| v.is_object())
        .map(order_state_of);
    let prev_foe = prev
        .as_ref()
        .and_then(|p| p.get("foe"))
        .filter(|v| v.is_object())
        .map(order_state_of);
    let hps = hps_of(&structs);

    let mut foe_state = prev_foe.clone();
    let mut fi: Option<usize> = None;
    if enemy_mons.len() >= 2 {
        let (o, list) = gen5_orders(&w, &enemy_mons, &structs, prev_foe.as_ref(), scan);
        foe_state = o;
        if list.is_empty() {
            fi = foe_state
                .as_ref()
                .and_then(|s| s.last)
                .and_then(|i| usize::try_from(i).ok());
        } else if let Some(state) = foe_state.as_mut() {
            let moved = list
                .iter()
                .flatten()
                .find(|order| order.iter().enumerate().any(|(k, i)| *i != k as i64))
                .cloned();
            state.order = Some(
                moved
                    .clone()
                    .unwrap_or_else(|| list[0].clone().unwrap_or_default()),
            );
            let mut out = moved.as_ref().and_then(|m| m.first().copied()).unwrap_or(0);
            if let Some(m) = usize::try_from(out).ok().and_then(|i| enemy_mons.get(i))
                && hp_of(&hps, m) == 0
            {
                let up: Vec<usize> = enemy_mons
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| hp_of(&hps, x) > 0)
                    .map(|(i, _)| i)
                    .collect();
                if up.len() == 1 {
                    out = up[0] as i64;
                }
            }
            state.last = Some(out);
            fi = usize::try_from(out).ok();
        }
    }
    let foe = fi
        .and_then(|i| enemy_mons.get(i))
        .or_else(|| enemy_mons.iter().find(|m| hp_of(&hps, m) > 0))
        .or_else(|| enemy_mons.first());
    let Some(foe) = foe else {
        let orders = json!({
            "active": prev_active.as_ref().map(order_state_json).unwrap_or(Value::Null),
            "foe": foe_state.as_ref().map(order_state_json).unwrap_or(Value::Null),
        });
        return Ok(json!({ "fight": Value::Null, "orders": orders }));
    };

    let mut active_state = prev_active.clone();
    let mut g5: Option<usize> = None;
    if party.len() < 2 {
        g5 = if party.len() == 1 { Some(0) } else { None };
    } else {
        let (o, list) = gen5_orders(&w, &party, &structs, prev_active.as_ref(), scan);
        active_state = o;
        if list.is_empty() {
            g5 = active_state
                .as_ref()
                .and_then(|s| s.last)
                .and_then(|i| usize::try_from(i).ok());
        } else if let Some(state) = active_state.as_mut() {
            let moved = list
                .iter()
                .flatten()
                .find(|order| order.iter().enumerate().any(|(k, i)| *i != k as i64))
                .cloned();
            let lead = party.iter().position(|m| !m.is_egg && hp_of(&hps, m) > 0);
            let last = match moved {
                Some(ref m) => m.first().copied().unwrap_or(0),
                None => {
                    if party[0].is_egg || hp_of(&hps, &party[0]) == 0 {
                        lead.map(|i| i as i64).unwrap_or(0)
                    } else {
                        0
                    }
                }
            };
            state.last = Some(last);
            g5 = usize::try_from(last).ok();
        }
    }
    let real = g5.and_then(|i| party.get(i)).map(|m| m.pid);
    let mut by_pid: Vec<(i64, &Mon)> = Vec::new();
    for m in mine_mons.as_deref().unwrap_or(&party) {
        if let Some(e) = by_pid.iter_mut().find(|(p, _)| *p == m.pid) {
            e.1 = m;
        } else {
            by_pid.push((m.pid, m));
        }
    }
    let standing = |m: &Mon| {
        let seen = by_pid.iter().find(|(p, _)| *p == m.pid).map(|(_, x)| *x);
        hp_of(&hps, seen.unwrap_or(m)) > 0
    };
    let real_truthy = real.is_some_and(|r| r != 0);
    let hit = party
        .iter()
        .position(|m| Some(m.pid) == real && (real_truthy || standing(m)));
    let index = if mine_mons.is_some() || real_truthy {
        match hit {
            Some(i) => Some(i),
            None => party.iter().position(standing).or(Some(0)),
        }
    } else {
        None
    };
    let cur = index.and_then(|i| party.get(i)).map(|m| {
        by_pid
            .iter()
            .find(|(p, _)| *p == m.pid)
            .map(|(_, x)| *x)
            .unwrap_or(m)
    });
    let mut active = cur.map(|m| json!({ "index": index.unwrap_or(0), "hp": m.hp, "maxHp": m.max_hp, "status": m.status }));
    let foe_hp = hps.iter().find(|(p, _)| *p == foe.pid).map(|(_, h)| *h);
    if let Some(i) = index
        && let Some(m) = party.get(i)
        && let Some((_, sh)) = hps.iter().find(|(p, _)| *p == m.pid)
    {
        let status = active
            .as_ref()
            .and_then(|a| a.get("status"))
            .and_then(Value::as_i64)
            .unwrap_or(m.status);
        active = Some(json!({
            "index": i,
            "hp": (*sh).min(m.max_hp),
            "maxHp": m.max_hp,
            "status": status,
        }));
    }
    let status = structs
        .iter()
        .find(|(p, _)| *p == foe.pid)
        .and_then(|(_, s)| s.status);
    let tid = party.first().and_then(|m| key_part(&m.key, 1));
    let foe_tid = key_part(&foe.key, 1);
    let mut enemy = Map::new();
    enemy.insert("species".into(), Value::from(foe.species));
    enemy.insert("shiny".into(), Value::from(foe.shiny));
    enemy.insert("moves".into(), Value::Array(foe.moves.clone()));
    if let Some(f) = foe.form.filter(|f| *f != 0) {
        enemy.insert("form".into(), Value::from(f));
    }
    enemy.insert(
        "gender".into(),
        foe.gender.clone().map(Value::from).unwrap_or(Value::Null),
    );
    enemy.insert("level".into(), Value::from(foe.level));
    enemy.insert("hp".into(), Value::from(foe_hp.unwrap_or(foe.hp)));
    enemy.insert("maxHp".into(), Value::from(foe.max_hp));
    if let Some(s) = status {
        enemy.insert("status".into(), Value::from(s));
    }
    let mut copied: Vec<Value> = by_pid
        .iter()
        .map(|(_, m)| {
            json!({
                "pid": m.pid,
                "hp": m.hp,
                "maxHp": m.max_hp,
                "status": m.status,
            })
        })
        .collect();
    if !hps.is_empty() {
        copied = copied
            .into_iter()
            .map(|mut v| {
                let pid = v.get("pid").and_then(Value::as_i64).unwrap_or(0);
                if let Some((_, hp)) = hps.iter().find(|(p, _)| *p == pid)
                    && let Some(o) = v.as_object_mut()
                {
                    o.insert("hp".into(), Value::from(*hp));
                }
                v
            })
            .collect();
    }
    let fight = json!({
        "kind": if enemy_mons.len() > 1 || foe_tid != tid { "trainer" } else { "wild" },
        "enemy": Value::Object(enemy),
        "active": active.unwrap_or(Value::Null),
        "party": copied,
    });
    let orders = json!({
        "active": active_state.as_ref().map(order_state_json).unwrap_or(Value::Null),
        "foe": foe_state.as_ref().map(order_state_json).unwrap_or(Value::Null),
    });
    Ok(json!({ "fight": fight, "orders": orders }))
}

/// `s.split('-')[index]`, `None` when the key is shorter.
fn key_part(s: &str, index: usize) -> Option<&str> {
    s.split('-').nth(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_word(hex: &str) -> Option<f64> {
        battle5_status(hex.to_string()).expect("read")
    }

    fn struct_window(conditions: &[usize]) -> String {
        let mut b = [0u8; STRUCT_LEN];
        for k in conditions {
            b[STRUCT_O + G5MON_SICK + k * 4] = 1;
        }
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn one_condition_reads_as_its_bits() {
        assert_eq!(status_word(&struct_window(&[])), Some(0.0));
        assert_eq!(
            status_word(&struct_window(&[1])),
            Some(0x40 as f64),
            "paralysis"
        );
        assert_eq!(status_word(&struct_window(&[2])), Some(1.0), "sleep");
        assert_eq!(status_word(&struct_window(&[4])), Some(0x10 as f64), "burn");
    }

    #[test]
    fn more_than_one_condition_is_no_status() {
        assert_eq!(status_word(&struct_window(&[1, 2])), None);
    }

    #[test]
    fn a_struct_needs_a_pointer_into_one_of_the_copies() {
        // A window with one struct for pid 7 at 0x40, its pp word at 0x34 pointing at copy + 8.
        let mut heap = vec![0u8; 0x2000];
        let base = 0x0220_0000i64;
        let copy = 0x0220_1000i64;
        let mut b = |o: usize, v: u16| {
            heap[o] = (v & 0xff) as u8;
            heap[o + 1] = (v >> 8) as u8;
        };
        b(0x40, 25); // species
        b(0x42, 40); // maxHp
        b(0x44, 17); // hp
        heap[0x4c] = 30; // level
        heap[0x34..0x38].copy_from_slice(&((copy + 8) as u32).to_le_bytes());
        heap[(copy - base) as usize + 8..(copy - base) as usize + 12]
            .copy_from_slice(&7u32.to_le_bytes());
        let hex: String = heap.iter().map(|x| format!("{x:02x}")).collect();
        let mon = json!({ "key": "7-1-2", "pid": 7, "species": 25, "level": 30, "hp": 17, "maxHp": 40,
                          "status": 0, "shiny": false, "isEgg": false, "moves": [] });
        let out = battle5_structs(
            hex.clone(),
            base as f64,
            vec![mon.clone()],
            vec![json!([copy, 1])],
            None,
            true,
        )
        .expect("read");
        assert_eq!(out["structs"][0][0], json!(7));
        assert_eq!(out["structs"][0][1]["hp"], json!(17));
        // The same window with another copy count: the pointer no longer leads into a 1-mon copy.
        let out = battle5_structs(
            hex,
            base as f64,
            vec![mon],
            vec![json!([copy, 0])],
            None,
            true,
        )
        .expect("read");
        assert_eq!(out["structs"], json!([]));
    }
}
