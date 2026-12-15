//! Replays the recorded rust-anything cases (`tests/cases/*.jsonl`) through the folded ports.
//!
//! The recording (`rust-anything record`) captured the JS adapter's exported functions, which
//! were the `.guard.ts` checks followed by the port. Every recorded error is one of those guards'
//! `TypeError`s: they validated arguments crossing from JavaScript, a boundary the app no longer
//! has (`ryu-core` builds these arguments itself), so those cases are counted and skipped, not
//! replayed. Arguments cross as the JSON the generated bindings received (`js::from_json`), and
//! results are compared exactly as `rust-anything diff` compared them with `comparison: exact`:
//! by canonical JS JSON (key order kept, numbers exact), never a Rust panic.

use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::Value;

use super::{battle5, battle_g5, js, party5};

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

type Dispatch = fn(&str, &[Value]) -> Option<Result<Value, String>>;

/// Replays every case of `file` (`expected` in all), skipping the `guard_errors` cases the deleted
/// JS guards threw; a different number of such cases fails, so none is skipped silently.
fn run_cases(file: &str, expected: usize, guard_errors: usize, dispatch: Dispatch) {
    let cases = load_cases(file, expected);
    let mut failures = Vec::new();
    let mut skipped = 0;
    for (index, case) in cases.iter().enumerate() {
        let name = case["fn"].as_str().unwrap_or("<missing fn>");
        if case.get("error").is_some() {
            skipped += 1;
            continue;
        }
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
    assert_eq!(skipped, guard_errors, "{file}: recorded JS guard errors skipped");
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

// ---- the tests ------------------------------------------------------------------------------

#[test]
fn the_comparison_keeps_key_order_and_values() {
    let parse = |s: &str| serde_json::from_str::<Value>(s).expect("JSON");
    let original = parse(r#"{"a":1,"b":2}"#);
    assert!(same(&original, &parse(r#"{"a":1.0,"b":2}"#)), "JS has one number type");
    assert!(!same(&original, &parse(r#"{"b":2,"a":1}"#)), "key order is part of the value");
    assert!(!same(&original, &parse(r#"{"a":1,"b":3}"#)), "a changed value");
}

#[test]
fn party5_cases_match_the_recording() {
    run_cases("party5", 362, 4, call_party5);
}

#[test]
fn battle5_cases_match_the_recording() {
    run_cases("battle5", 14, 2, call_battle5);
}

#[test]
fn battle_g5_cases_match_the_recording() {
    run_cases("battle_g5", 191, 0, call_battle_g5);
}
