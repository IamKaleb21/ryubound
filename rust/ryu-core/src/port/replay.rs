//! Replays the recorded rust-anything cases (`tests/cases/*.jsonl`) through the folded ports.
//!
//! The recording (`rust-anything record`) captured the JS adapter's exported functions, which
//! were the `.guard.ts` checks followed by the port. The guards' `TypeError`s are recorded cases
//! too, so their checks are translated here for the replay; the port functions stay as ported.
//! Arguments cross as the JSON the generated bindings received (`js::from_json`), and results are
//! compared exactly as `rust-anything diff` compared them with `comparison: exact` and
//! `messages: false`: values by canonical JS JSON (key order kept, numbers exact), errors by class
//! only (`TypeError`, ...), never a Rust panic.

use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::Value;

use super::{battle5, battle_g5, js, party5};

const MAX_HEX: usize = 2 * 1024 * 1024;
const BUILT_IN_ERRORS: [&str; 8] = [
    "Error",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "ReferenceError",
    "URIError",
    "EvalError",
    "AggregateError",
];

// ---- cases and comparison -------------------------------------------------------------------

fn load_cases(file: &str, expected: usize) -> Vec<Value> {
    let path = format!("{}/tests/cases/{file}.jsonl", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let cases: Vec<Value> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| panic!("parse {file}.jsonl: {e}"))
        })
        .collect();
    assert_eq!(cases.len(), expected, "{file}.jsonl case count");
    cases
}

/// What `rust-anything diff` compared: `JSON.stringify(canon(value))` with object key order kept
/// (`ignore_key_order: false`) and numbers as JS writes them.
fn canon(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            js::number_to_string(n.as_f64().expect("a JSON number is an f64 in JS"))
        }
        Value::String(s) => serde_json::to_string(s).expect("a JSON string serializes"),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canon).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).expect("a JSON key serializes"),
                        canon(v)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

fn same(a: &Value, b: &Value) -> bool {
    canon(a) == canon(b)
}

/// The class `index.cjs`'s `jsError` gives a port's error string: a `"Type: text"` prefix is that
/// class, anything else is a plain `Error`.
fn error_class(error: &str) -> &str {
    BUILT_IN_ERRORS
        .iter()
        .copied()
        .find(|name| error.starts_with(&format!("{name}: ")))
        .unwrap_or("Error")
}

fn error_class_ok(want: Option<&str>, got: &str) -> bool {
    let Some(want) = want else { return true };
    if BUILT_IN_ERRORS.contains(&want) {
        got == want
    } else {
        got == "Error" || got == want
    }
}

type Dispatch = fn(&str, &[Value]) -> Option<Result<Value, String>>;

