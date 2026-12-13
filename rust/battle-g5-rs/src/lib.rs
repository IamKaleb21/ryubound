//! JS bindings for `rust/adapter/battleg5.ts`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use napi_derive::napi;

pub mod js;
pub mod port;
pub mod wire;

#[allow(unused_imports)]
use serde_json::Value;

/// mimalloc: faster than the system allocator per call, and batches on all cores do not
/// serialize on it.
#[cfg(feature = "global-allocator")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub mod utf16;

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[allow(dead_code)]
fn run<T>(f: impl FnOnce() -> Result<T, String>) -> napi::Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result.map_err(napi::Error::from_reason),
        Err(payload) => Err(napi::Error::from_reason(format!(
            "Rust panic: {}",
            panic_message(&*payload)
        ))),
    }
}

/// `battle5Status`.
#[napi(js_name = "battle5Status")]
pub fn battle5_status(hex: String) -> napi::Result<Option<f64>> {
    crate::run(move || {
        let out = port::battle5_status(hex)?;
        Ok(out)
    })
}

/// `battle5Structs`.
#[napi(js_name = "battle5Structs")]
pub fn battle5_structs(
    heap_hex: String,
    base: f64,
    mons: String,
    copies: String,
    prev: String,
    scan: bool,
) -> napi::Result<String> {
    crate::run(move || {
        let mons = crate::js::from_json(&mons)?;
        let copies = crate::js::from_json(&copies)?;
        let prev = crate::js::from_json(&prev)?;
        let out = port::battle5_structs(heap_hex, base, mons, copies, prev, scan)?;
        crate::js::to_json(&out)
    })
}

/// `battle5Enemy`.
#[napi(js_name = "battle5Enemy")]
pub fn battle5_enemy(
    party: String,
    copies: String,
    prev: String,
    demo: bool,
) -> napi::Result<String> {
    crate::run(move || {
        let party = crate::js::from_json(&party)?;
        let copies = crate::js::from_json(&copies)?;
        let prev = crate::js::from_json(&prev)?;
        let out = port::battle5_enemy(party, copies, prev, demo)?;
        crate::js::to_json(&out)
    })
}

/// `battle5Fight`.
#[napi(js_name = "battle5Fight")]
pub fn battle5_fight(
    heap_hex: String,
    base: f64,
    party: String,
    enemy_mons: String,
    mine_mons: String,
    _copies: String,
    structs: String,
    prev: String,
    scan: bool,
) -> napi::Result<String> {
    crate::run(move || {
        let party = crate::js::from_json(&party)?;
        let enemy_mons = crate::js::from_json(&enemy_mons)?;
        let mine_mons = crate::js::from_json(&mine_mons)?;
        let _copies = crate::js::from_json(&_copies)?;
        let structs = crate::js::from_json(&structs)?;
        let prev = crate::js::from_json(&prev)?;
        let out = port::battle5_fight(
            heap_hex, base, party, enemy_mons, mine_mons, _copies, structs, prev, scan,
        )?;
        crate::js::to_json(&out)
    })
}

// ---- the binary wire ------------------------------------------------------------------------

type WireBuffers = (
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint32Array,
);

