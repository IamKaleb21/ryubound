//! Game-state reading for ryu: what the frontend sends to the relay, read from DS main RAM and the ROM.
//!
//! - [`party`]: the player's team and confirmed faints (wraps the gated `party5-rs` port).
//! - [`progress`]: badges and current zone.
//! - [`names`]: species names read from the ROM's own text archives.
//! - [`places`]: zone (place) names read from the ROM's own zone and text tables.
//! - [`battle`]: whether a battle is running, from the battle code the ROM's own overlays locate.
//! - [`fight`]: the battle itself (wild or trainer, the foe, who is out), from the Gen 5 battle structs.

pub mod battle;
pub mod fight;
pub mod names;
pub mod party;
pub mod places;
pub mod progress;
