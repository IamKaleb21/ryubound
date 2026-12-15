//! The shared world: friends shown as ghost NPCs on the local player's map.
//!
//! - [`ghosts`]: the ghost entries the patched ROM adds to every zone, shared by the patcher, the
//!   save cleaner and the ghost driver.
//! - [`rom`]: a pure ROM patcher that appends those entries to every zone event file, relocates
//!   the rebuilt zone archive into the ROM padding and updates the file table and header.
//! - [`save`]: a pure save cleaner that removes ghost records the game snapshotted into a save,
//!   recomputes its checksums and Boundless' seal, and validates the result.

pub mod ghosts;
pub mod rom;
pub mod save;
