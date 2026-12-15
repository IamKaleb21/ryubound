//! Shared-world support: the ROM-side ghost NPC tables and the patcher that adds them to a ROM.
//!
//! - [`ghosts`]: the ghost entries the patched ROM adds to every zone, shared by the patcher, the
//!   save cleaner and the ghost driver.
//! - [`rom`]: a pure ROM patcher that appends those entries to every zone event file, relocates
//!   the rebuilt zone archive into the ROM padding and updates the file table and header.

pub mod ghosts;
pub mod rom;
