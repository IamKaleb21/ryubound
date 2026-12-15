//! The shared world's position messages (contract L15) and the local player read.
//!
//! Client -> relay: `{"type":"pos","pos":{"zone":u32,"x":f64,"y":f64,"facing":0..3,"sprite":239|240,"moving":bool}}`.
//! Relay -> every other live connection in the room: `{"type":"pos","player":<name>,"pos":<unchanged>}`.
//! Positions are sent at most ~8 times a second and only when something changed.

use serde_json::{Value, json};

pub use ryu_core::world::ghosts::{SPRITE_FEMALE, SPRITE_MALE};

/// Emulated frames between two changed `pos` messages: ~8 per second at the core's 59.8 fps.
pub const POS_INTERVAL_FRAMES: u64 = 8;

/// Emulated frames between unchanged position heartbeats: ~2 seconds at 60 fps.
pub const POS_HEARTBEAT_FRAMES: u64 = 120;

/// One player's published position: map/zone id and tile coordinates (not ROM-specific data).
#[derive(Debug, Clone, PartialEq)]
pub struct Pos {
    /// The zone id the player is in.
    pub zone: u32,
    /// Tile x in the game's 16.16 fixed-point coordinate space, as tiles.
    pub x: f64,
    /// Tile y in tiles.
    pub y: f64,
    /// 0 up, 1 down, 2 left, 3 right.
    pub facing: u8,
    /// The field sprite the local player is wearing (239 male, 240 female).
    pub sprite: u16,
    /// Whether the player is currently walking.
    pub moving: bool,
}

/// One relay `pos` broadcast addressed from `player`.
#[derive(Debug, Clone, PartialEq)]
pub struct PosEnvelope {
    pub player: String,
    pub pos: Pos,
}

/// The `pos` object of an outgoing L15 message.
#[must_use]
pub fn pos_json(pos: &Pos) -> Value {
    json!({
        "zone": pos.zone,
        "x": pos.x,
        "y": pos.y,
        "facing": pos.facing,
        "sprite": pos.sprite,
        "moving": pos.moving,
    })
}

/// One `pos` message: what this player sends to the relay.
#[must_use]
pub fn pos_message(pos: &Pos) -> String {
    json!({ "type": "pos", "pos": pos_json(pos) }).to_string()
}

/// Parse a `pos` object, failing on anything outside the contract (missing fields, a facing
/// outside 0..3, a sprite other than 239/240, non-finite coordinates).
#[must_use]
pub fn parse_pos(value: &Value) -> Option<Pos> {
    let obj = value.as_object()?;
    let zone = obj.get("zone")?.as_u64().and_then(|z| u32::try_from(z).ok())?;
    let x = obj.get("x")?.as_f64()?;
    let y = obj.get("y")?.as_f64()?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let facing = obj.get("facing")?.as_u64()?;
    if facing > 3 {
        return None;
    }
    let sprite = obj.get("sprite")?.as_u64()?;
    if sprite != u64::from(ryu_core::world::ghosts::SPRITE_MALE)
        && sprite != u64::from(ryu_core::world::ghosts::SPRITE_FEMALE)
    {
        return None;
    }
    let moving = obj.get("moving")?.as_bool()?;
    Some(Pos {
        zone,
        x,
        y,
        facing: facing as u8,
        sprite: sprite as u16,
        moving,
    })
}

/// Whether an incoming `pos` from `sender` is this player's own (another connection of the same
/// name): the relay excludes only the sender's connection, so the app ignores its own name.
#[must_use]
pub fn is_own_player(local_name: &str, sender: &str) -> bool {
    sender == local_name
}

/// Whether an incoming `pos` envelope should be applied to the ghost driver.
#[must_use]
pub fn accept_pos(local_name: &str, envelope: &PosEnvelope) -> bool {
    !is_own_player(local_name, &envelope.player)
}

/// The fields that decide "something changed" for one position.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PosKey {
    zone: u32,
    x: u64,
    y: u64,
    facing: u8,
    sprite: u16,
    moving: bool,
}

