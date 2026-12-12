//! JS bindings for `rust/adapter/party5.ts`: generated from the signatures in `port.rs` by rust-anything.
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

/// `gen5Status`.
#[napi(js_name = "gen5Status")]
pub fn gen5_status(status: f64) -> napi::Result<f64> {
    crate::run(move || {
        let out = port::gen5_status(status)?;
        Ok(out)
    })
}

/// `parseMon5`.
#[napi(js_name = "parseMon5")]
pub fn parse_mon5(hex: String, tables: String) -> napi::Result<String> {
    crate::run(move || {
        let tables = crate::js::from_json(&tables)?;
        let out = port::parse_mon5(hex, tables)?;
        crate::js::to_json(&out)
    })
}

/// `keyClones`.
#[napi(js_name = "keyClones")]
pub fn key_clones(party: String, prev: String) -> napi::Result<String> {
    crate::run(move || {
        let party = crate::js::from_json(&party)?;
        let prev = crate::js::from_json(&prev)?;
        let out = port::key_clones(party, prev)?;
        crate::js::to_json(&out)
    })
}

/// `readParty5`.
#[napi(js_name = "readParty5")]
pub fn read_party5(ram_hex: String, tables: String) -> napi::Result<String> {
    crate::run(move || {
        let tables = crate::js::from_json(&tables)?;
        let out = port::read_party5(ram_hex, tables)?;
        crate::js::to_json(&out)
    })
}

/// `scanParty5`.
#[napi(js_name = "scanParty5")]
pub fn scan_party5(ram_hex: String, tables: String, limit: f64) -> napi::Result<Vec<f64>> {
    crate::run(move || {
        let tables = crate::js::from_json(&tables)?;
        let out = port::scan_party5(ram_hex, tables, limit)?;
        Ok(out)
    })
}

/// `ownedCopy5`.
#[napi(js_name = "ownedCopy5")]
pub fn owned_copy5(ram_hex: String, tables: String) -> napi::Result<String> {
    crate::run(move || {
        let tables = crate::js::from_json(&tables)?;
        let out = port::owned_copy5(ram_hex, tables)?;
        crate::js::to_json(&out)
    })
}

/// `playerParty5`.
#[napi(js_name = "playerParty5")]
pub fn player_party5(party: String, opts: String) -> napi::Result<bool> {
    crate::run(move || {
        let party = crate::js::from_json(&party)?;
        let opts = crate::js::from_json(&opts)?;
        let out = port::player_party5(party, opts)?;
        Ok(out)
    })
}

/// `confirmFaints`.
#[napi(js_name = "confirmFaints")]
pub fn confirm_faints(party: String, prev: String, held: bool) -> napi::Result<String> {
    crate::run(move || {
        let party = crate::js::from_json(&party)?;
        let prev = crate::js::from_json(&prev)?;
        let out = port::confirm_faints(party, prev, held)?;
        crate::js::to_json(&out)
    })
}

/// `settled`.
#[napi(js_name = "settled")]
pub fn settled(party: String, prev: String) -> napi::Result<String> {
    crate::run(move || {
        let party = crate::js::from_json(&party)?;
        let prev = crate::js::from_json(&prev)?;
        let out = port::settled(party, prev)?;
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

/// `gen5Status` over the binary wire.
#[napi(js_name = "gen5StatusWire")]
pub fn gen5_status_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let status: f64 = r.f64()?;
        let out = &port::gen5_status(status)?;
        w.f64(*out);
        Ok(())
    })
}

static S_PARSE_MON5_OUT: wire::Schema = wire::Schema::OptJs(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::Str16),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::Num),
    ("itemOwn", wire::Schema::OptJs(&wire::Schema::Bool)),
    ("itemName", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("metLocation", wire::Schema::Num),
    ("eggLocation", wire::Schema::Num),
    ("metLevel", wire::Schema::Num),
    ("gender", wire::Schema::Str16),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::Obj(&[
            ("nature", wire::Schema::OptJs(&wire::Schema::Num)),
            ("ivs", wire::Schema::List(&wire::Schema::Num)),
            ("evs", wire::Schema::List(&wire::Schema::Num)),
            ("ability", wire::Schema::OptJs(&wire::Schema::Num)),
        ]),
    ),
]));