fn run_cases(file: &str, expected: usize, dispatch: Dispatch) {
    let cases = load_cases(file, expected);
    let mut failures = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let name = case["fn"].as_str().unwrap_or("<missing fn>");
        let args = case["args"].as_array().cloned().unwrap_or_default();
        // The recording compares argument mutation and stdout when `post` is set; Rust takes
        // owned arguments and prints nothing, so a case that expects such effects is unsupported.
        if !case.get("post").and_then(Value::as_bool).unwrap_or(false)
            || case.get("args_after").is_some()
            || case.get("stdout").is_some()
        {
            failures.push(format!(
                "#{} {name}: unsupported post-call expectation",
                index + 1
            ));
            continue;
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| dispatch(name, &args)));
        let result = match outcome {
            Err(_) => {
                failures.push(format!("#{} {name}: Rust panic", index + 1));
                continue;
            }
            Ok(None) => {
                failures.push(format!("#{} {name}: unknown export", index + 1));
                continue;
            }
            Ok(Some(result)) => result,
        };
        if let Some(expected_error) = case.get("error") {
            let wanted = case.get("error_type").and_then(Value::as_str);
            match result {
                Err(error) => {
                    let class = error_class(&error);
                    if error.starts_with("Rust panic:") || !error_class_ok(wanted, class) {
                        failures.push(format!(
                            "#{} {name}: expected {} error, got {class}: {error}",
                            index + 1,
                            wanted.unwrap_or("<any>")
                        ));
                    }
                }
                Ok(value) => failures.push(format!(
                    "#{} {name}: expected {} error {}, got {}",
                    index + 1,
                    wanted.unwrap_or("<any>"),
                    expected_error,
                    canon(&value)
                )),
            }
        } else {
            let expected_ok = case
                .get("ok")
                .unwrap_or_else(|| panic!("#{} {name}: case has neither ok nor error", index + 1));
            match result {
                Ok(value) => {
                    if !same(expected_ok, &value) {
                        failures.push(format!(
                            "#{} {name}: expected {}, got {}",
                            index + 1,
                            canon(expected_ok),
                            canon(&value)
                        ));
                    }
                }
                Err(error) => failures.push(format!(
                    "#{} {name}: expected {}, got error: {error}",
                    index + 1,
                    canon(expected_ok)
                )),
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{file}: {} of {expected} cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---- JSON-in/JSON-out entry points, from the generated `lib.rs` without its JS layer --------
//
// These mirror the bodies of the generated `lib.rs` export functions: raw arguments are the JS
// primitives; structured arguments arrive as the JSON text `index.cjs` passed to the native
// String parameter, decoded by `js::from_json`; structured results go through `js::to_json`.

const NULL: Value = Value::Null;

fn arg(args: &[Value], i: usize) -> &Value {
    args.get(i).unwrap_or(&NULL)
}

fn raw_string(args: &[Value], i: usize) -> Result<String, String> {
    arg(args, i)
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("TypeError: argument {} is not a string", i + 1))
}

fn raw_number(args: &[Value], i: usize) -> Result<f64, String> {
    arg(args, i)
        .as_f64()
        .ok_or_else(|| format!("TypeError: argument {} is not a number", i + 1))
}

fn raw_bool(args: &[Value], i: usize) -> Result<bool, String> {
    arg(args, i)
        .as_bool()
        .ok_or_else(|| format!("TypeError: argument {} is not a boolean", i + 1))
}

fn structured(args: &[Value], i: usize) -> String {
    match args.get(i) {
        Some(value) => serde_json::to_string(value).expect("a case argument serializes"),
        None => "{\"$undefined\":true}".to_string(),
    }
}

fn parse_result(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("TypeError: {e}"))
}

fn call_party5(name: &str, args: &[Value]) -> Option<Result<Value, String>> {
    if !matches!(
        name,
        "gen5Status"
            | "parseMon5"
            | "keyClones"
            | "readParty5"
            | "scanParty5"
            | "ownedCopy5"
            | "playerParty5"
            | "confirmFaints"
            | "settled"
    ) {
        return None;
    }
    Some((|| -> Result<Value, String> {
        guard_party5(name, args)?;
        match name {
            "gen5Status" => {
                let status = raw_number(args, 0)?;
                Ok(js::number(party5::gen5_status(status)?))
            }
            "parseMon5" => {
                let hex = raw_string(args, 0)?;
                let tables = js::from_json(&structured(args, 1))?;
                let out = party5::parse_mon5(hex, tables)?;
                parse_result(&js::to_json(&out)?)
            }
            "keyClones" => {
                let party = js::from_json(&structured(args, 0))?;
                let prev = js::from_json(&structured(args, 1))?;
                let out = party5::key_clones(party, prev)?;
                parse_result(&js::to_json(&out)?)
            }
            "readParty5" => {
                let ram_hex = raw_string(args, 0)?;
                let tables = js::from_json(&structured(args, 1))?;
                let out = party5::read_party5(ram_hex, tables)?;
                parse_result(&js::to_json(&out)?)
            }
            "scanParty5" => {
                let ram_hex = raw_string(args, 0)?;
                let tables = js::from_json(&structured(args, 1))?;
                let limit = raw_number(args, 2)?;
                let out = party5::scan_party5(ram_hex, tables, limit)?;
                Ok(Value::Array(out.into_iter().map(js::number).collect()))
            }
            "ownedCopy5" => {
                let ram_hex = raw_string(args, 0)?;
                let tables = js::from_json(&structured(args, 1))?;
                let out = party5::owned_copy5(ram_hex, tables)?;
                parse_result(&js::to_json(&out)?)
            }
            "playerParty5" => {
                let party = js::from_json(&structured(args, 0))?;
                let opts = js::from_json(&structured(args, 1))?;
                Ok(Value::Bool(party5::player_party5(party, opts)?))
            }
            "confirmFaints" => {
                let party = js::from_json(&structured(args, 0))?;
                let prev = js::from_json(&structured(args, 1))?;
                let held = raw_bool(args, 2)?;
                let out = party5::confirm_faints(party, prev, held)?;
                parse_result(&js::to_json(&out)?)
            }
            _ => {
                let party = js::from_json(&structured(args, 0))?;
                let prev = js::from_json(&structured(args, 1))?;
                let out = party5::settled(party, prev)?;
                parse_result(&js::to_json(&out)?)
            }
        }
    })())
}