impl PosKey {
    fn of(pos: &Pos) -> PosKey {
        PosKey {
            zone: pos.zone,
            x: pos.x.to_bits(),
            y: pos.y.to_bits(),
            facing: pos.facing,
            sprite: pos.sprite,
            moving: pos.moving,
        }
    }
}

/// Change/rate filter and heartbeat for this player's outgoing `pos` messages: changed positions
/// go out at most once every `interval` frames, and an unchanged position is resent every
/// `heartbeat` frames so friends do not expire while standing still.
#[derive(Debug, Clone)]
pub struct PosSender {
    interval: u64,
    heartbeat: u64,
    last_frame: Option<u64>,
    last_sent: Option<PosKey>,
}

impl PosSender {
    /// Build a sender with the default ~8 messages per second interval.
    #[must_use]
    pub fn new() -> PosSender {
        PosSender::with_interval(POS_INTERVAL_FRAMES)
    }

    /// Build a sender with an explicit interval in frames (tests use small intervals).
    #[must_use]
    pub fn with_interval(interval: u64) -> PosSender {
        PosSender::with_intervals(interval, POS_HEARTBEAT_FRAMES)
    }

    /// Build a sender with explicit change interval and unchanged heartbeat, in frames.
    #[must_use]
    pub fn with_intervals(interval: u64, heartbeat: u64) -> PosSender {
        PosSender {
            interval: interval.max(1),
            heartbeat: heartbeat.max(1),
            last_frame: None,
            last_sent: None,
        }
    }

    /// Forget what was last sent, so the next observation goes out (used when the switch turns
    /// back on).
    pub fn reset(&mut self) {
        self.last_frame = None;
        self.last_sent = None;
    }

    /// Observe the local position at `frame`: the JSON message to send when the position changed
    /// (rate-limited by `interval`) or when an unchanged heartbeat is due, `None` otherwise.
    pub fn observe(&mut self, frame: u64, pos: &Pos) -> Option<String> {
        let key = PosKey::of(pos);
        if let Some(last) = self.last_frame {
            let elapsed = frame.saturating_sub(last);
            if elapsed < self.interval {
                return None;
            }
            if self.last_sent == Some(key) && elapsed < self.heartbeat {
                return None;
            }
        }
        self.last_frame = Some(frame);
        self.last_sent = Some(key);
        Some(pos_message(pos))
    }
}

impl Default for PosSender {
    fn default() -> Self {
        PosSender::new()
    }
}

/// The local player read from the live state struct and its field object.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalPlayer {
    pub zone: u32,
    pub x: f64,
    pub y: f64,
    /// 0 up, 1 down, 2 left, 3 right.
    pub facing: u8,
    pub sprite: u16,
    pub moving: bool,
}

/// The player state struct in DS main RAM (spike 1: fixed address).
pub const PLAYER_STATE: u32 = 0x0228_0C40;
const PLAYER_ZONE: u32 = 0x04;
const PLAYER_X: u32 = 0x08;
const PLAYER_Y: u32 = 0x10;
const PLAYER_YAW: u32 = 0x1C;

/// The field object array: 64 slots of 0x100 bytes.
pub const FIELD_OBJECT_BASE: u32 = 0x0228_31A0;
pub const FIELD_OBJECT_STRIDE: u32 = 0x100;
pub const FIELD_OBJECT_COUNT: usize = 64;

/// Per-object offsets used by the shared world.
pub const OBJECT_STATE: u32 = 0x08;
pub const OBJECT_UID: u32 = 0x0C;
pub const OBJECT_SPRITE: u32 = 0x10;
pub const OBJECT_FACING: u32 = 0x1C;
pub const OBJECT_WORLD_X: u32 = 0x48;
pub const OBJECT_WORLD_Y: u32 = 0x50;

/// The player's event id in the object array (`+0x0C`).
pub const PLAYER_UID: u16 = 0x00FF;
/// The anim state while walking (`+0x08`; standing is `0x4602`).
pub const STATE_MOVING: u32 = 0x4202;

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