/// `parseMon5` over the binary wire.
#[napi(js_name = "parseMon5Wire")]
pub fn parse_mon5_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let hex: String = r.string16()?;
        let tables: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let out = &port::parse_mon5(hex, tables)?;
        match out {
            Some(x0) => {
                w.tag(1);
                wire::write_value(w, x0, S_PARSE_MON5_OUT.inner())?;
            }
            None => w.tag(2),
        }
        Ok(())
    })
}

static S_KEY_CLONES_0: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::Str16),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::Num),
    ("itemOwn", wire::Schema::OptJs(&wire::Schema::Bool)),
    ("itemName", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("metLocation", wire::Schema::Num),
    ("eggLocation", wire::Schema::Num),
    ("metLevel", wire::Schema::Num),
    ("gender", wire::Schema::Str16),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::Obj(&[
            ("nature", wire::Schema::OptJs(&wire::Schema::Num)),
            ("ivs", wire::Schema::List(&wire::Schema::Num)),
            ("evs", wire::Schema::List(&wire::Schema::Num)),
            ("ability", wire::Schema::OptJs(&wire::Schema::Num)),
        ]),
    ),
]));
static S_KEY_CLONES_1: wire::Schema = wire::Schema::Dyn;
static S_KEY_CLONES_OUT: wire::Schema = wire::Schema::Obj(&[
    (
        "party",
        wire::Schema::OptJs(&wire::Schema::List(&wire::Schema::Obj(&[
            ("key", wire::Schema::Str16),
            ("pid", wire::Schema::Num),
            ("species", wire::Schema::Num),
            ("nickname", wire::Schema::Str16),
            ("isEgg", wire::Schema::Bool),
            ("item", wire::Schema::Num),
            ("itemOwn", wire::Schema::OptJs(&wire::Schema::Bool)),
            ("itemName", wire::Schema::OptJs(&wire::Schema::Str16)),
            ("moves", wire::Schema::List(&wire::Schema::Dyn)),
            ("metLocation", wire::Schema::Num),
            ("eggLocation", wire::Schema::Num),
            ("metLevel", wire::Schema::Num),
            ("gender", wire::Schema::Str16),
            ("shiny", wire::Schema::Bool),
            ("status", wire::Schema::Num),
            ("level", wire::Schema::Num),
            ("hp", wire::Schema::Num),
            ("maxHp", wire::Schema::Num),
            ("form", wire::Schema::OptJs(&wire::Schema::Num)),
            ("summary", wire::Schema::Dyn),
        ]))),
    ),
    (
        "clones",
        wire::Schema::Map16(&wire::Schema::List(&wire::Schema::Obj(&[
            ("key", wire::Schema::Dyn),
            ("at", wire::Schema::Dyn),
            ("fp", wire::Schema::Dyn),
        ]))),
    ),
    ("clonesPending", wire::Schema::Map16(&wire::Schema::Num)),
]);

/// `keyClones` over the binary wire.
#[napi(js_name = "keyClonesWire")]
pub fn key_clones_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let party: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_KEY_CLONES_0.inner()))?;
        let prev: serde_json::Value = wire::read_value(r, &S_KEY_CLONES_1)?;
        let out = &port::key_clones(party, prev)?;
        wire::write_value(w, out, &S_KEY_CLONES_OUT)?;
        Ok(())
    })
}

