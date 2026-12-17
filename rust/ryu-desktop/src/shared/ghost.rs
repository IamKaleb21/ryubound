//! The ghost driver: which friend each ghost slot shows, how its ghost walks toward the friend's
//! latest position, and the exact RAM writes that move it without touching its grid tile.
//!
//! One friend slot has two ghost entries in the patched ROM (male 239 and female 240); the driver
//! picks the one whose sprite matches the friend and keeps the other at the sentinel tile. The
//! grid tile (`+0x40/+0x42/+0x44`) is never written, so collisions and A presses still use the far
//! unreachable tile.

use std::collections::{HashMap, HashSet};

use ryu_core::world::ghosts::{GHOST_COUNT, GHOST_SLOTS, FRIEND_SLOTS};

use super::pos::{
    FIELD_OBJECT_BASE, FIELD_OBJECT_COUNT, FIELD_OBJECT_STRIDE, OBJECT_FACING, OBJECT_SPRITE,
    OBJECT_UID, OBJECT_WORLD_X, OBJECT_WORLD_Y,
};

/// Friends who sent no position in this many emulated frames (~10 min at 60 fps) leave their slot.
/// A friend in a menu, a battle or a cutscene sends no position, so their ghost stays where they
/// last stood; a friend who leaves the room is removed at once by the relay `presence`, and this
/// is only the backstop for a silent one.
pub const RECENT_FRAMES: u64 = 36_000;

/// Walking speed: one tile per 16 emulated frames.
pub const WALK_SPEED: f64 = 1.0 / 16.0;

/// A friend farther than this many tiles from its ghost snaps instead of gliding.
pub const SNAP_DISTANCE: f64 = 4.0;

/// The sentinel tile coordinate in tiles (same tile as the far grid, off-screen).
pub const SENTINEL_TILE: f64 = 200.0;

/// The default facing written for a ghost hidden at the sentinel (down).
pub const SENTINEL_FACING: u16 = 1;

/// One friend's latest published position (L15 `pos`).
#[derive(Debug, Clone, PartialEq)]
pub struct FriendPos {
    pub zone: u32,
    pub x: f64,
    pub y: f64,
    /// 0 up, 1 down, 2 left, 3 right.
    pub facing: u8,
    /// 239 male, 240 female.
    pub sprite: u16,
    pub moving: bool,
}

/// One ghost object's desired world state: its event uid, the slot's sprite (so a live object is
/// matched only when both agree), its 16.16 position in tiles and facing.
#[derive(Debug, Clone, PartialEq)]
pub struct GhostWrite {
    pub uid: u16,
    pub sprite: u16,
    pub x: f64,
    pub y: f64,
    pub facing: u16,
}

/// One friend whose ghost is drawn this frame, with the entry (uid + sprite) it uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownGhost {
    pub friend: String,
    pub uid: u16,
    pub sprite: u16,
}

/// What one [`GhostDriver::step`] produced: the writes to apply and the friends being shown.
#[derive(Debug, Clone, PartialEq)]
pub struct GhostUpdate {
    pub writes: Vec<GhostWrite>,
    pub shown: Vec<String>,
    /// The ghost object each shown friend is drawn through (for the in-game trigger lookup).
    pub shown_ghosts: Vec<ShownGhost>,
}

/// Convert tile coordinates to the game's 16.16 fixed-point word.
#[must_use]
pub fn tiles_to_fixed(tiles: f64) -> u32 {
    let value = (tiles * 65536.0).round();
    if value <= 0.0 {
        0
    } else if value >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        value as u32
    }
}

#[derive(Debug, Clone, Copy)]
struct Current {
    x: f64,
    y: f64,
}

impl Current {
    fn sentinel() -> Current {
        Current {
            x: SENTINEL_TILE,
            y: SENTINEL_TILE,
        }
    }
}

#[derive(Debug, Clone)]
struct Seen {
    pos: FriendPos,
    frame: u64,
}

