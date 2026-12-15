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
/// snapshot keeps only the low byte of an object's uid (spike 4), and stay out of the engine's
/// reserved 0xF0..=0xFF range (0xFF player, 0xF0 follower) and of every uid any real zone uses.
pub const GHOST_UIDS: [u16; GHOST_COUNT] = [0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5];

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
        assert_eq!(uids, vec![0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5]);
        let sprites: Vec<u16> = GHOST_SLOTS.iter().map(|slot| slot.sprite).collect();
        assert_eq!(sprites, vec![239, 240, 239, 240, 239, 240]);
        let slots: Vec<u8> = GHOST_SLOTS.iter().map(|slot| slot.friend_slot).collect();
        assert_eq!(slots, vec![0, 0, 1, 1, 2, 2]);
        for slot in ghost_slots() {
            assert_eq!(slot.sentinel, (200, 200));
        }
        assert!(is_ghost_uid(0xc0) && is_ghost_uid(0xc5));
        assert!(!is_ghost_uid(0xbf) && !is_ghost_uid(0xc6));
    }

    #[test]
    fn ghost_uids_stay_outside_the_engine_reserved_f0_to_ff_range() {
        // The player object id is 0xFF and the follower's is 0xF0; ghosts must not collide with
        // any engine-reserved event id.
        for uid in GHOST_UIDS {
            assert!(uid < 0xf0, "ghost uid {uid:#x} is in the engine-reserved range");
        }
        assert!(GHOST_UIDS.windows(2).all(|pair| pair[1] == pair[0] + 1));
    }

    #[test]
    #[ignore = "reads the ROM named by RYU_ROM (512 MB, read only)"]
    fn ghost_uids_are_unused_by_every_zone_file_of_the_real_rom() {
        use std::collections::HashSet;
        let path = std::env::var("RYU_ROM").expect("RYU_ROM: the .nds to read");
        let rom = std::fs::read(&path).expect("the ROM");
        let archive = crate::names::nds_file(&rom, crate::world::rom::ZONE_EVENTS_PATH)
            .expect("file system")
            .expect("zone events archive");
        let files = crate::names::narc_files(archive).expect("narc files");
        let mut used = HashSet::new();
        for file in &files {
            if file.len() < 8 {
                continue;
            }
            let init = u32::from_le_bytes([file[0], file[1], file[2], file[3]]) as usize;
            let (bg, npc, warp, trigger) = (
                usize::from(file[4]),
                usize::from(file[5]),
                usize::from(file[6]),
                usize::from(file[7]),
            );
            let sections_end = 8 + bg * 0x14 + npc * 0x24 + warp * 0x14 + trigger * 0x16;
            if init + 4 != sections_end || init + 4 > file.len() {
                continue;
            }
            let npc_start = 8 + bg * 0x14;
            for i in 0..npc {
                let at = npc_start + i * 0x24;
                let uid = u16::from_le_bytes([file[at], file[at + 1]]);
                used.insert(uid);
            }
        }
        for uid in GHOST_UIDS {
            assert!(!used.contains(&uid), "the real ROM already uses ghost uid {uid:#x}");
        }
    }
}
