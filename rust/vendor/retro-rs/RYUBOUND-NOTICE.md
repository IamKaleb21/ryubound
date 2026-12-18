# Vendored retro-rs 0.7.1

Source: https://crates.io/crates/retro-rs/0.7.1 (https://github.com/JoeOsborn/retro-rs), Apache-2.0 (LICENSE-APACHE).

Modified by Ryubound: casts (`as _` / `as u32`) where the crate assumed the libretro C enums
(`retro_key`, `retro_mod`) are `u32`. bindgen produces `u32` on Linux but `i32` on MSVC (Windows),
where the unmodified crate does not compile. All values are non-negative, so the casts are lossless.
Files touched: src/input.rs, src/emulator.rs. Nothing else changed. Used through `[patch.crates-io]`
in rust/Cargo.toml.