/// The pure ghost driver: friend slot assignment, sprite choice, interpolation and hides.
pub struct GhostDriver {
    friends: HashMap<String, Seen>,
    assigned: [Option<String>; FRIEND_SLOTS],
    warned_ignored: HashSet<String>,
    current: [Current; GHOST_COUNT],
    last_zone: Option<u32>,
    /// Ghosts that were written away from the sentinel and must be hidden if the driver stops.
    in_field: bool,
}

impl GhostDriver {
    #[must_use]
    pub fn new() -> GhostDriver {
        GhostDriver {
            friends: HashMap::new(),
            assigned: [None, None, None],
            warned_ignored: HashSet::new(),
            current: [Current::sentinel(); GHOST_COUNT],
            last_zone: None,
            in_field: false,
        }
    }

    /// Record a friend's latest `pos` at `frame`.
    pub fn observe_pos(&mut self, name: &str, pos: FriendPos, frame: u64) {
        self.friends.insert(name.to_string(), Seen { pos, frame });
    }

    /// Remove a friend immediately (relay presence said they left).
    pub fn friend_left(&mut self, name: &str) {
        self.friends.remove(name);
        for slot in &mut self.assigned {
            if slot.as_deref() == Some(name) {
                *slot = None;
            }
        }
    }

    /// Whether this friend is still known (recent, and not removed by a relay presence).
    #[must_use]
    pub fn has_friend(&self, name: &str) -> bool {
        self.friends.contains_key(name)
    }

    /// Keep only friends still present in the relay's online list.
    pub fn retain_online(&mut self, online: &[String]) {
        let leaving: Vec<String> = self
            .friends
            .keys()
            .filter(|name| !online.iter().any(|present| present == *name))
            .cloned()
            .collect();
        for name in leaving {
            self.friend_left(&name);
        }
    }

    /// Assign recent friends to slots 0..2: sorted by name on a free slot, keeping a friend's
    /// slot while it stays recent. A 4th recent friend gets no slot and is logged once.
    pub fn slots(&mut self, frame: u64) -> [Option<String>; FRIEND_SLOTS] {
        let friends = &self.friends;
        for slot in &mut self.assigned {
            if let Some(name) = slot
                && !friends.get(name).is_some_and(|seen| {
                    frame.saturating_sub(seen.frame) <= RECENT_FRAMES
                })
            {
                *slot = None;
            }
        }
        let mut unassigned: Vec<String> = self
            .friends
            .iter()
            .filter(|(name, seen)| {
                frame.saturating_sub(seen.frame) <= RECENT_FRAMES
                    && !self.assigned.iter().any(|slot| slot.as_deref() == Some(name.as_str()))
            })
            .map(|(name, _)| name.clone())
            .collect();
        unassigned.sort();
        let mut waiting = Vec::new();
        for name in unassigned {
            if let Some(slot) = self.assigned.iter_mut().find(|slot| slot.is_none()) {
                *slot = Some(name);
            } else {
                waiting.push(name);
            }
        }
        for name in waiting {
            if self.warned_ignored.insert(name.clone()) {
                eprintln!("world: {name} has no ghost slot (only {FRIEND_SLOTS} friends can be shown)");
            }
        }
        self.assigned.clone()
    }