thread_local! {
    static WIRE: std::cell::RefCell<Option<WireBuffers>> = const { std::cell::RefCell::new(None) };
    static PENDING: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Registers the argument, result and argument-length buffers `index.cjs` uses.
#[napi(js_name = "rustAnythingWireInit")]
pub fn rust_anything_wire_init(
    input: napi::bindgen_prelude::Uint8Array,
    output: napi::bindgen_prelude::Uint8Array,
    mut len: napi::bindgen_prelude::Uint32Array,
) {
    WIRE.with(|w| {
        let mut w = w.borrow_mut();
        if let Some((_, _, old)) = w.as_mut() {
            // SAFETY: the call is synchronous; JS does not touch `wLen` until it returns.
            let old = unsafe { old.as_mut() };
            if let Some(owner) = old.get_mut(1) {
                *owner = 0;
            }
        }
        // SAFETY: the call is synchronous; JS does not touch `wLen` until it returns.
        if let Some(owner) = unsafe { len.as_mut() }.get_mut(1) {
            *owner = 1;
        }
        *w = Some((input, output, len));
    });
}

/// Copies a result that did not fit into the (now larger) result buffer.
#[napi(js_name = "rustAnythingWireFlush")]
pub fn rust_anything_wire_flush() -> f64 {
    let bytes = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    WIRE.with(|w| {
        let mut w = w.borrow_mut();
        let Some((_, output, _)) = w.as_mut() else {
            return -1.0;
        };
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = bytes.len().min(out.len());
        out[..n].copy_from_slice(&bytes[..n]);
        n as f64
    })
}

/// Reads the argument bytes (`wLen[0]` of them), runs `f`, and writes its result; a negative
/// return is the size of a result that did not fit, kept for `rustAnythingWireFlush`.
fn wire_io(
    f: impl FnOnce(&mut wire::Reader, &mut wire::Writer) -> Result<(), String>,
) -> napi::Result<f64> {
    WIRE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some((input, output, len)) = guard.as_mut() else {
            return Err(napi::Error::from_reason(
                "rust-anything: the wire buffers are not registered",
            ));
        };
        let len = (len.first().copied().unwrap_or(0) as usize).min(input.len());
        let mut w = wire::Writer(SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut())));
        w.0.clear();
        let result = run(|| f(&mut wire::Reader::new(&input[..len]), &mut w));
        let keep = |w: wire::Writer| SCRATCH.with(|s| *s.borrow_mut() = w.0);
        match result {
            // A result of another shape than the TS type: JS runs the call through JSON.
            Err(e) if e.reason.starts_with(wire::MISMATCH) => {
                keep(w);
                return Ok(f64::NAN);
            }
            Err(e) => {
                keep(w);
                let mut m = wire::Writer::default();
                m.string16(&e.reason);
                // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
                let out = unsafe { output.as_mut() };
                if m.0.len() > out.len() {
                    return Err(e);
                }
                out[..m.0.len()].copy_from_slice(&m.0);
                return Ok(f64::INFINITY);
            }
            Ok(()) => {}
        }
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = w.0.len();
        if n > out.len() {
            PENDING.with(|p| *p.borrow_mut() = w.0);
            return Ok(-(n as f64));
        }
        out[..n].copy_from_slice(&w.0);
        keep(w);
        Ok(n as f64)
    })
}

/// `battle5Status` over the binary wire.
#[napi(js_name = "battle5StatusWire")]
pub fn battle5_status_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let hex: String = r.string16()?;
        let out = &port::battle5_status(hex)?;
        match out {
            Some(x0) => {
                w.tag(1);
                w.f64(*x0);
            }
            None => w.tag(2),
        }
        Ok(())
    })
}

static S_BATTLE5_STRUCTS_2: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::OptJs(&wire::Schema::Num)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("gender", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::OptJs(&wire::Schema::Obj(&[(
            "ability",
            wire::Schema::OptJs(&wire::Schema::Num),
        )])),
    ),
]));
static S_BATTLE5_STRUCTS_3: wire::Schema = wire::Schema::List(&wire::Schema::Dyn);
static S_BATTLE5_STRUCTS_OUT: wire::Schema = wire::Schema::Obj(&[
    ("structs", wire::Schema::List(&wire::Schema::Dyn)),
    ("byPid", wire::Schema::List(&wire::Schema::Dyn)),
]);

/// `battle5Structs` over the binary wire.
#[napi(js_name = "battle5StructsWire")]
pub fn battle5_structs_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let heap_hex: String = r.string16()?;
        let base: f64 = r.f64()?;
        let mons: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_STRUCTS_2.inner()))?;
        let copies: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_STRUCTS_3.inner()))?;
        let prev: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let scan: bool = r.bool()?;
        let out = &port::battle5_structs(heap_hex, base, mons, copies, prev, scan)?;
        wire::write_value(w, out, &S_BATTLE5_STRUCTS_OUT)?;
        Ok(())
    })
}