fn call_battle5(name: &str, args: &[Value]) -> Option<Result<Value, String>> {
    if name != "battleCode5" {
        return None;
    }
    Some((|| -> Result<Value, String> {
        guard_battle5(name, args)?;
        let rom_hex = raw_string(args, 0)?;
        let out = battle5::battle_code5(rom_hex)?;
        parse_result(&js::to_json(&out)?)
    })())
}

fn call_battle_g5(name: &str, args: &[Value]) -> Option<Result<Value, String>> {
    if !matches!(
        name,
        "battle5Status" | "battle5Structs" | "battle5Enemy" | "battle5Fight"
    ) {
        return None;
    }
    Some((|| -> Result<Value, String> {
        guard_battle_g5(name, args)?;
        match name {
            "battle5Status" => {
                let hex = raw_string(args, 0)?;
                let out = battle_g5::battle5_status(hex)?;
                Ok(match out {
                    Some(value) => js::number(value),
                    None => Value::Null,
                })
            }
            "battle5Structs" => {
                let heap_hex = raw_string(args, 0)?;
                let base = raw_number(args, 1)?;
                let mons = js::from_json(&structured(args, 2))?;
                let copies = js::from_json(&structured(args, 3))?;
                let prev = js::from_json(&structured(args, 4))?;
                let scan = raw_bool(args, 5)?;
                let out = battle_g5::battle5_structs(heap_hex, base, mons, copies, prev, scan)?;
                parse_result(&js::to_json(&out)?)
            }
            "battle5Enemy" => {
                let party = js::from_json(&structured(args, 0))?;
                let copies = js::from_json(&structured(args, 1))?;
                let prev = js::from_json(&structured(args, 2))?;
                let demo = raw_bool(args, 3)?;
                let out = battle_g5::battle5_enemy(party, copies, prev, demo)?;
                parse_result(&js::to_json(&out)?)
            }
            _ => {
                let heap_hex = raw_string(args, 0)?;
                let base = raw_number(args, 1)?;
                let party = js::from_json(&structured(args, 2))?;
                let enemy_mons = js::from_json(&structured(args, 3))?;
                let mine_mons = js::from_json(&structured(args, 4))?;
                let copies = js::from_json(&structured(args, 5))?;
                let structs = js::from_json(&structured(args, 6))?;
                let prev = js::from_json(&structured(args, 7))?;
                let scan = raw_bool(args, 8)?;
                let out = battle_g5::battle5_fight(
                    heap_hex,
                    base,
                    party,
                    enemy_mons,
                    mine_mons,
                    copies,
                    structs,
                    prev,
                    scan,
                )?;
                parse_result(&js::to_json(&out)?)
            }
        }
    })())
}

// ---- the guards -----------------------------------------------------------------------------
//
// Translations of the `.guard.ts` files the recording ran before the native call. Their errors
// are part of the recorded behavior; the port functions do not repeat the checks.

fn type_error(message: impl AsRef<str>) -> String {
    format!("TypeError: {}", message.as_ref())
}

fn range_error(message: impl AsRef<str>) -> String {
    format!("RangeError: {}", message.as_ref())
}

fn is_object(v: &Value) -> bool {
    matches!(v, Value::Object(_))
}

fn is_undefined(v: &Value) -> bool {
    js::is_undefined(v)
}

fn is_nullish(v: &Value) -> bool {
    v.is_null() || is_undefined(v)
}

fn is_number(v: &Value) -> bool {
    js::as_number(v).is_some()
}

fn is_integer(v: &Value) -> bool {
    js::as_number(v).is_some_and(|n| n.is_finite() && n.fract() == 0.0)
}

fn is_string(v: &Value) -> bool {
    matches!(v, Value::String(_))
}

fn is_boolean(v: &Value) -> bool {
    matches!(v, Value::Bool(_))
}