static S_READ_PARTY5_OUT: wire::Schema =
    wire::Schema::OptJs(&wire::Schema::List(&wire::Schema::Obj(&[
        ("key", wire::Schema::Str16),
        ("pid", wire::Schema::Num),
        ("species", wire::Schema::Num),
        ("nickname", wire::Schema::Str16),
        ("isEgg", wire::Schema::Bool),
        ("item", wire::Schema::Num),
        ("itemOwn", wire::Schema::OptJs(&wire::Schema::Bool)),
        ("itemName", wire::Schema::OptJs(&wire::Schema::Str16)),
        ("moves", wire::Schema::List(&wire::Schema::Num)),
        ("metLocation", wire::Schema::Num),
        ("eggLocation", wire::Schema::Num),
        ("metLevel", wire::Schema::Num),
        ("gender", wire::Schema::Str16),
        ("shiny", wire::Schema::Bool),
        ("status", wire::Schema::Num),
        ("level", wire::Schema::Num),
        ("hp", wire::Schema::Num),
        ("maxHp", wire::Schema::Num),
        ("form", wire::Schema::OptJs(&wire::Schema::Num)),
        (
            "summary",
            wire::Schema::Obj(&[
                ("nature", wire::Schema::OptJs(&wire::Schema::Num)),
                ("ivs", wire::Schema::List(&wire::Schema::Dyn)),
                ("evs", wire::Schema::List(&wire::Schema::Dyn)),
                ("ability", wire::Schema::OptJs(&wire::Schema::Num)),
            ]),
        ),
    ])));

/// `readParty5` over the binary wire.
#[napi(js_name = "readParty5Wire")]
pub fn read_party5_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let ram_hex: String = r.string16()?;
        let tables: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let out = &port::read_party5(ram_hex, tables)?;
        match out {
            Some(x0) => {
                w.tag(1);
                w.tag(1);
                w.count(x0.len());
                for x1 in x0.iter() {
                    wire::write_value(w, x1, S_READ_PARTY5_OUT.inner().inner())?;
                }
            }
            None => w.tag(2),
        }
        Ok(())
    })
}

/// `scanParty5` over the binary wire.
#[napi(js_name = "scanParty5Wire")]
pub fn scan_party5_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let ram_hex: String = r.string16()?;
        let tables: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let limit: f64 = r.f64()?;
        let out = &port::scan_party5(ram_hex, tables, limit)?;
        w.tag(1);
        w.count(out.len());
        for x0 in out.iter() {
            w.f64(*x0);
        }
        Ok(())
    })
}

static S_OWNED_COPY5_OUT: wire::Schema = wire::Schema::Obj(&[
    ("owned", wire::Schema::Bool),
    ("trainer", wire::Schema::OptJs(&wire::Schema::Str16)),
]);

/// `ownedCopy5` over the binary wire.
#[napi(js_name = "ownedCopy5Wire")]
pub fn owned_copy5_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let ram_hex: String = r.string16()?;
        let tables: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let out = &port::owned_copy5(ram_hex, tables)?;
        wire::write_value(w, out, &S_OWNED_COPY5_OUT)?;
        Ok(())
    })
}

static S_PLAYER_PARTY5_0: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::Str16),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::Num),
    ("itemOwn", wire::Schema::OptJs(&wire::Schema::Bool)),
    ("itemName", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("metLocation", wire::Schema::Num),
    ("eggLocation", wire::Schema::Num),
    ("metLevel", wire::Schema::Num),
    ("gender", wire::Schema::Str16),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::Obj(&[
            ("nature", wire::Schema::OptJs(&wire::Schema::Num)),
            ("ivs", wire::Schema::List(&wire::Schema::Num)),
            ("evs", wire::Schema::List(&wire::Schema::Num)),
            ("ability", wire::Schema::OptJs(&wire::Schema::Num)),
        ]),
    ),
]));
static S_PLAYER_PARTY5_1: wire::Schema = wire::Schema::Dyn;

/// `playerParty5` over the binary wire.
#[napi(js_name = "playerParty5Wire")]
pub fn player_party5_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let party: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_PLAYER_PARTY5_0.inner()))?;
        let opts: serde_json::Value = wire::read_value(r, &S_PLAYER_PARTY5_1)?;
        let out = &port::player_party5(party, opts)?;
        w.bool(*out);
        Ok(())
    })
}