    /// One frame in the field at `zone` (`None` when the in-field rule fails): every ghost object
    /// gets its world position and facing; friends on another map and unused slots sit at the
    /// sentinel. When the field gate fails nothing is written (ghosts stay at the sentinel and the
    /// array is rebuilt on the next map load).
    pub fn step(&mut self, frame: u64, zone: Option<u32>) -> GhostUpdate {
        let Some(zone) = zone else {
            self.in_field = false;
            self.last_zone = None;
            self.current = [Current::sentinel(); GHOST_COUNT];
            return GhostUpdate {
                writes: Vec::new(),
                shown: Vec::new(),
                shown_ghosts: Vec::new(),
            };
        };
        if !self.in_field || self.last_zone != Some(zone) {
            self.current = [Current::sentinel(); GHOST_COUNT];
            self.in_field = true;
            self.last_zone = Some(zone);
        }
        let slots = self.slots(frame);
        let mut writes = Vec::with_capacity(GHOST_COUNT);
        let mut shown = Vec::new();
        let mut shown_ghosts = Vec::new();
        for (index, ghost) in GHOST_SLOTS.iter().enumerate() {
            let friend: Option<(String, FriendPos)> = slots[usize::from(ghost.friend_slot)]
                .as_ref()
                .and_then(|name| {
                    self.friends
                        .get(name)
                        .map(|seen| (name.clone(), seen.pos.clone()))
                });
            let desired = match friend {
                Some((name, pos)) if pos.sprite == ghost.sprite && pos.zone == zone => {
                    if !shown.contains(&name) {
                        shown.push(name.clone());
                        shown_ghosts.push(ShownGhost {
                            friend: name,
                            uid: ghost.uid,
                            sprite: ghost.sprite,
                        });
                    }
                    let current = self.advance(index, (pos.x, pos.y));
                    (current.0, current.1, u16::from(pos.facing))
                }
                _ => {
                    self.current[index] = Current::sentinel();
                    (SENTINEL_TILE, SENTINEL_TILE, SENTINEL_FACING)
                }
            };
            writes.push(GhostWrite {
                uid: ghost.uid,
                sprite: ghost.sprite,
                x: desired.0,
                y: desired.1,
                facing: desired.2,
            });
        }
        GhostUpdate {
            writes,
            shown,
            shown_ghosts,
        }
    }

    /// Hide every ghost at the sentinel once, then produce no writes (the driver is off).
    pub fn deactivate(&mut self) -> Vec<GhostWrite> {
        self.in_field = false;
        self.last_zone = None;
        self.hide_all()
    }

    /// The switched-off hide plan, gated by the same field gate as every other ghost write: when
    /// the field gate fails, write nothing and keep the pending hide until the field holds again.
    pub fn deactivate_in_field(&mut self, zone: Option<u32>) -> Vec<GhostWrite> {
        if zone.is_none() {
            return Vec::new();
        }
        self.deactivate()
    }

    fn hide_all(&mut self) -> Vec<GhostWrite> {
        if !self.in_field && self.current.iter().all(|c| c.x == SENTINEL_TILE && c.y == SENTINEL_TILE)
        {
            return Vec::new();
        }
        self.current = [Current::sentinel(); GHOST_COUNT];
        GHOST_SLOTS
            .iter()
            .map(|ghost| GhostWrite {
                uid: ghost.uid,
                sprite: ghost.sprite,
                x: SENTINEL_TILE,
                y: SENTINEL_TILE,
                facing: SENTINEL_FACING,
            })
            .collect()
    }

    fn advance(&mut self, index: usize, target: (f64, f64)) -> (f64, f64) {
        let current = &mut self.current[index];
        let dx = target.0 - current.x;
        let dy = target.1 - current.y;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance > SNAP_DISTANCE || distance <= WALK_SPEED {
            current.x = target.0;
            current.y = target.1;
        } else if distance > 0.0 {
            current.x += dx / distance * WALK_SPEED;
            current.y += dy / distance * WALK_SPEED;
        }
        (current.x, current.y)
    }
}

impl Default for GhostDriver {
    fn default() -> Self {
        GhostDriver::new()
    }
}

/// One planned RAM write: an absolute DS address and the bytes to place there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RamWrite {
    pub addr: u32,
    pub bytes: Vec<u8>,
}

