//! Game-state reading for ryu: what the frontend sends to the relay, read from DS main RAM and the ROM.
//!
//! - [`party`]: the player's team and confirmed faints (uses the [`port::party5`] module).
//! - [`progress`]: badges and current zone.
//! - [`names`]: species names read from the ROM's own text archives, plus the Gen 5 text encoder
//!   and one-language text bank append used by the script message patch.
//! - [`places`]: zone (place) names read from the ROM's own zone and text tables.
//! - [`battle`]: whether a battle is running, from the battle code the ROM's own overlays locate.
//! - [`fight`]: the battle itself (wild or trainer, the foe, who is out), from the Gen 5 battle structs.
//! - [`types`]: the species types, forms and catch rates the ROM's own personal data holds.
//! - [`chart`]: type effectiveness, from souldew's type chart.
//! - [`moves`]: a move's name, type, power and class: the ROM's own table when a caller installs it,
//!   the data souldew bundles (PokéAPI) as the fallback.
//! - [`catch`]: the chance one ball catches a wild Pokémon.
//! - [`caps`]: Boundless Black 2's level caps.
//! - [`world`]: the shared world: the ghost NPC table, the in-game link contract (script id,
//!   local variables, link menu and trade script, link texts and offer-record reader), the pure
//!   ROM patcher that adds ghosts to every zone, the link texts to the script message bank and the
//!   link menu script to global script 10250, and the pure save cleaner that removes ghosts from a
//!   save image (checksums and seal).
//! - [`port`]: the souldew Gen 5 party and battle readers, as plain modules.

pub mod battle;
pub mod caps;
pub mod catch;
pub mod chart;
pub mod fight;
pub mod moves;
pub mod names;
pub mod party;
pub mod places;
pub mod port;
pub mod progress;
pub mod types;
pub mod world;
