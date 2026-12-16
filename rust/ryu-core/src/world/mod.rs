//! The shared world: friends shown as ghost NPCs on the local player's map.
//!
//! - [`ghosts`]: the ghost entries the patched ROM adds to every zone, shared by the patcher, the
//!   save cleaner and the ghost driver.
//! - [`link`]: the in-game link contract: script id, local variables, the link menu and trade
//!   script bytes, the appended link texts and the reader of the ROM's in-game trade offer records,
//!   shared by the patcher and the app.
//! - [`rom`]: a pure ROM patcher that appends those entries to every zone event file, appends the
//!   link texts to the script message bank, replaces global script 10250 with the link menu script,
//!   relocates the rebuilt archives into the ROM padding and updates the file table and header.
//! - [`save`]: a pure save cleaner that removes ghost records the game snapshotted into a save,
//!   recomputes its checksums and Boundless' seal, and validates the result.

pub mod ghosts;
pub mod link;
pub mod rom;
pub mod save;