fn hex_ok(s: &str) -> bool {
    s.len().is_multiple_of(2)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn hex_lowercase(v: &Value) -> bool {
    matches!(v, Value::String(s) if hex_ok(s))
}

fn js_len(v: &Value) -> usize {
    js::string_units(v).map_or(0, |units| units.len())
}

fn bytes_guard(name: &str, v: &Value) -> Result<(), String> {
    if !is_string(v) {
        return Err(type_error(format!("{name}: hex must be a string")));
    }
    if !hex_lowercase(v) {
        return Err(type_error(format!("{name}: hex must be lowercase byte pairs")));
    }
    Ok(())
}

fn tables_guard(name: &str, value: &Value) -> Result<(), String> {
    if is_nullish(value) {
        return Ok(());
    }
    if !is_object(value) {
        return Err(type_error(format!("{name}: tables must be an object or null")));
    }
    if let Some(v) = value.get("shinyOdds")
        && !is_nullish(v)
        && !is_number(v)
    {
        return Err(type_error(format!(
            "{name}: tables.shinyOdds must be a number or null"
        )));
    }
    if let Some(v) = value.get("maxAbility")
        && !is_nullish(v)
        && !is_number(v)
    {
        return Err(type_error(format!(
            "{name}: tables.maxAbility must be a number or null"
        )));
    }
    let Some(sp5) = value.get("sp5").filter(|v| !is_nullish(v)) else {
        return Ok(());
    };
    if !is_object(sp5) {
        return Err(type_error(format!(
            "{name}: tables.sp5 must be an object or null"
        )));
    }
    let Some(Value::Array(map)) = sp5.get("map") else {
        return Err(type_error(format!("{name}: tables.sp5.map must be an array")));
    };
    for v in map {
        if !v.is_null() && !is_integer(v) {
            return Err(type_error(format!(
                "{name}: tables.sp5.map entries must be integers or null"
            )));
        }
    }
    if !sp5.get("max").is_some_and(is_number) {
        return Err(type_error(format!("{name}: tables.sp5.max must be a number")));
    }
    if let Some(v) = sp5.get("fake")
        && !is_nullish(v)
        && !is_object(v)
    {
        return Err(type_error(format!(
            "{name}: tables.sp5.fake must be an object or null"
        )));
    }
    if let Some(v) = sp5.get("items")
        && !is_nullish(v)
        && !is_object(v)
        && !matches!(v, Value::Array(_))
    {
        return Err(type_error(format!(
            "{name}: tables.sp5.items must be an array, an object or null"
        )));
    }
    Ok(())
}

fn guard_party5(name: &str, args: &[Value]) -> Result<(), String> {
    match name {
        "gen5Status" => {
            if !is_number(arg(args, 0)) {
                return Err(type_error("gen5Status: status must be a number"));
            }
        }
        "parseMon5" => {
            let hex = arg(args, 0);
            bytes_guard("parseMon5", hex)?;
            if !matches!(js_len(hex) / 2, 136 | 220 | 236) {
                return Err(range_error("parseMon5: expected 136, 220 or 236 bytes"));
            }
            tables_guard("parseMon5", arg(args, 1))?;
        }
        "readParty5" => {
            bytes_guard("readParty5", arg(args, 0))?;
            tables_guard("readParty5", arg(args, 1))?;
        }
        "scanParty5" => {
            bytes_guard("scanParty5", arg(args, 0))?;
            tables_guard("scanParty5", arg(args, 1))?;
            if !is_number(arg(args, 2)) {
                return Err(type_error("scanParty5: limit must be a number"));
            }
        }
        "ownedCopy5" => {
            bytes_guard("ownedCopy5", arg(args, 0))?;
            tables_guard("ownedCopy5", arg(args, 1))?;
        }
        "playerParty5" => {
            let Value::Array(party) = arg(args, 0) else {
                return Err(type_error("playerParty5: party must be an array"));
            };
            for m in party {
                if !is_object(m) {
                    return Err(type_error(
                        "playerParty5: party members must be objects",
                    ));
                }
            }
            if !is_object(arg(args, 1)) {
                return Err(type_error("playerParty5: opts must be an object"));
            }
        }
        "keyClones" => {
            let Value::Array(party) = arg(args, 0) else {
                return Err(type_error("keyClones: party must be an array"));
            };
            for m in party {
                if !is_object(m) {
                    return Err(type_error("keyClones: party members must be objects"));
                }
            }
            let prev = arg(args, 1);
            if is_nullish(prev) {
                return Ok(());
            }
            if !is_object(prev) {
                return Err(type_error(
                    "keyClones: state must be an object or null",
                ));
            }
            if let Some(v) = prev.get("clones")
                && !is_nullish(v)
                && !is_object(v)
            {
                return Err(type_error(
                    "keyClones: state.clones must be an object or null",
                ));
            }
            if let Some(v) = prev.get("clonesPending")
                && !is_nullish(v)
                && !is_object(v)
            {
                return Err(type_error(
                    "keyClones: state.clonesPending must be an object or null",
                ));
            }
        }
        "confirmFaints" => {
            if !matches!(arg(args, 0), Value::Array(_)) {
                return Err(type_error("confirmFaints: party must be an array"));
            }
            let prev = arg(args, 1);
            if !is_object(prev) {
                return Err(type_error("confirmFaints: prev must be an object"));
            }
            if !prev.get("hp").is_some_and(is_object) {
                return Err(type_error("confirmFaints: prev.hp must be an object"));
            }
            if !matches!(prev.get("zero"), Some(Value::Array(_))) {
                return Err(type_error("confirmFaints: prev.zero must be an array"));
            }
            if !is_boolean(arg(args, 2)) {
                return Err(type_error("confirmFaints: held must be a boolean"));
            }
        }
        "settled" => {
            let Value::Array(party) = arg(args, 0) else {
                return Err(type_error("settled: party must be an array"));
            };
            for m in party {
                if !is_object(m) {
                    return Err(type_error("settled: party members must be objects"));
                }
                let key_ok = m
                    .get("key")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty());
                if !key_ok {
                    return Err(type_error("settled: party members need a key"));
                }
                if !m.get("level").is_some_and(is_integer) {
                    return Err(type_error("settled: party members need an integer level"));
                }
                if !m.get("maxHp").is_some_and(is_integer) {
                    return Err(type_error(
                        "settled: party members need an integer maxHp",
                    ));
                }
            }
            let prev = arg(args, 1);
            if !is_object(prev) {
                return Err(type_error("settled: state must be an object"));
            }
            if let Some(stats) = prev.get("stats")
                && !is_nullish(stats)
            {
                let Value::Array(entries) = stats else {
                    return Err(type_error(
                        "settled: state.stats must be an array or null",
                    ));
                };
                for entry in entries {
                    let pair_ok = matches!(entry, Value::Array(_))
                        && entry.get(0).is_some_and(is_string)
                        && entry.get(1).is_some_and(is_string);
                    if !pair_ok {
                        return Err(type_error(
                            "settled: state.stats entries must be [key, \"level:maxHp\"] pairs",
                        ));
                    }
                }
            }
            if let Some(pending) = prev.get("pending")
                && !is_nullish(pending)
                && !is_string(pending)
            {
                return Err(type_error(
                    "settled: state.pending must be a string or null",
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

fn guard_battle5(_name: &str, args: &[Value]) -> Result<(), String> {
    let rom_hex = arg(args, 0);
    if !is_string(rom_hex) {
        return Err(type_error("battleCode5: romHex must be a string"));
    }
    if js_len(rom_hex) > MAX_HEX {
        return Err(range_error("battleCode5: romHex holds at most 1 MiB of ROM"));
    }
    if !hex_lowercase(rom_hex) {
        return Err(type_error(
            "battleCode5: romHex must be lowercase byte pairs",
        ));
    }
    Ok(())
}

fn hex_bytes_guard(name: &str, v: &Value) -> Result<(), String> {
    if !is_string(v) {
        return Err(type_error(format!("{name}: hex must be a string")));
    }
    if !hex_lowercase(v) {
        return Err(type_error(format!("{name}: hex must be lowercase byte pairs")));
    }
    Ok(())
}

fn mons_guard(name: &str, value: &Value) -> Result<(), String> {
    let Value::Array(mons) = value else {
        return Err(type_error(format!("{name}: mons must be an array")));
    };
    for m in mons {
        if !is_object(m) {
            return Err(type_error(format!("{name}: each mon must be an object")));
        }
        if !m.get("key").is_some_and(is_string) {
            return Err(type_error(format!("{name}: each mon needs a string key")));
        }
        for field in ["pid", "species", "level", "hp", "maxHp", "status"] {
            if !m.get(field).is_some_and(is_integer) {
                return Err(type_error(format!(
                    "{name}: each mon needs an integer {field}"
                )));
            }
        }
        if !m.get("shiny").is_some_and(is_boolean) {
            return Err(type_error(format!("{name}: each mon needs a boolean shiny")));
        }
        if !m.get("isEgg").is_some_and(is_boolean) {
            return Err(type_error(format!("{name}: each mon needs a boolean isEgg")));
        }
        let moves_ok =
            matches!(m.get("moves"), Some(Value::Array(moves)) if moves.iter().all(is_integer));
        if !moves_ok {
            return Err(type_error(format!(
                "{name}: each mon needs integer move numbers"
            )));
        }
        if let Some(v) = m.get("gender")
            && !is_nullish(v)
            && !is_string(v)
        {
            return Err(type_error(format!(
                "{name}: each mon's gender must be a string or null"
            )));
        }
        if let Some(v) = m.get("form")
            && !is_nullish(v)
            && !is_integer(v)
        {
            return Err(type_error(format!(
                "{name}: each mon's form must be an integer or null"
            )));
        }
    }
    Ok(())
}

fn copies_guard(name: &str, value: &Value) -> Result<(), String> {
    let Value::Array(copies) = value else {
        return Err(type_error(format!("{name}: copies must be an array")));
    };
    for c in copies {
        let ok = matches!(c, Value::Array(pair) if pair.len() == 2
            && is_integer(&pair[0])
            && is_integer(&pair[1]));
        if !ok {
            return Err(type_error(format!(
                "{name}: copies entries must be [address, count] integer pairs"
            )));
        }
    }
    Ok(())
}

fn battle_copies_guard(name: &str, value: &Value) -> Result<(), String> {
    let Value::Array(copies) = value else {
        return Err(type_error(format!("{name}: copies must be an array")));
    };
    for c in copies {
        if !is_object(c) || !c.get("addr").is_some_and(is_integer) {
            return Err(type_error(format!(
                "{name}: copies entries must be {{ addr, mons }} objects"
            )));
        }
        mons_guard(&format!("{name}.copies"), c.get("mons").unwrap_or(&NULL))?;
    }
    Ok(())
}

fn order_state_guard(name: &str, value: &Value) -> Result<(), String> {
    if is_nullish(value) {
        return Ok(());
    }
    if !is_object(value) {
        return Err(type_error(format!(
            "{name}: order state must be an object or null"
        )));
    }
    if !value.get("pids").is_some_and(is_string) {
        return Err(type_error(format!(
            "{name}: order state.pids must be a string"
        )));
    }
    let arrays_ok =
        matches!(value.get("arrays"), Some(Value::Array(a)) if a.iter().all(is_integer));
    if !arrays_ok {
        return Err(type_error(format!(
            "{name}: order state.arrays must be integer addresses"
        )));
    }
    if let Some(last) = value.get("last")
        && !is_nullish(last)
        && !is_integer(last)
    {
        return Err(type_error(format!(
            "{name}: order state.last must be an integer or null"
        )));
    }
    if let Some(order) = value.get("order")
        && !is_nullish(order)
    {
        let ok = matches!(order, Value::Array(a) if a.iter().all(is_integer));
        if !ok {
            return Err(type_error(format!(
                "{name}: order state.order must be an integer array or null"
            )));
        }
    }
    Ok(())
}

fn guard_battle_g5(name: &str, args: &[Value]) -> Result<(), String> {
    match name {
        "battle5Status" => hex_bytes_guard("battle5Status", arg(args, 0))?,
        "battle5Structs" => {
            hex_bytes_guard("battle5Structs", arg(args, 0))?;
            if !is_integer(arg(args, 1)) {
                return Err(type_error(
                    "battle5Structs: base must be an integer address",
                ));
            }
            mons_guard("battle5Structs", arg(args, 2))?;
            copies_guard("battle5Structs", arg(args, 3))?;
            if !is_boolean(arg(args, 5)) {
                return Err(type_error("battle5Structs: scan must be a boolean"));
            }
            let prev = arg(args, 4);
            if is_nullish(prev) {
                return Ok(());
            }
            if !is_object(prev) {
                return Err(type_error(
                    "battle5Structs: state must be an object or null",
                ));
            }
            if let Some(by_pid) = prev.get("byPid")
                && !is_nullish(by_pid)
            {
                let Value::Array(entries) = by_pid else {
                    return Err(type_error(
                        "battle5Structs: state.byPid must be an array or null",
                    ));
                };
                for e in entries {
                    let ok = matches!(e, Value::Array(_))
                        && e.get(0).is_some_and(is_integer)
                        && matches!(e.get(1), Some(Value::Array(addrs)) if addrs.iter().all(is_integer));
                    if !ok {
                        return Err(type_error(
                            "battle5Structs: state.byPid entries must be [pid, addresses] pairs",
                        ));
                    }
                }
            }
        }
        "battle5Enemy" => {
            mons_guard("battle5Enemy", arg(args, 0))?;
            battle_copies_guard("battle5Enemy", arg(args, 1))?;
            if !is_boolean(arg(args, 3)) {
                return Err(type_error("battle5Enemy: demo must be a boolean"));
            }
            let prev = arg(args, 2);
            if is_nullish(prev) {
                return Ok(());
            }
            if !is_object(prev) {
                return Err(type_error(
                    "battle5Enemy: state must be an object or null",
                ));
            }
            if let Some(seen) = prev.get("seen")
                && !is_nullish(seen)
            {
                let Value::Array(entries) = seen else {
                    return Err(type_error(
                        "battle5Enemy: state.seen must be an array or null",
                    ));
                };
                for e in entries {
                    let ok = matches!(e, Value::Array(_))
                        && e.get(0).is_some_and(is_integer)
                        && e.get(1).is_some_and(is_string);
                    if !ok {
                        return Err(type_error(
                            "battle5Enemy: state.seen entries must be [address, key] pairs",
                        ));
                    }
                }
            }
            if let Some(stale) = prev.get("stale")
                && !is_nullish(stale)
            {
                let ok = matches!(stale, Value::Array(a) if a.iter().all(is_string));
                if !ok {
                    return Err(type_error(
                        "battle5Enemy: state.stale must be an array of strings or null",
                    ));
                }
            }
        }
        "battle5Fight" => {
            hex_bytes_guard("battle5Fight", arg(args, 0))?;
            if !is_integer(arg(args, 1)) {
                return Err(type_error(
                    "battle5Fight: base must be an integer address",
                ));
            }
            mons_guard("battle5Fight", arg(args, 2))?;
            if matches!(arg(args, 2), Value::Array(party) if party.is_empty()) {
                return Err(type_error("battle5Fight: party must not be empty"));
            }
            mons_guard("battle5Fight", arg(args, 3))?;
            if !is_nullish(arg(args, 4)) {
                mons_guard("battle5Fight", arg(args, 4))?;
            }
            copies_guard("battle5Fight", arg(args, 5))?;
            let Value::Array(structs) = arg(args, 6) else {
                return Err(type_error("battle5Fight: structs must be an array"));
            };
            for s in structs {
                let ok = matches!(s, Value::Array(_))
                    && s.get(0).is_some_and(is_integer)
                    && s.get(1).is_some_and(is_object);
                if !ok {
                    return Err(type_error(
                        "battle5Fight: structs entries must be [pid, struct] pairs",
                    ));
                }
            }
            if !is_boolean(arg(args, 8)) {
                return Err(type_error("battle5Fight: scan must be a boolean"));
            }
            let prev = arg(args, 7);
            if is_nullish(prev) {
                return Ok(());
            }
            if !is_object(prev) {
                return Err(type_error(
                    "battle5Fight: state must be an object or null",
                ));
            }
            for field in ["active", "foe"] {
                let v = prev.get(field).unwrap_or(&NULL);
                order_state_guard(&format!("battle5Fight.{field}"), v)?;
            }
        }
        _ => {}
    }
    Ok(())
}

// ---- the tests ------------------------------------------------------------------------------

#[test]
fn party5_cases_match_the_recording() {
    run_cases("party5", 362, call_party5);
}

#[test]
fn battle5_cases_match_the_recording() {
    run_cases("battle5", 14, call_battle5);
}

#[test]
fn battle_g5_cases_match_the_recording() {
    run_cases("battle_g5", 191, call_battle_g5);
}
