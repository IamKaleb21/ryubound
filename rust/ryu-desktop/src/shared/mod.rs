//! The shared world: friends' positions over the relay, ghosts rendered in the local field, the
//! patched ROM image that gives the game its hidden ghost NPCs, and the save cleaning that keeps
//! ghost records out of the player's save.
//!
//! The pure parts live here so they can be tested without a core:
//!
//! - [`pos`]: the L15 `pos` message, its change/rate filter and the local player read.
//! - [`ghost`]: friend slots, sprite choice, interpolation and the ghost RAM plan.
//! - [`romcache`]: the cached patched ROM image under `$XDG_CACHE_HOME/ryubound/rom`.
//! - [`saveclean`]: the start and save-settle ghost cleaning decisions.
//! - [`runtime`]: the thin emulator-thread glue that wires those to the core, the relay and the
//!   page's text path.

pub mod ghost;
pub mod ingame;
pub mod link_contract;
pub mod pos;
pub mod romcache;
pub mod runtime;
pub mod saveclean;
