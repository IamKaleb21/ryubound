//! The souldew ports used by ryu-core as plain Rust modules.
//!
//! Ported from souldew (https://github.com/souldewapp/souldew), GPL-3.0:
//! - [`party5`] from `rust/party5-rs/src/port.rs` (souldew `shared/live/parse.mjs`)
//! - [`battle5`] from `rust/battle5-rs/src/port.rs` (souldew `shared/live/battle5.mjs`)
//! - [`battle_g5`] from `rust/battle-g5-rs/src/port.rs` (souldew `shared/live/parse.mjs`)
//!
//! [`js`] and [`utf16`] are the one shared copy of the rust-anything glue the ports used. The
//! recorded `cases.jsonl` fixtures move with their modules and are replayed by the test-only
//! [`replay`] module.
//!
//! The doc comments cite the TypeScript adapters (`rust/adapter/*.ts`) and souldew's JavaScript
//! (`shared/...`) the ports were generated and checked against. Neither is in the tree any more:
//! souldew's files are in its repository, and the adapters, the original port crates and the
//! JavaScript oracle are in this repository's history up to commit 377951e.

pub mod battle5;
pub mod battle_g5;
pub mod js;
pub mod party5;
pub mod utf16;

#[cfg(test)]
mod replay;