static S_BATTLE5_ENEMY_0: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::OptJs(&wire::Schema::Num)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("gender", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::OptJs(&wire::Schema::Obj(&[(
            "ability",
            wire::Schema::OptJs(&wire::Schema::Num),
        )])),
    ),
]));
static S_BATTLE5_ENEMY_1: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("addr", wire::Schema::Num),
    (
        "mons",
        wire::Schema::List(&wire::Schema::Obj(&[
            ("key", wire::Schema::Str16),
            ("pid", wire::Schema::Num),
            ("species", wire::Schema::Num),
            ("nickname", wire::Schema::OptJs(&wire::Schema::Str16)),
            ("isEgg", wire::Schema::Bool),
            ("item", wire::Schema::OptJs(&wire::Schema::Num)),
            ("moves", wire::Schema::List(&wire::Schema::Dyn)),
            ("gender", wire::Schema::OptJs(&wire::Schema::Str16)),
            ("shiny", wire::Schema::Bool),
            ("status", wire::Schema::Num),
            ("level", wire::Schema::Num),
            ("hp", wire::Schema::Num),
            ("maxHp", wire::Schema::Num),
            ("form", wire::Schema::OptJs(&wire::Schema::Num)),
            (
                "summary",
                wire::Schema::OptJs(&wire::Schema::Obj(&[("ability", wire::Schema::Dyn)])),
            ),
        ])),
    ),
]));
static S_BATTLE5_ENEMY_OUT: wire::Schema = wire::Schema::Obj(&[
    (
        "mine",
        wire::Schema::OptJs(&wire::Schema::Obj(&[
            ("addr", wire::Schema::Num),
            ("mons", wire::Schema::List(&wire::Schema::Dyn)),
            ("diff", wire::Schema::Bool),
            ("rank", wire::Schema::Num),
        ])),
    ),
    (
        "enemy",
        wire::Schema::OptJs(&wire::Schema::Obj(&[
            ("addr", wire::Schema::Num),
            ("mons", wire::Schema::List(&wire::Schema::Dyn)),
            ("hp", wire::Schema::Num),
            ("sig", wire::Schema::Str16),
            ("lone", wire::Schema::Bool),
        ])),
    ),
    ("copies", wire::Schema::List(&wire::Schema::Dyn)),
    ("seen", wire::Schema::List(&wire::Schema::Dyn)),
    ("stale", wire::Schema::List(&wire::Schema::Str16)),
    (
        "demo",
        wire::Schema::OptJs(&wire::Schema::Obj(&[
            ("species", wire::Schema::Num),
            ("level", wire::Schema::Num),
            ("hp", wire::Schema::Num),
            ("maxHp", wire::Schema::Num),
            ("shiny", wire::Schema::Bool),
            ("moves", wire::Schema::List(&wire::Schema::Num)),
        ])),
    ),
]);

/// `battle5Enemy` over the binary wire.
#[napi(js_name = "battle5EnemyWire")]
pub fn battle5_enemy_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let party: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_ENEMY_0.inner()))?;
        let copies: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_ENEMY_1.inner()))?;
        let prev: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let demo: bool = r.bool()?;
        let out = &port::battle5_enemy(party, copies, prev, demo)?;
        wire::write_value(w, out, &S_BATTLE5_ENEMY_OUT)?;
        Ok(())
    })
}