/// Convert the yaw word (`0` up, `0x4000` left, `0x8000` down, `0xC000` right) to the facing enum
/// (0 up, 1 down, 2 left, 3 right).
#[must_use]
pub fn facing_from_yaw(yaw: u16) -> u8 {
    let quadrant = ((u32::from(yaw) + 0x2000) >> 14) & 3;
    [0, 2, 1, 3][quadrant as usize]
}

/// Read the local player from the live state struct at `0x02280C40` and the player object's
/// sprite/moving state from the field object array. `None` when either is not readable.
#[must_use]
pub fn read_local_player(ram: &[u8]) -> Option<LocalPlayer> {
    let zone = read_u32(ram, PLAYER_STATE + PLAYER_ZONE)?;
    let x_fixed = read_u32(ram, PLAYER_STATE + PLAYER_X)?;
    let y_fixed = read_u32(ram, PLAYER_STATE + PLAYER_Y)?;
    let yaw = read_u16(ram, PLAYER_STATE + PLAYER_YAW)?;
    let mut player = None;
    for slot in 0..FIELD_OBJECT_COUNT {
        let base = FIELD_OBJECT_BASE + slot as u32 * FIELD_OBJECT_STRIDE;
        if read_u16(ram, base + OBJECT_UID) == Some(PLAYER_UID) {
            let sprite = read_u32(ram, base + OBJECT_SPRITE)?;
            let state = read_u32(ram, base + OBJECT_STATE)?;
            player = Some((sprite as u16, state == STATE_MOVING));
            break;
        }
    }
    let (sprite, moving) = player?;
    Some(LocalPlayer {
        zone,
        x: f64::from(x_fixed) / 65536.0,
        y: f64::from(y_fixed) / 65536.0,
        facing: facing_from_yaw(yaw),
        sprite,
        moving,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::ram::DS_RAM_START;

    fn sample() -> Pos {
        Pos {
            zone: 443,
            x: 7.5,
            y: 14.5,
            facing: 1,
            sprite: 240,
            moving: false,
        }
    }

    #[test]
    fn the_pos_message_matches_contract_l15() {
        let parsed: Value = serde_json::from_str(&pos_message(&sample())).expect("json");
        assert_eq!(
            parsed,
            json!({
                "type": "pos",
                "pos": {
                    "zone": 443,
                    "x": 7.5,
                    "y": 14.5,
                    "facing": 1,
                    "sprite": 240,
                    "moving": false
                }
            })
        );
        assert_eq!(
            parse_pos(&parsed["pos"]),
            Some(sample()),
            "what we send parses back"
        );
    }

    #[test]
    fn parse_pos_rejects_values_outside_the_contract() {
        let good = json!({"zone":443,"x":7.5,"y":14.5,"facing":1,"sprite":240,"moving":false});
        assert!(parse_pos(&good).is_some());
        for bad in [
            json!({"zone":443,"x":7.5,"y":14.5,"facing":4,"sprite":240,"moving":false}),
            json!({"zone":443,"x":7.5,"y":14.5,"facing":1,"sprite":77,"moving":false}),
            json!({"zone":443,"x":7.5,"y":14.5,"facing":1,"sprite":239}),
            json!({"zone":-1,"x":7.5,"y":14.5,"facing":1,"sprite":239,"moving":false}),
            json!({"zone":443,"x":"7.5","y":14.5,"facing":1,"sprite":239,"moving":false}),
            json!({"zone":443,"x":7.5,"y":14.5,"facing":1,"sprite":239,"moving":1}),
            json!(null),
        ] {
            assert_eq!(parse_pos(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_sender_sends_only_changes_at_most_every_interval_frames() {
        let mut sender = PosSender::with_interval(8);
        let a = sample();
        let mut b = sample();
        b.x = 8.0;
        assert!(sender.observe(0, &a).is_some(), "first position goes out");
        assert_eq!(sender.observe(1, &a), None, "unchanged position is not resent");
        assert_eq!(sender.observe(4, &b), None, "changed before the interval: wait");
        let sent = sender.observe(8, &b).expect("changed position goes out at the interval");
        let parsed: Value = serde_json::from_str(&sent).expect("json");
        assert_eq!(parsed["pos"]["x"], json!(8.0));
        assert_eq!(sender.observe(9, &b), None, "unchanged after sending");
        assert_eq!(sender.observe(16, &b), None, "still unchanged");
        let mut c = b.clone();
        c.moving = true;
        assert!(sender.observe(17, &c).is_some(), "another change after the interval");

        sender.reset();
        assert!(sender.observe(18, &c).is_some(), "reset sends the same position again");
    }

    #[test]
    fn a_stationary_sender_heartbeats_every_two_seconds() {
        let mut sender = PosSender::with_intervals(8, 120);
        let a = sample();
        assert!(sender.observe(0, &a).is_some(), "first position");
        assert_eq!(sender.observe(8, &a), None);
        assert_eq!(sender.observe(119, &a), None, "unchanged before the heartbeat");
        assert!(sender.observe(120, &a).is_some(), "unchanged heartbeat at ~2 s");
        assert_eq!(sender.observe(128, &a), None);
        assert!(sender.observe(240, &a).is_some());
        let mut b = a.clone();
        b.x = 9.0;
        assert_eq!(sender.observe(244, &b), None, "change still rate-limited");
        assert!(sender.observe(248, &b).is_some(), "change sent after interval");
    }

    #[test]
    fn an_incoming_pos_from_our_own_name_is_ignored() {
        let env = PosEnvelope {
            player: "misti".into(),
            pos: sample(),
        };
        assert!(!accept_pos("misti", &env));
        assert!(accept_pos("ana", &env));
        assert!(accept_pos("Misti", &env), "names are case-sensitive");
        assert!(is_own_player("misti", "misti"));
    }

    #[test]
    fn yaw_maps_to_the_facing_enum() {
        assert_eq!(facing_from_yaw(0x0000), 0, "up");
        assert_eq!(facing_from_yaw(0x4000), 2, "left");
        assert_eq!(facing_from_yaw(0x8000), 1, "down");
        assert_eq!(facing_from_yaw(0xC000), 3, "right");
    }

    fn put16(ram: &mut [u8], addr: u32, value: u16) {
        let at = (addr - DS_RAM_START) as usize;
        ram[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(ram: &mut [u8], addr: u32, value: u32) {
        let at = (addr - DS_RAM_START) as usize;
        ram[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn the_local_player_is_read_from_the_state_struct_and_its_object() {
        let mut ram = vec![0u8; 0x0029_0000];
        put32(&mut ram, PLAYER_STATE + PLAYER_ZONE, 443);
        put32(&mut ram, PLAYER_STATE + PLAYER_X, (7.5 * 65536.0) as u32);
        put32(&mut ram, PLAYER_STATE + PLAYER_Y, (14.5 * 65536.0) as u32);
        put16(&mut ram, PLAYER_STATE + PLAYER_YAW, 0xC000);
        // The player object sits at slot 9, another object at slot 0.
        let other = FIELD_OBJECT_BASE;
        put16(&mut ram, other + OBJECT_UID, 2);
        put32(&mut ram, other + OBJECT_SPRITE, 77);
        let player = FIELD_OBJECT_BASE + 9 * FIELD_OBJECT_STRIDE;
        put16(&mut ram, player + OBJECT_UID, PLAYER_UID);
        put32(&mut ram, player + OBJECT_SPRITE, 240);
        put32(&mut ram, player + OBJECT_STATE, STATE_MOVING);

        assert_eq!(
            read_local_player(&ram),
            Some(LocalPlayer {
                zone: 443,
                x: 7.5,
                y: 14.5,
                facing: 3,
                sprite: 240,
                moving: true,
            })
        );

        // Without the player object there is no sprite to publish.
        put16(&mut ram, player + OBJECT_UID, 7);
        assert_eq!(read_local_player(&ram), None);
        assert_eq!(read_local_player(&[0u8; 16]), None);
    }
}