static S_CONFIRM_FAINTS_0: wire::Schema = wire::Schema::List(&wire::Schema::Obj(&[
    ("key", wire::Schema::Str16),
    ("pid", wire::Schema::Num),
    ("species", wire::Schema::Num),
    ("nickname", wire::Schema::Str16),
    ("isEgg", wire::Schema::Bool),
    ("item", wire::Schema::Num),
    ("itemOwn", wire::Schema::OptJs(&wire::Schema::Bool)),
    ("itemName", wire::Schema::OptJs(&wire::Schema::Str16)),
    ("moves", wire::Schema::List(&wire::Schema::Num)),
    ("metLocation", wire::Schema::Num),
    ("eggLocation", wire::Schema::Num),
    ("metLevel", wire::Schema::Num),
    ("gender", wire::Schema::Str16),
    ("shiny", wire::Schema::Bool),
    ("status", wire::Schema::Num),
    ("level", wire::Schema::Num),
    ("hp", wire::Schema::Num),
    ("maxHp", wire::Schema::Num),
    ("form", wire::Schema::OptJs(&wire::Schema::Num)),
    (
        "summary",
        wire::Schema::Obj(&[
            ("nature", wire::Schema::OptJs(&wire::Schema::Num)),
            ("ivs", wire::Schema::List(&wire::Schema::Num)),
            ("evs", wire::Schema::List(&wire::Schema::Num)),
            ("ability", wire::Schema::OptJs(&wire::Schema::Num)),
        ]),
    ),
]));
static S_CONFIRM_FAINTS_1: wire::Schema = wire::Schema::Dyn;
static S_CONFIRM_FAINTS_OUT: wire::Schema = wire::Schema::Obj(&[
    (
        "party",
        wire::Schema::List(&wire::Schema::Obj(&[
            ("key", wire::Schema::Str16),
            ("pid", wire::Schema::Num),
            ("species", wire::Schema::Num),
            ("nickname", wire::Schema::Str16),
            ("isEgg", wire::Schema::Bool),
            ("item", wire::Schema::Num),
            ("itemOwn", wire::Schema::OptJs(&wire::Schema::Bool)),
            ("itemName", wire::Schema::OptJs(&wire::Schema::Str16)),
            ("moves", wire::Schema::List(&wire::Schema::Num)),
            ("metLocation", wire::Schema::Num),
            ("eggLocation", wire::Schema::Num),
            ("metLevel", wire::Schema::Num),
            ("gender", wire::Schema::Str16),
            ("shiny", wire::Schema::Bool),
            ("status", wire::Schema::Num),
            ("level", wire::Schema::Num),
            ("hp", wire::Schema::Num),
            ("maxHp", wire::Schema::Num),
            ("form", wire::Schema::OptJs(&wire::Schema::Num)),
            (
                "summary",
                wire::Schema::Obj(&[
                    ("nature", wire::Schema::Dyn),
                    ("ivs", wire::Schema::Dyn),
                    ("evs", wire::Schema::Dyn),
                    ("ability", wire::Schema::Dyn),
                ]),
            ),
        ])),
    ),
    ("hp", wire::Schema::Map16(&wire::Schema::Num)),
    ("zero", wire::Schema::List(&wire::Schema::Str16)),
]);

/// `confirmFaints` over the binary wire.
#[napi(js_name = "confirmFaintsWire")]
pub fn confirm_faints_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let party: Vec<serde_json::Value> =
            r.list(|r| wire::read_value(r, S_CONFIRM_FAINTS_0.inner()))?;
        let prev: serde_json::Value = wire::read_value(r, &S_CONFIRM_FAINTS_1)?;
        let held: bool = r.bool()?;
        let out = &port::confirm_faints(party, prev, held)?;
        wire::write_value(w, out, &S_CONFIRM_FAINTS_OUT)?;
        Ok(())
    })
}
