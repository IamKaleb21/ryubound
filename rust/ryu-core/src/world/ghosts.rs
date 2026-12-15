//! The ghost NPCs the patched ROM adds to every zone: which friend each stands for, which sprite
//! it wears and the far grid tile it spawns on.
//!
//! One definition shared by the ROM patcher ([`super::rom`]), the save cleaner and the ghost driver:
//! the patched zone event files, the `.sav` snapshot and the live field objects all identify a
//! ghost by these numbers.

/// How many friends can be shown at once: each slot has a male and a female ghost, one per game.
pub const FRIEND_SLOTS: usize = 3;

/// How many ghost NPC entries the patched ROM appends to every zone's event file.
pub const GHOST_COUNT: usize = FRIEND_SLOTS * 2;

/// The uids the ghost NPCs use, in append order. They stay within one byte because the `.sav`
/// snapshot keeps only the low byte of an object's uid (spike 4).
pub const GHOST_UIDS: [u16; GHOST_COUNT] = [0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5];

/// The male protagonist's field sprite id (Nate).
pub const SPRITE_MALE: u16 = 239;

/// The female protagonist's field sprite id (Rosa).
pub const SPRITE_FEMALE: u16 = 240;

/// The far, unreachable grid tile every ghost spawns on: off-screen, so it blocks nothing and
/// answers no A press until the driver moves its render position next to a friend.
pub const SENTINEL_X: u16 = 200;

/// The z half of the far grid tile (see [`SENTINEL_X`]).
pub const SENTINEL_Z: u16 = 200;

/// [`SENTINEL_X`], [`SENTINEL_Z`] as `(gridX, gridZ)`.
pub const SENTINEL: (u16, u16) = (SENTINEL_X, SENTINEL_Z);

/// One ghost NPC entry: its event uid, its sprite and the friend slot it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GhostSlot {
    /// The event uid of the NPC entry (`+0x00 u16`).
    pub uid: u16,
    /// The field sprite id of the NPC entry (`+0x02 u16`).
    pub sprite: u16,
    /// The friend slot (0..[`FRIEND_SLOTS`]) this ghost shows.
    pub friend_slot: u8,
    /// The far grid tile `(gridX, gridZ)` the entry spawns on (`+0x1C`, `+0x1E`).
    pub sentinel: (u16, u16),
}

/// The ghost entries every patched zone gets, in the order they are appended: for each friend slot
/// a male ghost and a female ghost.
pub const GHOST_SLOTS: [GhostSlot; GHOST_COUNT] = [
    GhostSlot { uid: GHOST_UIDS[0], sprite: SPRITE_MALE, friend_slot: 0, sentinel: SENTINEL },
    GhostSlot { uid: GHOST_UIDS[1], sprite: SPRITE_FEMALE, friend_slot: 0, sentinel: SENTINEL },
    GhostSlot { uid: GHOST_UIDS[2], sprite: SPRITE_MALE, friend_slot: 1, sentinel: SENTINEL },
    GhostSlot { uid: GHOST_UIDS[3], sprite: SPRITE_FEMALE, friend_slot: 1, sentinel: SENTINEL },
    GhostSlot { uid: GHOST_UIDS[4], sprite: SPRITE_MALE, friend_slot: 2, sentinel: SENTINEL },
    GhostSlot { uid: GHOST_UIDS[5], sprite: SPRITE_FEMALE, friend_slot: 2, sentinel: SENTINEL },
];

/// The ghost entries every patched zone gets.
pub fn ghost_slots() -> &'static [GhostSlot; GHOST_COUNT] {
    &GHOST_SLOTS
}

/// Whether `uid` is one of the ghost NPC uids.
pub fn is_ghost_uid(uid: u16) -> bool {
    GHOST_UIDS.contains(&uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghost_slots_cover_three_friends_with_both_protagonists() {
        let uids: Vec<u16> = GHOST_SLOTS.iter().map(|slot| slot.uid).collect();
        assert_eq!(uids, vec![0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5]);
        let sprites: Vec<u16> = GHOST_SLOTS.iter().map(|slot| slot.sprite).collect();
        assert_eq!(sprites, vec![239, 240, 239, 240, 239, 240]);
        let slots: Vec<u8> = GHOST_SLOTS.iter().map(|slot| slot.friend_slot).collect();
        assert_eq!(slots, vec![0, 0, 1, 1, 2, 2]);
        for slot in ghost_slots() {
            assert_eq!(slot.sentinel, (200, 200));
        }
        assert!(is_ghost_uid(0xf0) && is_ghost_uid(0xf5));
        assert!(!is_ghost_uid(0xef) && !is_ghost_uid(0xf6));
    }
}