fn read_u16(ram: &[u8], addr: u32) -> Option<u16> {
    let at = addr.checked_sub(crate::emu::ram::DS_RAM_START)? as usize;
    let bytes = ram.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(ram: &[u8], addr: u32) -> Option<u32> {
    let at = addr.checked_sub(crate::emu::ram::DS_RAM_START)? as usize;
    let bytes = ram.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The live field object of a ghost, found by its uid AND its slot's sprite (the array is
/// rebuilt on map change, so it is searched every time; the follower shares uid 0xF0 and the
/// player 0xFF, so uid alone is never enough).
#[must_use]
pub fn find_ghost_object(ram: &[u8], uid: u16, sprite: u16) -> Option<u32> {
    for slot in 0..FIELD_OBJECT_COUNT {
        let base = FIELD_OBJECT_BASE + slot as u32 * FIELD_OBJECT_STRIDE;
        if read_u16(ram, base + OBJECT_UID) == Some(uid)
            && read_u32(ram, base + OBJECT_SPRITE) == Some(u32::from(sprite))
        {
            return Some(base);
        }
    }
    None
}

/// Plan the RAM writes for the live ghost objects: find each ghost by its uid AND its slot's
/// sprite in the field object array (the array is rebuilt on map change, so it is searched every
/// time; the follower shares uid 0xF0 and the player 0xFF, so uid alone is never enough) and write
/// only its facing words (`+0x1C/+0x1E/+0x20`) and 16.16 world position (`+0x48`/`+0x50`). The
/// grid tile (`+0x40/+0x42/+0x44`), flags and every other object are never written.
#[must_use]
pub fn plan_ghost_writes(ram: &[u8], writes: &[GhostWrite]) -> Vec<RamWrite> {
    let mut out = Vec::new();
    for write in writes {
        let Some(base) = find_ghost_object(ram, write.uid, write.sprite) else {
            continue;
        };
        let facing = write.facing.to_le_bytes();
        let mut facing_words = Vec::with_capacity(6);
        for _ in 0..3 {
            facing_words.extend_from_slice(&facing);
        }
        out.push(RamWrite {
            addr: base + OBJECT_FACING,
            bytes: facing_words,
        });
        out.push(RamWrite {
            addr: base + OBJECT_WORLD_X,
            bytes: tiles_to_fixed(write.x).to_le_bytes().to_vec(),
        });
        out.push(RamWrite {
            addr: base + OBJECT_WORLD_Y,
            bytes: tiles_to_fixed(write.y).to_le_bytes().to_vec(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::ram::DS_RAM_START;

    fn friend(zone: u32, x: f64, y: f64, sprite: u16) -> FriendPos {
        FriendPos {
            zone,
            x,
            y,
            facing: 2,
            sprite,
            moving: false,
        }
    }

    fn write_of(writes: &[GhostWrite], uid: u16) -> &GhostWrite {
        writes
            .iter()
            .find(|write| write.uid == uid)
            .unwrap_or_else(|| panic!("no write for uid {uid:#x} in {writes:?}"))
    }

    #[test]
    fn friends_get_sorted_stable_slots_and_a_fourth_gets_none() {
        let mut driver = GhostDriver::new();
        for name in ["carla", "ana", "bea", "dani"] {
            driver.observe_pos(name, friend(443, 1.0, 1.0, 240), 0);
        }
        assert_eq!(
            driver.slots(0),
            [Some("ana".into()), Some("bea".into()), Some("carla".into())],
            "sorted by name, the 4th gets no slot"
        );
        // Everyone keeps the same slot while recent.
        assert_eq!(
            driver.slots(200),
            [Some("ana".into()), Some("bea".into()), Some("carla".into())]
        );
        // ana expires after the silence backstop (last seen frame 0); dani is recent and takes the
        // free slot; the others stay.
        driver.observe_pos("bea", friend(443, 1.0, 1.0, 240), 500);
        driver.observe_pos("carla", friend(443, 1.0, 1.0, 240), 500);
        driver.observe_pos("dani", friend(443, 1.0, 1.0, 240), 500);
        assert_eq!(
            driver.slots(RECENT_FRAMES + 1),
            [Some("dani".into()), Some("bea".into()), Some("carla".into())]
        );
        // Long silence leaves every slot empty.
        assert_eq!(driver.slots(RECENT_FRAMES + 501), [None, None, None]);
    }

    #[test]
    fn the_ghost_with_the_friends_sprite_is_selected_and_the_other_stays_hidden() {
        let mut driver = GhostDriver::new();
        driver.observe_pos("ana", friend(443, 10.0, 10.0, 239), 0);
        let update = driver.step(0, Some(443));
        assert_eq!(update.writes.len(), GHOST_COUNT, "every ghost object is written");
        assert_eq!(update.shown, vec!["ana".to_string()]);
        let male = write_of(&update.writes, 0xc0);
        assert_eq!((male.x, male.y, male.facing), (10.0, 10.0, 2));
        let female = write_of(&update.writes, 0xc1);
        assert_eq!(
            (female.x, female.y),
            (SENTINEL_TILE, SENTINEL_TILE),
            "the other sprite of the same slot stays at the sentinel"
        );

        let mut driver = GhostDriver::new();
        driver.observe_pos("ana", friend(443, 10.0, 10.0, 240), 0);
        let update = driver.step(0, Some(443));
        assert_eq!(
            (write_of(&update.writes, 0xc1).x, write_of(&update.writes, 0xc1).y),
            (10.0, 10.0)
        );
        assert_eq!(
            write_of(&update.writes, 0xc0).x,
            SENTINEL_TILE,
            "female friend uses the female entry"
        );
    }

    #[test]
    fn the_ghost_walks_one_tile_in_sixteen_frames_and_snaps_beyond_four() {
        let mut driver = GhostDriver::new();
        driver.observe_pos("ana", friend(443, 10.0, 10.0, 240), 0);
        let first = driver.step(0, Some(443));
        assert_eq!(write_of(&first.writes, 0xc1).x, 10.0, "far from sentinel: snaps");

        driver.observe_pos("ana", friend(443, 12.0, 10.0, 240), 1);
        for frame in 1..=16 {
            let update = driver.step(frame, Some(443));
            let write = write_of(&update.writes, 0xc1);
            let expected = 10.0 + f64::from(u32::try_from(frame).unwrap()) / 16.0;
            assert!((write.x - expected).abs() < 1e-9, "frame {frame}: x={}", write.x);
            assert_eq!(write.y, 10.0);
            assert_eq!(write.facing, 2);
        }
        // frame 16 reached 11.0, one tile in 16 frames (asserted inside the loop)

        // More than ~4 tiles away snaps at once.
        driver.observe_pos("ana", friend(443, 16.0, 10.0, 240), 17);
        let snapped_update = driver.step(17, Some(443));
        let snapped = write_of(&snapped_update.writes, 0xc1);
        assert_eq!((snapped.x, snapped.y), (16.0, 10.0));
    }

    #[test]
    fn a_friend_on_another_zone_or_an_unused_slot_sits_at_the_sentinel() {
        let mut driver = GhostDriver::new();
        driver.observe_pos("ana", friend(443, 10.0, 10.0, 239), 0);
        driver.step(0, Some(443));

        driver.observe_pos("ana", friend(439, 11.0, 11.0, 239), 1);
        let update = driver.step(1, Some(443));
        assert!(update.shown.is_empty());
        let ghost = write_of(&update.writes, 0xc0);
        assert_eq!((ghost.x, ghost.y), (SENTINEL_TILE, SENTINEL_TILE));
        for uid in [0xc1, 0xc2, 0xc3, 0xc4, 0xc5] {
            let unused = write_of(&update.writes, uid);
            assert_eq!(
                (unused.x, unused.y),
                (SENTINEL_TILE, SENTINEL_TILE),
                "uid {uid:#x} has no friend"
            );
        }
    }

    #[test]
    fn failing_the_field_gate_writes_nothing_at_all() {
        let mut driver = GhostDriver::new();
        driver.observe_pos("ana", friend(443, 10.0, 10.0, 239), 0);
        assert_eq!(driver.step(0, Some(443)).writes.len(), GHOST_COUNT);

        let hidden = driver.step(1, None);
        assert!(hidden.writes.is_empty(), "no writes while the field gate fails");
        assert!(hidden.shown.is_empty());
        let still_none = driver.step(2, None);
        assert!(still_none.writes.is_empty());

        // Back in the field the ghosts are rebuilt from the sentinel.
        let back = driver.step(3, Some(443));
        assert_eq!(back.writes.len(), GHOST_COUNT);
        assert_eq!(write_of(&back.writes, 0xc0).x, 10.0);

        let mut fresh = GhostDriver::new();
        assert!(fresh.deactivate().is_empty(), "an inactive driver writes nothing");
        fresh.observe_pos("ana", friend(443, 10.0, 10.0, 239), 0);
        fresh.step(0, Some(443));
        let writes = fresh.deactivate();
        assert_eq!(
            (write_of(&writes, 0xc0).x, write_of(&writes, 0xc0).y),
            (SENTINEL_TILE, SENTINEL_TILE)
        );
    }

    #[test]
    fn a_quiet_friend_stays_at_their_last_position_until_presence_says_left() {
        let mut driver = GhostDriver::new();
        driver.observe_pos("ana", friend(443, 10.0, 10.0, 239), 0);
        // A friend in a menu or a battle sends no position; their ghost stays where they stood.
        let later = driver.step(3 * 60 * 60, Some(443));
        assert_eq!(later.shown, vec!["ana".to_string()], "still shown after 3 quiet minutes");
        assert_ne!(
            (write_of(&later.writes, 0xc0).x, write_of(&later.writes, 0xc0).y),
            (SENTINEL_TILE, SENTINEL_TILE)
        );
        assert_eq!(driver.step(RECENT_FRAMES, Some(443)).shown, vec!["ana".to_string()]);
        assert!(
            driver.step(RECENT_FRAMES + 1, Some(443)).shown.is_empty(),
            "a friend silent for the whole backstop is dropped"
        );

        driver.observe_pos("ana", friend(443, 10.0, 10.0, 239), 700);
        assert_eq!(driver.step(700, Some(443)).shown, vec!["ana".to_string()]);
        driver.retain_online(&["bea".to_string()]);
        let after = driver.step(701, Some(443));
        assert!(after.shown.is_empty(), "presence removed the friend immediately");
        assert_eq!(
            (write_of(&after.writes, 0xc0).x, write_of(&after.writes, 0xc0).y),
            (SENTINEL_TILE, SENTINEL_TILE)
        );
    }

    #[test]
    fn reentering_the_field_rewrites_every_ghost_object() {
        let mut driver = GhostDriver::new();
        driver.observe_pos("ana", friend(443, 10.0, 10.0, 239), 0);
        assert_eq!(driver.step(0, Some(443)).writes.len(), GHOST_COUNT);
        assert_eq!(
            driver.step(1, Some(443)).writes.len(),
            GHOST_COUNT,
            "the array may have been rebuilt: re-apply the same state"
        );
        // A zone change resets the positions to the sentinel and snaps to the friend.
        driver.observe_pos("ana", friend(439, 7.0, 8.0, 239), 2);
        let update = driver.step(2, Some(439));
        let ghost = write_of(&update.writes, 0xc0);
        assert_eq!((ghost.x, ghost.y), (7.0, 8.0));
        assert_eq!(update.writes.len(), GHOST_COUNT);
    }

    fn put16(ram: &mut [u8], addr: u32, value: u16) {
        let at = (addr - DS_RAM_START) as usize;
        ram[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(ram: &mut [u8], addr: u32, value: u32) {
        let at = (addr - DS_RAM_START) as usize;
        ram[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn read16(ram: &[u8], addr: u32) -> u16 {
        let at = (addr - DS_RAM_START) as usize;
        u16::from_le_bytes([ram[at], ram[at + 1]])
    }

    fn read32(ram: &[u8], addr: u32) -> u32 {
        let at = (addr - DS_RAM_START) as usize;
        u32::from_le_bytes([ram[at], ram[at + 1], ram[at + 2], ram[at + 3]])
    }

    /// A synthetic main RAM with a normal NPC at slot 0 and a ghost at `slot`.
    fn ghost_ram(slot: usize) -> Vec<u8> {
        let mut ram = vec![0u8; 0x0028_8000];
        let other = FIELD_OBJECT_BASE;
        put32(&mut ram, other + 0x04, 3);
        put16(&mut ram, other + OBJECT_UID, 2);
        put32(&mut ram, other + 0x10, 77);
        put16(&mut ram, other + 0x40, 11);
        put16(&mut ram, other + 0x44, 16);

        let base = FIELD_OBJECT_BASE + slot as u32 * FIELD_OBJECT_STRIDE;
        put32(&mut ram, base + 0x04, 3);
        put16(&mut ram, base + OBJECT_UID, 0xc0);
        put16(&mut ram, base + 0x0E, 443);
        put32(&mut ram, base + 0x10, 239);
        put16(&mut ram, base + OBJECT_FACING, 1);
        put16(&mut ram, base + 0x40, 200);
        put16(&mut ram, base + 0x42, 0);
        put16(&mut ram, base + 0x44, 200);
        ram
    }

    #[test]
    fn the_ram_plan_writes_only_facing_and_world_position_of_the_ghost() {
        let ram = ghost_ram(5);
        let base = FIELD_OBJECT_BASE + 5 * FIELD_OBJECT_STRIDE;
        let writes = plan_ghost_writes(
            &ram,
            &[GhostWrite {
                uid: 0xc0,
                sprite: GHOST_SLOTS[0].sprite,
                x: 7.5,
                y: 14.5,
                facing: 3,
            }],
        );
        assert_eq!(writes.len(), 3, "facing words, x and y: {writes:?}");
        let mut expected: Vec<(u32, Vec<u8>)> = vec![
            (base + 0x1C, vec![3, 0, 3, 0, 3, 0]),
            (base + 0x48, 0x0007_8000u32.to_le_bytes().to_vec()),
            (base + 0x50, 0x000E_8000u32.to_le_bytes().to_vec()),
        ];
        expected.sort_by_key(|(addr, _)| *addr);
        let mut got = writes.clone();
        got.sort_by_key(|w| w.addr);
        for (write, (addr, bytes)) in got.iter().zip(expected.iter()) {
            assert_eq!(write.addr, *addr);
            assert_eq!(write.bytes, *bytes);
        }

        let mut after = ram.clone();
        for write in &writes {
            let at = (write.addr - DS_RAM_START) as usize;
            after[at..at + write.bytes.len()].copy_from_slice(&write.bytes);
        }
        assert_eq!(read16(&after, base + 0x1C), 3);
        assert_eq!(read16(&after, base + 0x1E), 3);
        assert_eq!(read16(&after, base + 0x20), 3);
        assert_eq!(read32(&after, base + 0x48), 0x0007_8000);
        assert_eq!(read32(&after, base + 0x50), 0x000E_8000);
        // Grid, flags, uid, zone and sprite untouched.
        assert_eq!(read16(&after, base + 0x40), 200);
        assert_eq!(read16(&after, base + 0x42), 0);
        assert_eq!(read16(&after, base + 0x44), 200);
        assert_eq!(read32(&after, base + 0x04), 3);
        assert_eq!(read16(&after, base + 0x0C), 0xc0);
        assert_eq!(read16(&after, base + 0x0E), 443);
        assert_eq!(read32(&after, base + 0x10), 239);
        // Every other object untouched byte for byte.
        let other = (FIELD_OBJECT_BASE - DS_RAM_START) as usize;
        let slot = (FIELD_OBJECT_BASE - DS_RAM_START) as usize + 5 * FIELD_OBJECT_STRIDE as usize;
        assert_eq!(after[other..other + 0x100], ram[other..other + 0x100]);
        let mut untouched = after.clone();
        untouched[slot..slot + 0x100].copy_from_slice(&ram[slot..slot + 0x100]);
        assert_eq!(untouched, ram, "nothing outside the ghost slot changed");
    }

    #[test]
    fn the_ram_plan_finds_the_ghost_again_after_the_array_is_rebuilt() {
        let old = ghost_ram(5);
        let mut rebuilt = ghost_ram(5);
        let old_base = FIELD_OBJECT_BASE + 5 * FIELD_OBJECT_STRIDE;
        let new_base = FIELD_OBJECT_BASE + 12 * FIELD_OBJECT_STRIDE;
        // Move the ghost slot bytes from 5 to 12 (the old slot becomes zero).
        let ghost_slot = (old_base - DS_RAM_START) as usize;
        let new_slot = (new_base - DS_RAM_START) as usize;
        let bytes = rebuilt[ghost_slot..ghost_slot + 0x100].to_vec();
        rebuilt[ghost_slot..ghost_slot + 0x100].fill(0);
        rebuilt[new_slot..new_slot + 0x100].copy_from_slice(&bytes);

        let plan = plan_ghost_writes(
            &rebuilt,
            &[GhostWrite {
                uid: 0xc0,
                sprite: GHOST_SLOTS[0].sprite,
                x: 8.0,
                y: 9.0,
                facing: 2,
            }],
        );
        assert!(
            plan.iter().any(|w| w.addr == new_base + OBJECT_WORLD_X),
            "found in the rebuilt slot: {plan:?}"
        );
        assert!(
            !plan.iter().any(|w| w.addr >= old_base && w.addr < old_base + 0x100),
            "the old slot is not written"
        );
        // A missing uid plans nothing.
        assert!(plan_ghost_writes(&old, &[GhostWrite { uid: 0xc5, sprite: GHOST_SLOTS[5].sprite, x: 1.0, y: 1.0, facing: 0 }]).is_empty());
    }

    #[test]
    fn a_follower_like_object_with_the_ghost_uid_is_never_written() {
        let mut ram = vec![0u8; 0x0028_8000];
        let follower = FIELD_OBJECT_BASE + 10 * FIELD_OBJECT_STRIDE;
        put32(&mut ram, follower + 0x04, 0x8023);
        put16(&mut ram, follower + OBJECT_UID, GHOST_SLOTS[0].uid);
        put16(&mut ram, follower + 0x0E, 443);
        put32(&mut ram, follower + 0x10, 0x200B);
        put16(&mut ram, follower + OBJECT_FACING, 1);
        put32(&mut ram, follower + 0x48, 0x0007_8000);
        put32(&mut ram, follower + 0x50, 0x000E_8000);
        let before = ram.clone();
        let writes = plan_ghost_writes(
            &ram,
            &[GhostWrite {
                uid: GHOST_SLOTS[0].uid,
                sprite: GHOST_SLOTS[0].sprite,
                x: 1.0,
                y: 2.0,
                facing: 3,
            }],
        );
        assert!(
            writes.is_empty(),
            "the follower (sprite 0x200B) is not a ghost: {writes:?}"
        );
        assert_eq!(ram, before);
    }

    #[test]
    fn tiles_convert_to_16_16_fixed_point() {
        assert_eq!(tiles_to_fixed(7.5), 0x0007_8000);
        assert_eq!(tiles_to_fixed(200.0), 0x00C8_0000);
        assert_eq!(tiles_to_fixed(0.0), 0);
        assert_eq!(tiles_to_fixed(-1.0), 0);
    }

    #[test]
    fn verifier_stationary_players_do_not_vanish() {
        let p = crate::shared::pos::Pos { zone: 443, x: 10.0, y: 10.0,
            facing: 2, sprite: 240, moving: false };
        let mut sender = crate::shared::pos::PosSender::new();
        let mut driver = GhostDriver::new();
        for frame in 0..=301 {
            if sender.observe(frame, &p).is_some() {
                driver.observe_pos("ana", friend(443, p.x, p.y, p.sprite), frame);
            }
            assert_eq!(driver.step(frame, Some(443)).shown, ["ana"], "frame {frame}");
        }
    }
}