static S_BATTLE5_FIGHT_2: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::OptJs(&wire::Schema::Num)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("gender", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::OptJs(&wire::Schema::Obj(&[(
            "ability",
            wire::Schema::OptJs(&wire::Schema::Num),
        )])),
    ),
]));
static S_BATTLE5_FIGHT_3: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::OptJs(&wire::Schema::Num)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("gender", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::OptJs(&wire::Schema::Obj(&[(
            "ability",
            wire::Schema::OptJs(&wire::Schema::Num),
        )])),
    ),
]));
static S_BATTLE5_FIGHT_4: wire::Schema =
    wire::Schema::OptJs(&wire::Schema::List(&wire::Schema::Obj(&[
        ("key", wire::Schema::Str16),
        ("pid", wire::Schema::Num),
        ("species", wire::Schema::Num),
        ("nickname", wire::Schema::OptJs(&wire::Schema::Str16)),
        ("isEgg", wire::Schema::Bool),
        ("item", wire::Schema::OptJs(&wire::Schema::Num)),
        ("moves", wire::Schema::List(&wire::Schema::Num)),
        ("gender", wire::Schema::OptJs(&wire::Schema::Str16)),
        ("shiny", wire::Schema::Bool),
        ("status", wire::Schema::Num),
        ("level", wire::Schema::Num),
        ("hp", wire::Schema::Num),
        ("maxHp", wire::Schema::Num),
        ("form", wire::Schema::OptJs(&wire::Schema::Num)),
        (
            "summary",
            wire::Schema::OptJs(&wire::Schema::Obj(&[(
                "ability",
                wire::Schema::OptJs(&wire::Schema::Num),
            )])),
        ),
    ])));
static S_BATTLE5_FIGHT_5: wire::Schema = wire::Schema::List(&wire::Schema::Dyn);
static S_BATTLE5_FIGHT_6: wire::Schema = wire::Schema::List(&wire::Schema::Dyn);
static S_BATTLE5_FIGHT_OUT: wire::Schema = wire::Schema::Obj(&[
    (
        "fight",
        wire::Schema::OptJs(&wire::Schema::Obj(&[
            ("kind", wire::Schema::Str16),
            (
                "enemy",
                wire::Schema::Obj(&[
                    ("species", wire::Schema::Num),
                    ("shiny", wire::Schema::Bool),
                    ("moves", wire::Schema::List(&wire::Schema::Dyn)),
                    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
                    ("gender", wire::Schema::OptJs(&wire::Schema::Str16)),
                    ("level", wire::Schema::Num),
                    ("hp", wire::Schema::Num),
                    ("maxHp", wire::Schema::Num),
                    ("status", wire::Schema::OptJs(&wire::Schema::Num)),
                ]),
            ),
            (
                "active",
                wire::Schema::OptJs(&wire::Schema::Obj(&[
                    ("index", wire::Schema::Dyn),
                    ("hp", wire::Schema::Dyn),
                    ("maxHp", wire::Schema::Dyn),
                    ("status", wire::Schema::Dyn),
                ])),
            ),
            ("party", wire::Schema::List(&wire::Schema::Dyn)),
        ])),
    ),
    (
        "orders",
        wire::Schema::Obj(&[
            (
                "active",
                wire::Schema::OptJs(&wire::Schema::Obj(&[
                    ("pids", wire::Schema::Dyn),
                    ("arrays", wire::Schema::Dyn),
                    ("last", wire::Schema::Dyn),
                    ("order", wire::Schema::Dyn),
                ])),
            ),
            (
                "foe",
                wire::Schema::OptJs(&wire::Schema::Obj(&[
                    ("pids", wire::Schema::Dyn),
                    ("arrays", wire::Schema::Dyn),
                    ("last", wire::Schema::Dyn),
                    ("order", wire::Schema::Dyn),
                ])),
            ),
        ]),
    ),
]);

/// `battle5Fight` over the binary wire.
#[napi(js_name = "battle5FightWire")]
pub fn battle5_fight_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let heap_hex: String = r.string16()?;
        let base: f64 = r.f64()?;
        let party: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_FIGHT_2.inner()))?;
        let enemy_mons: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_FIGHT_3.inner()))?;
        let mine_mons: Option<Vec<serde_json::Value>> =
            r.opt_js(|r| r.list(|r| wire::read_value(r, S_BATTLE5_FIGHT_4.inner().inner())))?;
        let _copies: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_FIGHT_5.inner()))?;
        let structs: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_BATTLE5_FIGHT_6.inner()))?;
        let prev: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let scan: bool = r.bool()?;
        let out = &port::battle5_fight(
            heap_hex, base, party, enemy_mons, mine_mons, _copies, structs, prev, scan,
        )?;
        wire::write_value(w, out, &S_BATTLE5_FIGHT_OUT)?;
        Ok(())
    })
}
