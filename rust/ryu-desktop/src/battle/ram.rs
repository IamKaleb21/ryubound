//! The pure RAM driver for PvP link battles (odd tasks L23, L30, L31 (3)-(6)).
//!
//! Every address and layout constant comes from the spike's stub sources (`stub3.s` and `stub4d.s`
//! next to this module) and the spike notes. The stubs are vendored as pinned byte arrays; the
//! plans here only ever write the allowed addresses: the cave `0x023F9E4A..0x023FF800`, the two
//! MAC words, the IR device table `0x02176640`, `NetIwSystem+0x109`, overlay 12's level call
//! `0x021503C0` and the field TCB hook slot `0x02234DDC` (never restoring that slot).

#[cfg(test)]
use sha2::{Digest, Sha256};

use crate::emu::ram::{DS_RAM_END, DS_RAM_START};
use crate::shared::ghost::RamWrite;

// ---- addresses and layout constants (odd/spikes/pvp-ref stub3.s / stub4d.s) -------------------

/// Cave base of the mailbox stubs (`stub3.s` `.text`).
pub const STUB3_ADDR: u32 = 0x023F_A000;
/// Length of the vendored `stub3.bin`.
pub const STUB3_LEN: usize = 260;
/// Entry offsets from `stub3.s` (ARM function labels).
pub const STUB_TRUE_OFFSET: u32 = 0x000;
pub const STUB_FALSE_OFFSET: u32 = 0x008;
pub const STUB_THREE_OFFSET: u32 = 0x010;
pub const STUB_VOID_OFFSET: u32 = 0x018;
pub const STUB_NETID_OFFSET: u32 = 0x01C;
pub const STUB_SETRECV_OFFSET: u32 = 0x028;
pub const STUB_SEND_OFFSET: u32 = 0x038;
pub const STUB_POLL_OFFSET: u32 = 0x080;

pub const STUB_TRUE: u32 = STUB3_ADDR + STUB_TRUE_OFFSET;
pub const STUB_FALSE: u32 = STUB3_ADDR + STUB_FALSE_OFFSET;
pub const STUB_THREE: u32 = STUB3_ADDR + STUB_THREE_OFFSET;
pub const STUB_VOID: u32 = STUB3_ADDR + STUB_VOID_OFFSET;
pub const STUB_NETID: u32 = STUB3_ADDR + STUB_NETID_OFFSET;
pub const STUB_SETRECV: u32 = STUB3_ADDR + STUB_SETRECV_OFFSET;
pub const STUB_SEND: u32 = STUB3_ADDR + STUB_SEND_OFFSET;
pub const STUB_POLL: u32 = STUB3_ADDR + STUB_POLL_OFFSET;

/// Mailbox data (`stub3.s` `.equ DATA`).
pub const DATA_ADDR: u32 = 0x023F_A800;
pub const LOCAL_NETID_ADDR: u32 = DATA_ADDR; // +0x00
pub const PEER_NETID_ADDR: u32 = DATA_ADDR + 0x04;
pub const RECV_CB_ADDR: u32 = DATA_ADDR + 0x08;
pub const OUT_SEQ_ADDR: u32 = DATA_ADDR + 0x0C;
pub const IN_SEQ_ADDR: u32 = DATA_ADDR + 0x10;
pub const IN_READ_ADDR: u32 = DATA_ADDR + 0x14;
/// Mailbox data length zeroed before a session.
pub const DATA_LEN: usize = 0x20;
/// `NetSystem_RecvInfraredCallback` (Thumb | 1) the spike installs in `RECV_CB`.
pub const RECV_CALLBACK: u32 = 0x0203_ECC9;
/// Ring layout from `stub3.s`: `OUT_RING`, `IN_RING`, 16 slots of 128 bytes.
pub const OUT_RING_ADDR: u32 = 0x023F_A840;
pub const IN_RING_ADDR: u32 = 0x023F_B040;
pub const RING_SLOTS: u32 = 16;
pub const RING_SLOT_SIZE: u32 = 128;
pub const RING_BYTES: usize = (RING_SLOTS * RING_SLOT_SIZE) as usize;
/// One NetSystem packet in the rings.
pub const PACKET_SIZE: usize = 100;
/// The game's NetSystem receive ring capacity in bytes: the literal `0xC0` at
/// `sNetSystem + 0x4C + netId*0x10 + 4` in every dump. Its push helper (`0x0203DFD0`) requires
/// `free > size` before copying a packet payload in, otherwise it sets the connection error flag
/// (`sNetSystem+0x1E9`).
pub const NET_RECV_RING_BYTES: usize = 192;
/// Most packet payload bytes that may be handed to the game in one emulated frame: the strict
/// `free > size` check leaves one byte of headroom below the ring capacity.
pub const RECV_RING_FRAME_BUDGET: usize = NET_RECV_RING_BYTES - 1;

/// The payload bytes the game pushes into its receive ring for `packet`: the packet's size byte
/// plus `0xFF` when the long-payload flag (bit 3 of the flags byte) is set — the same size math
/// as the game's recv callback (`0x203F3C0`). Observed long party-sync fragments (`0xC02`) are
/// 93 bytes with flags 2; the largest packet seen in captures is 93 bytes.
#[must_use]
pub fn packet_recv_bytes(packet: &[u8; PACKET_SIZE]) -> usize {
    usize::from(packet[2]) + if packet[4] & 0x08 != 0 { 0xff } else { 0 }
}

/// Event-push hook stub `stub4d.s` / `stub4d.bin`.
pub const EV_STUB_ADDR: u32 = 0x023F_D000;
pub const EV_STUB_LEN: usize = 204;
/// `stub4d.s` `.equ TRIGGER` and `.equ MAILBOX`.
pub const EV_TRIGGER_ADDR: u32 = 0x023F_D800;
pub const EV_MAILBOX_ADDR: u32 = 0x023F_D808;
/// Field TCB callback slot the hook stub went in during the spikes (never restored; spike 4). The
/// live slot is found by [`find_field_tcb_slot`]: after a battle the field rebuilds its tasks.
#[cfg(test)]
pub const TCB_HOOK_ADDR: u32 = 0x0223_4DDC;
/// The field's TCB manager (pvp-spike.md spike 1); its sentinel node sits at `+8`.
pub const FIELD_TCB_MANAGER: u32 = 0x0223_4D50;
/// The field-map task's callback, the one the hook replaces and chains to (`stub4d.s`).
pub const FIELD_TCB_CALLBACK: u32 = 0x0218_0955;
/// `struct TCB` offsets (swan/pokebw2): `NextTCB` and `CallbackFunc`.
const TCB_NEXT_OFFSET: u32 = 0x08;
const TCB_CALLBACK_OFFSET: u32 = 0x14;
/// Upper bound on the field manager's task list walk.
const TCB_WALK_LIMIT: usize = 64;

/// IR device table in overlay 31 (`NetDevIrcTable`), 51 pointers = 0xCC bytes.
pub const DEV_TABLE_ADDR: u32 = 0x0217_6640;
pub const DEV_TABLE_LEN: usize = 0xCC;
/// `send` slot in the table (+0x64): how [`raise_error_write`] knows the table is still ours.
pub const DEV_TABLE_SEND_OFFSET: u32 = 0x64;
/// `isError` slot in the table (+0x88), raised on loss or cancel (spike 6).
pub const DEV_TABLE_IS_ERROR_OFFSET: u32 = 0x88;

/// Overlay 12's `setPartyLv50` (patched to Thumb `bx lr` so levels stay real).
pub const LEVEL_PATCH_ADDR: u32 = 0x0215_03C0;
pub const LEVEL_PATCH_BYTES: [u8; 2] = [0x70, 0x47];

/// GFL_NET globals checked by the install-condition detector (L23 / spike 4).
pub const OVL_MANAGER_GLOBAL: u32 = 0x0214_1880;
pub const PNET_GLOBAL: u32 = 0x0214_18B0;
pub const PNET_DEV_TABLE_OFFSET: u32 = 0x340;
pub const PNET_STATE_GLOBAL: u32 = 0x0214_18A4;
pub const PNET_STATE_FUNC_OFFSET: u32 = 8;
/// `NetState_IrcConnect` (Thumb | 1).
pub const NETSTATE_IRC_CONNECT: u32 = 0x0204_19A9;
pub const NETIW_GLOBAL: u32 = 0x0214_18B8;
/// `NetIwSystem` state byte (`+0x109`): 0 = `WAIT_LINK`, 0x0D = `WAIT_NEGOTIATED`.
pub const NETIW_STATE_OFFSET: u32 = 0x109;
pub const NETIW_STATE_WAIT_NEGOTIATED: u8 = 0x0D;
pub const SNET_SYSTEM_GLOBAL: u32 = 0x0214_1898;
/// Overlay manager: `manager + 0x10` is the `(id, refs)` entry array (spike 2/4).
pub const OVL_ENTRIES_OFFSET: u32 = 0x10;
pub const OVL_ENTRY_COUNT: usize = 40;
pub const OVERLAY_IRC_BATTLE: u32 = 12;
pub const OVERLAY_NET_IRC_DEVICE: u32 = 31;
pub const OVERLAY_IRC_MATCH: u32 = 174;

/// OS_GetMacAddress source bytes and its cached copy (spike 3/4).
pub const MAC_SOURCE_ADDR: u32 = 0x023F_FCF4;
pub const MAC_CACHE_ADDR: u32 = 0x0214_1A16;
pub const MAC_LEN: usize = 6;

/// The vendored `stub3.bin` (odd/spikes/pvp-ref/stub3.bin), pinned byte for byte; the assembly
/// source is `stub3.s` next to this module.
pub const STUB3: [u8; STUB3_LEN] = [
    0x01, 0x00, 0xa0, 0xe3, 0x1e, 0xff, 0x2f, 0xe1, 0x00, 0x00, 0xa0, 0xe3, 0x1e, 0xff, 0x2f, 0xe1,
    0x03, 0x00, 0xa0, 0xe3, 0x1e, 0xff, 0x2f, 0xe1, 0x1e, 0xff, 0x2f, 0xe1, 0xc0, 0x00, 0x9f, 0xe5,
    0x00, 0x00, 0x90, 0xe5, 0x1e, 0xff, 0x2f, 0xe1, 0xb8, 0x10, 0x9f, 0xe5, 0x00, 0x00, 0x81, 0xe5,
    0x01, 0x00, 0xa0, 0xe3, 0x1e, 0xff, 0x2f, 0xe1, 0xf0, 0x4f, 0x2d, 0xe9, 0x00, 0x40, 0xa0, 0xe1,
    0xa4, 0x50, 0x9f, 0xe5, 0x00, 0x60, 0x95, 0xe5, 0x0f, 0x70, 0x06, 0xe2, 0x87, 0x73, 0xa0, 0xe1,
    0x98, 0x80, 0x9f, 0xe5, 0x07, 0x80, 0x88, 0xe0, 0x19, 0x90, 0xa0, 0xe3, 0x04, 0xa0, 0x94, 0xe4,
    0x04, 0xa0, 0x88, 0xe4, 0x01, 0x90, 0x59, 0xe2, 0xfb, 0xff, 0xff, 0x1a, 0x01, 0x60, 0x86, 0xe2,
    0x00, 0x60, 0x85, 0xe5, 0x01, 0x00, 0xa0, 0xe3, 0xf0, 0x4f, 0xbd, 0xe8, 0x1e, 0xff, 0x2f, 0xe1,
    0xf0, 0x4f, 0x2d, 0xe9, 0x68, 0x40, 0x9f, 0xe5, 0x00, 0x50, 0x94, 0xe5, 0x64, 0x60, 0x9f, 0xe5,
    0x00, 0x70, 0x96, 0xe5, 0x07, 0x00, 0x55, 0xe1, 0x0f, 0x00, 0x00, 0x2a, 0x0f, 0x80, 0x05, 0xe2,
    0x88, 0x83, 0xa0, 0xe1, 0x50, 0x90, 0x9f, 0xe5, 0x08, 0x90, 0x89, 0xe0, 0x01, 0x50, 0x85, 0xe2,
    0x00, 0x50, 0x84, 0xe5, 0x2c, 0xa0, 0x9f, 0xe5, 0x00, 0xa0, 0x9a, 0xe5, 0x00, 0x00, 0x5a, 0xe3,
    0xef, 0xff, 0xff, 0x0a, 0x34, 0x00, 0x9f, 0xe5, 0x00, 0x00, 0x90, 0xe5, 0x09, 0x10, 0xa0, 0xe1,
    0x64, 0x20, 0xa0, 0xe3, 0x3a, 0xff, 0x2f, 0xe1, 0xe9, 0xff, 0xff, 0xea, 0xf0, 0x4f, 0xbd, 0xe8,
    0x1e, 0xff, 0x2f, 0xe1, 0x00, 0xa8, 0x3f, 0x02, 0x08, 0xa8, 0x3f, 0x02, 0x0c, 0xa8, 0x3f, 0x02,
    0x40, 0xa8, 0x3f, 0x02, 0x14, 0xa8, 0x3f, 0x02, 0x10, 0xa8, 0x3f, 0x02, 0x40, 0xb0, 0x3f, 0x02,
    0x04, 0xa8, 0x3f, 0x02,
];

/// The vendored `stub4d.bin` (odd/spikes/pvp-ref/stub4d.bin), pinned byte for byte; the assembly
/// source is `stub4d.s` next to this module.
pub const STUB4D: [u8; EV_STUB_LEN] = [
    0xff, 0x5f, 0x2d, 0xe9, 0xa0, 0x40, 0x9f, 0xe5, 0x00, 0x50, 0x94, 0xe5, 0x01, 0x00, 0x55, 0xe3,
    0x22, 0x00, 0x00, 0x1a, 0x02, 0x60, 0xa0, 0xe3, 0x00, 0x60, 0x84, 0xe5, 0x8c, 0x40, 0x9f, 0xe5,
    0x00, 0x40, 0x94, 0xe5, 0x04, 0x00, 0xa0, 0xe1, 0x00, 0x10, 0xa0, 0xe3, 0x00, 0x20, 0xa0, 0xe3,
    0x01, 0x30, 0xa0, 0xe3, 0x78, 0xc0, 0x9f, 0xe5, 0x3c, 0xff, 0x2f, 0xe1, 0x74, 0x50, 0x9f, 0xe5,
    0x00, 0x00, 0x85, 0xe5, 0x0c, 0x60, 0x90, 0xe5, 0x04, 0x60, 0x85, 0xe5, 0x01, 0x70, 0xa0, 0xe3,
    0x50, 0x70, 0x86, 0xe5, 0x00, 0x70, 0xa0, 0xe3, 0x58, 0x70, 0x86, 0xe5, 0x04, 0x70, 0xa0, 0xe3,
    0x08, 0x70, 0x80, 0xe5, 0x04, 0x00, 0xa0, 0xe1, 0x4c, 0xc0, 0x9f, 0xe5, 0x3c, 0xff, 0x2f, 0xe1,
    0x00, 0x10, 0xa0, 0xe1, 0x04, 0x00, 0xa0, 0xe1, 0x40, 0xc0, 0x9f, 0xe5, 0x3c, 0xff, 0x2f, 0xe1,
    0x30, 0x50, 0x9f, 0xe5, 0x00, 0x60, 0x95, 0xe5, 0x00, 0x60, 0x80, 0xe5, 0x00, 0x20, 0xa0, 0xe1,
    0x04, 0x00, 0xa0, 0xe1, 0x02, 0x10, 0xa0, 0xe1, 0x24, 0xc0, 0x9f, 0xe5, 0x3c, 0xff, 0x2f, 0xe1,
    0xff, 0x5f, 0xbd, 0xe8, 0x1c, 0xc0, 0x9f, 0xe5, 0x1c, 0xff, 0x2f, 0xe1, 0x00, 0xd8, 0x3f, 0x02,
    0xf4, 0x10, 0x14, 0x02, 0x45, 0x0c, 0x15, 0x02, 0x08, 0xd8, 0x3f, 0x02, 0xf1, 0x6a, 0x01, 0x02,
    0xa5, 0x93, 0x01, 0x02, 0xed, 0x6a, 0x01, 0x02, 0x55, 0x09, 0x18, 0x02,
];

/// The original MAC bytes captured before a battle patches them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacOriginal {
    pub source: [u8; MAC_LEN],
    pub cache: [u8; MAC_LEN],
}

/// In-order receiver for `pkt` messages: the peer's `seq` is contiguous from 0; packets are
/// handed to the IN ring in order and duplicates are ignored (stub3's `IN_SEQ` protocol).
#[derive(Debug, Clone, Default)]
pub struct InRing {
    next: u32,
    pending: std::collections::BTreeMap<u32, [u8; PACKET_SIZE]>,
}

impl InRing {
    #[must_use]
    pub fn new() -> InRing {
        InRing::default()
    }

    /// Accept one packet from the peer; returns the packets now ready in sequence order.
    pub fn push(&mut self, seq: u32, packet: [u8; PACKET_SIZE]) -> Vec<(u32, [u8; PACKET_SIZE])> {
        if seq < self.next {
            return Vec::new();
        }
        if seq > self.next {
            if self.pending.len() < 64 {
                self.pending.insert(seq, packet);
            }
            return Vec::new();
        }
        let mut ready = vec![(seq, packet)];
        self.next += 1;
        while let Some(next) = self.pending.remove(&self.next) {
            ready.push((self.next, next));
            self.next += 1;
        }
        ready
    }

    /// Packets arrived after a missing one and wait for it.
    #[must_use]
    pub fn has_gap(&self) -> bool {
        !self.pending.is_empty()
    }

    #[cfg(test)]
    #[must_use]
    pub fn next_seq(&self) -> u32 {
        self.next
    }
}

/// Derive this player's distinct MAC from the player identity: a stable FNV-1a hash of the name
/// over the spike's `00:09:bf` prefix (the default was `00:09:bf:11:22:33`).
#[must_use]
pub fn derive_mac(player: &str) -> [u8; MAC_LEN] {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in player.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    [
        0x00,
        0x09,
        0xbf,
        (hash >> 16) as u8,
        (hash >> 8) as u8,
        hash as u8,
    ]
}

/// Read `len` bytes at `addr` from main RAM (`ram[0]` is `0x02000000`).
fn bytes_at(ram: &[u8], addr: u32, len: usize) -> Option<&[u8]> {
    let at = offset(addr)?;
    let end = at.checked_add(len)?;
    ram.get(at..end)
}

fn read_u32(ram: &[u8], addr: u32) -> Option<u32> {
    let bytes = bytes_at(ram, addr, 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_u8(ram: &[u8], addr: u32) -> Option<u8> {
    bytes_at(ram, addr, 1)?.first().copied()
}

/// The MAC bytes currently in RAM at the source and cache addresses.
#[must_use]
pub fn capture_mac(ram: &[u8]) -> Option<MacOriginal> {
    let source: [u8; MAC_LEN] = bytes_at(ram, MAC_SOURCE_ADDR, MAC_LEN)?.try_into().ok()?;
    let cache: [u8; MAC_LEN] = bytes_at(ram, MAC_CACHE_ADDR, MAC_LEN)?.try_into().ok()?;
    Some(MacOriginal { source, cache })
}

/// Writes that put `player`'s derived MAC in both MAC words.
#[must_use]
pub fn mac_patch_writes(player: &str) -> Vec<RamWrite> {
    let mac = derive_mac(player).to_vec();
    vec![
        RamWrite {
            addr: MAC_SOURCE_ADDR,
            bytes: mac.clone(),
        },
        RamWrite {
            addr: MAC_CACHE_ADDR,
            bytes: mac,
        },
    ]
}

/// Writes that put the captured original MAC back in both MAC words.
#[must_use]
pub fn restore_mac_writes(original: MacOriginal) -> Vec<RamWrite> {
    vec![
        RamWrite {
            addr: MAC_SOURCE_ADDR,
            bytes: original.source.to_vec(),
        },
        RamWrite {
            addr: MAC_CACHE_ADDR,
            bytes: original.cache.to_vec(),
        },
    ]
}

fn u32_write(addr: u32, value: u32) -> RamWrite {
    RamWrite {
        addr,
        bytes: value.to_le_bytes().to_vec(),
    }
}

/// The callback slot of the field-map task: walk the field TCB manager's list from its sentinel
/// and return the slot holding [`FIELD_TCB_CALLBACK`] (or our hook from an earlier prepare).
/// `None` when the task is not there: then nothing may be hooked.
#[must_use]
pub fn find_field_tcb_slot(ram: &[u8]) -> Option<u32> {
    let sentinel = FIELD_TCB_MANAGER + 8;
    let mut node = read_u32(ram, sentinel + TCB_NEXT_OFFSET)?;
    for _ in 0..TCB_WALK_LIMIT {
        if node == sentinel || node == 0 {
            return None;
        }
        let slot = node.checked_add(TCB_CALLBACK_OFFSET)?;
        let callback = read_u32(ram, slot)?;
        if callback == FIELD_TCB_CALLBACK || callback == EV_STUB_ADDR {
            return Some(slot);
        }
        node = read_u32(ram, node.checked_add(TCB_NEXT_OFFSET)?)?;
    }
    None
}

/// The pre-event writes applied in the field before the event: stubs, data, rings, net ids, MAC
/// and the event hook in the field task's callback slot `hook_slot` (from
/// [`find_field_tcb_slot`]).
#[must_use]
pub fn pre_event_writes(
    player: &str,
    role: crate::battle::session::BattleRole,
    hook_slot: u32,
) -> Vec<RamWrite> {
    let mut writes = vec![
        RamWrite {
            addr: STUB3_ADDR,
            bytes: STUB3.to_vec(),
        },
        RamWrite {
            addr: DATA_ADDR,
            bytes: vec![0; DATA_LEN],
        },
        RamWrite {
            addr: OUT_RING_ADDR,
            bytes: vec![0; RING_BYTES],
        },
        RamWrite {
            addr: IN_RING_ADDR,
            bytes: vec![0; RING_BYTES],
        },
        u32_write(LOCAL_NETID_ADDR, u32::from(role.net_id())),
        u32_write(PEER_NETID_ADDR, u32::from(role.peer_net_id())),
        u32_write(RECV_CB_ADDR, RECV_CALLBACK),
        u32_write(OUT_SEQ_ADDR, 0),
        u32_write(IN_SEQ_ADDR, 0),
        u32_write(IN_READ_ADDR, 0),
    ];
    writes.extend(mac_patch_writes(player));
    writes.extend([
        RamWrite {
            addr: EV_STUB_ADDR,
            bytes: STUB4D.to_vec(),
        },
        u32_write(EV_TRIGGER_ADDR, 0),
        RamWrite {
            addr: EV_MAILBOX_ADDR,
            bytes: vec![0; 16],
        },
        u32_write(hook_slot, EV_STUB_ADDR),
    ]);
    writes
}

/// Whether overlay `id` is active in the overlay manager (refs > 0).
#[must_use]
pub fn overlay_active(ram: &[u8], id: u32) -> bool {
    let Some(manager) = read_u32(ram, OVL_MANAGER_GLOBAL) else {
        return false;
    };
    if manager == 0 {
        return false;
    }
    let Some(entries) = manager.checked_add(OVL_ENTRIES_OFFSET) else {
        return false;
    };
    for index in 0..OVL_ENTRY_COUNT {
        let Some(at) = entries.checked_add((index * 8) as u32) else {
            break;
        };
        let (Some(entry_id), Some(refs)) = (read_u32(ram, at), read_u32(ram, at + 4)) else {
            break;
        };
        if entry_id == 0 && refs == 0 && index > 0 {
            break;
        }
        if entry_id == id && refs > 0 {
            return true;
        }
    }
    false
}

/// The L23 install conditions: overlays 31 and 174 active, pNet with the IR device table,
/// `_pNetState` at `NetState_IrcConnect`, `NetIwSystem` at state 0 and `sNetSystem` non-null.
#[must_use]
pub fn install_ready(ram: &[u8]) -> bool {
    if !overlay_active(ram, OVERLAY_NET_IRC_DEVICE) || !overlay_active(ram, OVERLAY_IRC_MATCH) {
        return false;
    }
    let Some(pnet) = read_u32(ram, PNET_GLOBAL).filter(|value| *value != 0) else {
        return false;
    };
    let Some(dev_table) = pnet
        .checked_add(PNET_DEV_TABLE_OFFSET)
        .and_then(|addr| read_u32(ram, addr))
    else {
        return false;
    };
    if dev_table != DEV_TABLE_ADDR {
        return false;
    }
    let Some(state) = read_u32(ram, PNET_STATE_GLOBAL).filter(|value| *value != 0) else {
        return false;
    };
    let Some(func) = state
        .checked_add(PNET_STATE_FUNC_OFFSET)
        .and_then(|addr| read_u32(ram, addr))
    else {
        return false;
    };
    if func != NETSTATE_IRC_CONNECT {
        return false;
    }
    let Some(netiw) = read_u32(ram, NETIW_GLOBAL).filter(|value| *value != 0) else {
        return false;
    };
    let Some(netiw_state) = netiw
        .checked_add(NETIW_STATE_OFFSET)
        .and_then(|addr| read_u8(ram, addr))
    else {
        return false;
    };
    if netiw_state != 0 {
        return false;
    }
    read_u32(ram, SNET_SYSTEM_GLOBAL).is_some_and(|value| value != 0)
}

/// One line of link state for the app log: the mailbox sequences, the net globals, the NetIw
/// state byte and the net state function (what a stalled link needs to be diagnosed).
#[must_use]
pub fn link_diagnostic(ram: &[u8]) -> String {
    let word = |addr: u32| read_u32(ram, addr).map_or("-".to_string(), |v| format!("{v:#x}"));
    let netiw = read_u32(ram, NETIW_GLOBAL).filter(|v| *v != 0);
    let netiw_state = netiw
        .and_then(|base| base.checked_add(NETIW_STATE_OFFSET))
        .and_then(|addr| addr.checked_sub(DS_RAM_START))
        .and_then(|at| ram.get(at as usize))
        .map_or("-".to_string(), |b| format!("{b:#x}"));
    let state_func = read_u32(ram, PNET_STATE_GLOBAL)
        .filter(|v| *v != 0)
        .and_then(|base| base.checked_add(PNET_STATE_FUNC_OFFSET))
        .map_or("-".to_string(), word);
    format!(
        "out_seq {} in_seq {} pNet {} sNetSystem {} NetIwSystem {} state {} netstate {}",
        word(OUT_SEQ_ADDR),
        word(IN_SEQ_ADDR),
        word(PNET_GLOBAL),
        word(SNET_SYSTEM_GLOBAL),
        word(NETIW_GLOBAL),
        netiw_state,
        state_func,
    )
}

/// Whether the game is still inside the IR event (pNet and sNetSystem present).
#[must_use]
pub fn link_active(ram: &[u8]) -> bool {
    // Not NetIwSystem: NetIw_Update frees it as soon as negotiation is done (state 13, the 0x0D
    // poke) while the link keeps running.
    [PNET_GLOBAL, SNET_SYSTEM_GLOBAL].iter().all(|addr| {
        read_u32(ram, *addr).is_some_and(|value| value != 0)
    })
}

/// The 0xCC-byte fake IR device table (stub3/spike 6: `isEnded` TRUE, `setDisconnectError` void).
#[must_use]
pub fn dev_table() -> [u8; DEV_TABLE_LEN] {
    let mut table = [0u8; DEV_TABLE_LEN];
    let entries: [(usize, u32); 24] = [
        (0x04, STUB_TRUE),
        (0x08, STUB_TRUE),
        (0x0C, STUB_FALSE),
        (0x10, STUB_TRUE),
        (0x14, STUB_TRUE),
        (0x64, STUB_SEND),
        (0x68, STUB_SETRECV),
        (0x6C, STUB_TRUE),
        (0x70, STUB_TRUE),
        (0x74, STUB_TRUE),
        (0x78, STUB_TRUE),
        (0x7C, STUB_THREE),
        (0x80, STUB_NETID),
        (0x88, STUB_FALSE),
        (0x8C, STUB_VOID),
        (0x9C, STUB_POLL),
        (0xA0, STUB_TRUE),
        (0xA4, STUB_TRUE),
        (0xA8, STUB_TRUE),
        (0xAC, STUB_TRUE),
        (0xB0, STUB_FALSE),
        (0xB4, STUB_VOID),
        (0xC4, STUB_VOID),
        (0xC8, STUB_VOID),
    ];
    for (offset, value) in entries {
        table[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    table
}

/// The overlay-12 level patch when overlay 12 is loaded and the bytes are not already `70 47`.
#[must_use]
pub fn level_patch_write(ram: &[u8]) -> Option<RamWrite> {
    if !overlay_active(ram, OVERLAY_IRC_BATTLE) {
        return None;
    }
    let current = bytes_at(ram, LEVEL_PATCH_ADDR, 2)?;
    if current == LEVEL_PATCH_BYTES {
        return None;
    }
    Some(RamWrite {
        addr: LEVEL_PATCH_ADDR,
        bytes: LEVEL_PATCH_BYTES.to_vec(),
    })
}

/// Writes that install the fake device layer, only when the L23 conditions hold.
#[must_use]
pub fn install_writes(ram: &[u8]) -> Option<Vec<RamWrite>> {
    if !install_ready(ram) {
        return None;
    }
    let netiw = read_u32(ram, NETIW_GLOBAL)?;
    let mut writes = vec![
        RamWrite {
            addr: DEV_TABLE_ADDR,
            bytes: dev_table().to_vec(),
        },
        RamWrite {
            addr: netiw.checked_add(NETIW_STATE_OFFSET)?,
            bytes: vec![NETIW_STATE_WAIT_NEGOTIATED],
        },
    ];
    if let Some(level) = level_patch_write(ram) {
        writes.push(level);
    }
    Some(writes)
}

/// The single write raising `isError` (`DEV_TABLE_ADDR + 0x88` = `STUB_TRUE`), only while the
/// fake IR device table is still ours right now: overlay 31 active and the table's send entry
/// (`+0x64`) still points at [`STUB_SEND`]. `None` otherwise, so the game's own table is never
/// touched after overlay 31 unloads or the table is replaced.
#[must_use]
pub fn raise_error_write(ram: &[u8]) -> Option<RamWrite> {
    if !overlay_active(ram, OVERLAY_NET_IRC_DEVICE) {
        return None;
    }
    if read_u32(ram, DEV_TABLE_ADDR + DEV_TABLE_SEND_OFFSET)? != STUB_SEND {
        return None;
    }
    Some(u32_write(DEV_TABLE_ADDR + DEV_TABLE_IS_ERROR_OFFSET, STUB_TRUE))
}

/// What one read of the OUT ring found: the new packets in order, and how many the game wrote
/// over before we read them (the link cannot recover from those).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutDrain {
    pub packets: Vec<(u32, [u8; PACKET_SIZE])>,
    pub lost: u32,
}

/// Read the packets the game sent since `last_seq` (advanced past them). More than
/// [`RING_SLOTS`] new packets means the oldest were overwritten: they are counted as lost.
pub fn drain_out(ram: &[u8], last_seq: &mut u32) -> OutDrain {
    let mut drain = OutDrain::default();
    let Some(out_seq) = read_u32(ram, OUT_SEQ_ADDR) else {
        return drain;
    };
    if out_seq.saturating_sub(*last_seq) > RING_SLOTS {
        drain.lost = out_seq - *last_seq - RING_SLOTS;
        *last_seq = out_seq - RING_SLOTS;
    }
    while *last_seq < out_seq {
        let seq = *last_seq;
        let slot = OUT_RING_ADDR + (seq % RING_SLOTS) * RING_SLOT_SIZE;
        let Some(packet) = bytes_at(ram, slot, PACKET_SIZE)
            .and_then(|bytes| <[u8; PACKET_SIZE]>::try_from(bytes).ok())
        else {
            break;
        };
        drain.packets.push((seq, packet));
        *last_seq += 1;
    }
    drain
}

/// Free IN ring slots: the game's poll has read up to `IN_READ`; `IN_SEQ` is what we delivered.
#[must_use]
pub fn in_ring_room(ram: &[u8]) -> u32 {
    let (Some(delivered), Some(read)) = (read_u32(ram, IN_SEQ_ADDR), read_u32(ram, IN_READ_ADDR))
    else {
        return 0;
    };
    RING_SLOTS.saturating_sub(delivered.saturating_sub(read))
}

/// Take from the front of `queue` (in sequence order) as many packets as the IN ring has room
/// for, and return their writes. The rest stays queued for a later frame.
///
/// `remaining_bytes` is this frame's budget of the game's receive ring; the caller refills it
/// once per emulated frame. It is decremented by [`packet_recv_bytes`] for each packet taken.
pub fn take_deliverable(
    ram: &[u8],
    queue: &mut Vec<(u32, [u8; PACKET_SIZE])>,
    remaining_bytes: &mut usize,
) -> Vec<RamWrite> {
    let room = (in_ring_room(ram) as usize).min(queue.len());
    if room == 0 {
        return Vec::new();
    }
    let mut take = 0usize;
    let mut used = 0usize;
    for (_, packet) in queue.iter().take(room) {
        let bytes = packet_recv_bytes(packet);
        if used + bytes <= *remaining_bytes {
            used += bytes;
            take += 1;
        } else if take == 0
            && bytes > RECV_RING_FRAME_BUDGET
            && *remaining_bytes == RECV_RING_FRAME_BUDGET
        {
            // The head alone exceeds the whole frame budget. No observed battle packet is that
            // large; withholding it forever would block every later packet, so hand it to the
            // game alone on this otherwise empty frame instead. The game's strict ring check
            // (`free > size`) then reports the connection error rather than the link stalling
            // silently with a growing queue.
            used = bytes;
            take = 1;
            break;
        } else {
            break;
        }
    }
    if take == 0 {
        return Vec::new();
    }
    *remaining_bytes = (*remaining_bytes).saturating_sub(used);
    let batch: Vec<_> = queue.drain(..take).collect();
    in_ring_writes(&batch)
}

/// Writes delivering in-order packets into the IN ring and advancing `IN_SEQ`.
#[must_use]
pub fn in_ring_writes(deliveries: &[(u32, [u8; PACKET_SIZE])]) -> Vec<RamWrite> {
    let mut writes = Vec::new();
    for (seq, packet) in deliveries {
        writes.push(RamWrite {
            addr: IN_RING_ADDR + (seq % RING_SLOTS) * RING_SLOT_SIZE,
            bytes: packet.to_vec(),
        });
    }
    if let Some((last, _)) = deliveries.last() {
        writes.push(u32_write(IN_SEQ_ADDR, last + 1));
    }
    writes
}

fn offset(addr: u32) -> Option<usize> {
    let at = addr.checked_sub(DS_RAM_START)?;
    (u64::from(addr) <= u64::from(DS_RAM_END)).then_some(at as usize)
}

/// SHA-256 of bytes, for the pinned stub test.
#[cfg(test)]
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::battle::session::BattleRole;

    const RAM_LEN: usize = (DS_RAM_END - DS_RAM_START) as usize;

    fn off(addr: u32) -> usize {
        (addr - DS_RAM_START) as usize
    }

    fn put32(ram: &mut [u8], addr: u32, value: u32) {
        ram[off(addr)..off(addr) + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_bytes(ram: &mut [u8], addr: u32, bytes: &[u8]) {
        ram[off(addr)..off(addr) + bytes.len()].copy_from_slice(bytes);
    }

    fn get32(ram: &[u8], addr: u32) -> u32 {
        u32::from_le_bytes(ram[off(addr)..off(addr) + 4].try_into().unwrap())
    }

    fn apply(ram: &mut [u8], writes: &[RamWrite]) {
        for write in writes {
            put_bytes(ram, write.addr, &write.bytes);
        }
    }

    fn allowed(addr: u32, len: usize) -> bool {
        let end = u64::from(addr) + len as u64;
        let inside = |start: u32, size: u32| {
            u64::from(addr) >= u64::from(start) && end <= u64::from(start) + u64::from(size)
        };
        (addr >= 0x023F_9E4A && end <= 0x023F_F800)
            || inside(MAC_SOURCE_ADDR, 6)
            || inside(MAC_CACHE_ADDR, 6)
            || inside(DEV_TABLE_ADDR, DEV_TABLE_LEN as u32)
            || inside(LEVEL_PATCH_ADDR, 2)
            || inside(TCB_HOOK_ADDR, 4)
            || inside(0x023D_D9B8 + NETIW_STATE_OFFSET, 1)
    }

    #[test]
    fn the_vendored_stubs_are_pinned_to_the_spike_bytes() {
        assert_eq!(STUB3.len(), 260);
        assert_eq!(
            sha256_hex(&STUB3),
            "778c59b8eb11a83a4468546541fd1b453faa4dd08a33511fc0df06cf511f9683"
        );
        assert_eq!(STUB4D.len(), 204);
        assert_eq!(
            sha256_hex(&STUB4D),
            "db07708fa8eb972d1d0632e3466cea946541074775896f64a1a4795cd19821de"
        );
        // The STS source files sit beside the module for reference.
        assert!(include_str!("stub3.s").contains(".equ OUT_RING,    0x023FA840"));
        assert!(include_str!("stub4d.s").contains(".equ TRIGGER, 0x023FD800"));
    }

    #[test]
    fn the_mac_is_derived_from_the_player_identity_and_restored_exactly() {
        let ana = derive_mac("ana");
        assert_eq!(ana, derive_mac("ana"), "deterministic");
        assert_ne!(ana, derive_mac("beto"), "distinct players get distinct MACs");
        assert_ne!(ana, derive_mac("Ana"));
        assert_eq!(ana.len(), 6);
        assert!(ana.iter().any(|b| *b != 0), "a real MAC, not zeroes");

        let mut ram = vec![0u8; RAM_LEN];
        let original = [0x00, 0x09, 0xbf, 0x11, 0x22, 0x33];
        put_bytes(&mut ram, MAC_SOURCE_ADDR, &original);
        put_bytes(&mut ram, MAC_CACHE_ADDR, &original);
        assert_eq!(
            capture_mac(&ram),
            Some(MacOriginal {
                source: original,
                cache: original
            })
        );
        let patch = mac_patch_writes("beto");
        assert_eq!(patch.len(), 2);
        apply(&mut ram, &patch);
        assert_eq!(&ram[off(MAC_SOURCE_ADDR)..off(MAC_SOURCE_ADDR) + 6], derive_mac("beto"));
        assert_eq!(&ram[off(MAC_CACHE_ADDR)..off(MAC_CACHE_ADDR) + 6], derive_mac("beto"));
        let restore = restore_mac_writes(MacOriginal {
            source: original,
            cache: original,
        });
        apply(&mut ram, &restore);
        assert_eq!(&ram[off(MAC_SOURCE_ADDR)..off(MAC_SOURCE_ADDR) + 6], original);
        assert_eq!(&ram[off(MAC_CACHE_ADDR)..off(MAC_CACHE_ADDR) + 6], original);
        assert_eq!(capture_mac(&[0u8; 16]), None);
    }

    #[test]
    fn the_pre_event_writes_fill_the_mailbox_rings_net_ids_mac_and_event_hook_only() {
        for (role, local, peer) in [
            (BattleRole::Inviter, 0u32, 1u32),
            (BattleRole::Accepter, 1, 0),
        ] {
            let writes = pre_event_writes("beto", role, TCB_HOOK_ADDR);
            let mut ram = vec![0u8; RAM_LEN];
            apply(&mut ram, &writes);
            for write in &writes {
                assert!(
                    allowed(write.addr, write.bytes.len()),
                    "write outside the allowed addresses: 0x{:08X}+{}",
                    write.addr,
                    write.bytes.len()
                );
            }
            assert_eq!(&ram[off(STUB3_ADDR)..off(STUB3_ADDR) + STUB3_LEN], STUB3);
            assert_eq!(get32(&ram, LOCAL_NETID_ADDR), local);
            assert_eq!(get32(&ram, PEER_NETID_ADDR), peer);
            assert_eq!(get32(&ram, RECV_CB_ADDR), RECV_CALLBACK);
            assert_eq!(get32(&ram, OUT_SEQ_ADDR), 0);
            assert_eq!(get32(&ram, IN_SEQ_ADDR), 0);
            assert_eq!(get32(&ram, IN_READ_ADDR), 0);
            assert!(ram[off(OUT_RING_ADDR)..off(OUT_RING_ADDR) + RING_BYTES].iter().all(|b| *b == 0));
            assert!(ram[off(IN_RING_ADDR)..off(IN_RING_ADDR) + RING_BYTES].iter().all(|b| *b == 0));
            assert_eq!(
                &ram[off(MAC_SOURCE_ADDR)..off(MAC_SOURCE_ADDR) + 6],
                derive_mac("beto")
            );
            assert_eq!(
                &ram[off(MAC_CACHE_ADDR)..off(MAC_CACHE_ADDR) + 6],
                derive_mac("beto")
            );
            assert_eq!(&ram[off(EV_STUB_ADDR)..off(EV_STUB_ADDR) + EV_STUB_LEN], STUB4D);
            assert_eq!(get32(&ram, EV_TRIGGER_ADDR), 0, "the trigger starts off");
            assert!(ram[off(EV_MAILBOX_ADDR)..off(EV_MAILBOX_ADDR) + 16].iter().all(|b| *b == 0));
            assert_eq!(get32(&ram, TCB_HOOK_ADDR), EV_STUB_ADDR);
        }
    }

    #[test]
    fn the_hook_goes_into_the_field_task_found_by_its_callback_not_a_fixed_slot() {
        // After a battle the field rebuilds its tasks; the field task may sit in another TCB.
        let sentinel = FIELD_TCB_MANAGER + 8;
        let tcb = |n: u32| 0x0223_4DC8 + n * 0x38;
        let build = |field_at: u32| {
            let mut ram = vec![0u8; RAM_LEN];
            // sentinel -> tcb(0) -> tcb(1) -> tcb(2) -> sentinel
            put32(&mut ram, sentinel + 8, tcb(0));
            for n in 0..3 {
                put32(&mut ram, tcb(n) + 8, if n == 2 { sentinel } else { tcb(n + 1) });
                put32(&mut ram, tcb(n) + 0x14, 0x0219_9249);
            }
            put32(&mut ram, tcb(field_at) + 0x14, FIELD_TCB_CALLBACK);
            ram
        };
        assert_eq!(find_field_tcb_slot(&build(0)), Some(tcb(0) + 0x14));
        assert_eq!(find_field_tcb_slot(&build(2)), Some(tcb(2) + 0x14));
        // Already hooked by an earlier prepare: the same slot.
        let mut hooked = build(1);
        put32(&mut hooked, tcb(1) + 0x14, EV_STUB_ADDR);
        assert_eq!(find_field_tcb_slot(&hooked), Some(tcb(1) + 0x14));
        // No field task: nothing to hook (the battle is cancelled, nothing is written).
        let mut none = build(0);
        put32(&mut none, tcb(0) + 0x14, 0x0219_9249);
        assert_eq!(find_field_tcb_slot(&none), None);
        assert_eq!(find_field_tcb_slot(&vec![0u8; RAM_LEN]), None);
        // A list that loops back on itself without the sentinel ends.
        let mut looped = build(0);
        put32(&mut looped, tcb(0) + 0x14, 0x0219_9249);
        put32(&mut looped, tcb(2) + 8, tcb(0));
        assert_eq!(find_field_tcb_slot(&looped), None);
        // The pre-event writes put the hook in that slot.
        let slot = tcb(2) + 0x14;
        let writes = pre_event_writes("beto", BattleRole::Inviter, slot);
        let mut ram = build(2);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, slot), EV_STUB_ADDR);
        assert_eq!(get32(&ram, tcb(0) + 0x14), 0x0219_9249, "other tasks untouched");
    }

    fn ready_ram() -> Vec<u8> {
        let mut ram = vec![0u8; RAM_LEN];
        let manager = 0x0223_4AB0u32;
        put32(&mut ram, OVL_MANAGER_GLOBAL, manager);
        for (i, (id, refs)) in [
            (OVERLAY_IRC_BATTLE, 1u32),
            (27, 1),
            (OVERLAY_IRC_MATCH, 1),
            (OVERLAY_NET_IRC_DEVICE, 1),
            (33, 0),
        ]
        .into_iter()
        .enumerate()
        {
            put32(&mut ram, manager + OVL_ENTRIES_OFFSET + (i * 8) as u32, id);
            put32(&mut ram, manager + OVL_ENTRIES_OFFSET + (i * 8) as u32 + 4, refs);
        }
        let pnet = 0x0227_2034u32;
        put32(&mut ram, PNET_GLOBAL, pnet);
        put32(&mut ram, pnet + PNET_DEV_TABLE_OFFSET, DEV_TABLE_ADDR);
        let state = 0x0227_23B4u32;
        put32(&mut ram, PNET_STATE_GLOBAL, state);
        put32(&mut ram, state + PNET_STATE_FUNC_OFFSET, NETSTATE_IRC_CONNECT);
        let netiw = 0x023D_D9B8u32;
        put32(&mut ram, NETIW_GLOBAL, netiw);
        ram[off(netiw + NETIW_STATE_OFFSET)] = 0;
        put32(&mut ram, SNET_SYSTEM_GLOBAL, 0x0227_2670);
        // Overlay 12 is already patched? leave original so the plan patches it.
        put_bytes(&mut ram, LEVEL_PATCH_ADDR, &[0x00, 0x20]);
        ram
    }

    #[test]
    fn the_in_ring_reports_a_gap_until_the_missing_packet_arrives() {
        let mut ring = InRing::new();
        assert!(!ring.has_gap());
        assert_eq!(ring.push(0, [0; PACKET_SIZE]).len(), 1);
        assert!(ring.push(2, [2; PACKET_SIZE]).is_empty());
        assert!(ring.has_gap(), "seq 1 is missing");
        assert_eq!(ring.push(1, [1; PACKET_SIZE]).len(), 2);
        assert!(!ring.has_gap());
    }

    #[test]
    fn the_link_diagnostic_names_the_sequences_and_the_net_state() {
        let ram = ready_ram();
        let line = link_diagnostic(&ram);
        for part in ["out_seq 0x0", "in_seq 0x0", "pNet 0x2272034", "state 0x0", "netstate 0x20419a9"] {
            assert!(line.contains(part), "{part} in {line}");
        }
        let empty = vec![0u8; (DS_RAM_END - DS_RAM_START) as usize];
        assert!(link_diagnostic(&empty).contains("NetIwSystem 0x0 state -"));
    }

    #[test]
    fn the_install_detector_requires_every_l23_condition() {
        let ram = ready_ram();
        assert!(overlay_active(&ram, OVERLAY_NET_IRC_DEVICE));
        assert!(overlay_active(&ram, OVERLAY_IRC_MATCH));
        assert!(overlay_active(&ram, OVERLAY_IRC_BATTLE));
        assert!(!overlay_active(&ram, 30));
        assert!(install_ready(&ram));
        assert!(link_active(&ram));

        // Any condition missing makes the detector false.
        type Case = (&'static str, Box<dyn Fn(&mut Vec<u8>)>);
        let cases: Vec<Case> = vec![
            ("overlay 31 gone", Box::new(|r| put32(r, 0x0223_4AC0 + 24, 0))),
            ("overlay 174 gone", Box::new(|r| put32(r, 0x0223_4AC0 + 16, 0))),
            ("pNet null", Box::new(|r| put32(r, PNET_GLOBAL, 0))),
            ("pDevTable wrong", Box::new(|r| put32(r, 0x0227_2034 + PNET_DEV_TABLE_OFFSET, 0x0217_56A0))),
            ("pNetState func wrong", Box::new(|r| put32(r, 0x0227_23B4 + PNET_STATE_FUNC_OFFSET, 0x0204_1855))),
            ("NetIwSystem null", Box::new(|r| put32(r, NETIW_GLOBAL, 0))),
            ("NetIwSystem state not 0", Box::new(|r| r[off(0x023D_D9B8 + NETIW_STATE_OFFSET)] = 1)),
            ("sNetSystem null", Box::new(|r| put32(r, SNET_SYSTEM_GLOBAL, 0))),
        ];
        for (name, break_one) in cases {
            let mut broken = ram.clone();
            break_one(&mut broken);
            assert!(!install_ready(&broken), "{name}");
        }

        // The game frees NetIwSystem as soon as negotiation is done (NetIw_Update state 13, the
        // 0x0D poke): the link is still running.
        let mut negotiated = ram.clone();
        put32(&mut negotiated, NETIW_GLOBAL, 0);
        assert!(link_active(&negotiated), "NetIwSystem is freed while the link runs");

        // After the game exits the IR event the link is gone.
        let mut exited = ram.clone();
        put32(&mut exited, PNET_GLOBAL, 0);
        put32(&mut exited, NETIW_GLOBAL, 0);
        put32(&mut exited, SNET_SYSTEM_GLOBAL, 0);
        assert!(!link_active(&exited));
    }

    #[test]
    fn the_table_patch_maps_the_stubs_and_only_writes_when_the_conditions_hold() {
        let table = dev_table();
        let at = |offset: usize| u32::from_le_bytes(table[offset..offset + 4].try_into().unwrap());
        assert_eq!(at(0x64), STUB_SEND, "send");
        assert_eq!(at(0x68), STUB_SETRECV, "setRecvCallback");
        assert_eq!(at(0x7C), STUB_THREE, "getConnectBits = 3");
        assert_eq!(at(0x80), STUB_NETID, "getNetId");
        assert_eq!(at(0x74), STUB_TRUE, "isEnded TRUE (spike 4/6)");
        assert_eq!(at(0x88), STUB_FALSE, "isError starts false");
        assert_eq!(at(0x8C), STUB_VOID, "setDisconnectError void");
        assert_eq!(at(0x9C), STUB_POLL, "poll");
        assert_eq!(at(0x0C), STUB_FALSE, "update false");
        assert_eq!(at(0x10), STUB_TRUE, "disconnect? true");
        assert_eq!(at(0x00), 0, "prepare stays NULL");
        assert_eq!(at(0x14), STUB_TRUE, "end true");
        assert_eq!(at(0xB4), STUB_VOID, "startLink void");

        let mut ram = ready_ram();
        let writes = install_writes(&ram).expect("conditions hold");
        for write in &writes {
            assert!(
                allowed(write.addr, write.bytes.len()),
                "write outside allowed: 0x{:08X}+{}",
                write.addr,
                write.bytes.len()
            );
        }
        assert!(writes.iter().any(|w| w.addr == DEV_TABLE_ADDR && w.bytes == table));
        assert!(writes.iter().any(|w| {
            w.addr == 0x023D_D9B8 + NETIW_STATE_OFFSET
                && w.bytes.as_slice() == [NETIW_STATE_WAIT_NEGOTIATED]
        }));
        assert!(writes.iter().any(|w| {
            w.addr == LEVEL_PATCH_ADDR && w.bytes == LEVEL_PATCH_BYTES.to_vec()
        }));
        apply(&mut ram, &writes);
        assert_eq!(&ram[off(DEV_TABLE_ADDR)..off(DEV_TABLE_ADDR) + DEV_TABLE_LEN], table);
        assert_eq!(ram[off(0x023D_D9B8 + NETIW_STATE_OFFSET)], 0x0D);
        assert_eq!(&ram[off(LEVEL_PATCH_ADDR)..off(LEVEL_PATCH_ADDR) + 2], [0x70, 0x47]);

        // Overlay 12 not loaded: no level write, still table + NetIwSystem.
        let mut no12 = ready_ram();
        put32(&mut no12, 0x0223_4AC0, 99);
        let writes = install_writes(&no12).expect("conditions hold");
        assert!(!writes.iter().any(|w| w.addr == LEVEL_PATCH_ADDR));
        // Already patched overlay 12: no extra write.
        assert_eq!(level_patch_write(&ram), None);
        // Conditions missing: nothing is written at all.
        let mut broken = ready_ram();
        put32(&mut broken, PNET_GLOBAL, 0);
        assert_eq!(install_writes(&broken), None);
        let mut armed = ready_ram();
        let installed = install_writes(&armed).expect("conditions hold");
        apply(&mut armed, &installed);
        let write = raise_error_write(&armed).expect("the fake table is ours");
        assert_eq!(write.addr, DEV_TABLE_ADDR + DEV_TABLE_IS_ERROR_OFFSET);
        assert_eq!(write.bytes, STUB_TRUE.to_le_bytes().to_vec());
    }

    #[test]
    fn is_error_is_raised_only_while_the_fake_table_is_still_ours() {
        // B3: RaiseError must not write the dev table after overlay 31 unloads or once the table
        // is the game's own again.
        let mut ram = ready_ram();
        let installed = install_writes(&ram).expect("conditions hold");
        apply(&mut ram, &installed);
        assert_eq!(
            get32(&ram, DEV_TABLE_ADDR + DEV_TABLE_SEND_OFFSET),
            STUB_SEND,
            "send is our stub"
        );
        let write = raise_error_write(&ram).expect("overlay 31 active and fake table in place");
        assert_eq!(write.addr, DEV_TABLE_ADDR + DEV_TABLE_IS_ERROR_OFFSET);
        assert_eq!(write.bytes, STUB_TRUE.to_le_bytes().to_vec());
        let mut raised = ram.clone();
        apply(&mut raised, &[write]);
        assert_eq!(get32(&raised, DEV_TABLE_ADDR + DEV_TABLE_IS_ERROR_OFFSET), STUB_TRUE);

        // Overlay 31 unloaded: no write at all, RAM byte-identical.
        let mut unloaded = ram.clone();
        put32(&mut unloaded, 0x0223_4AC0 + 3 * 8 + 4, 0);
        assert!(!overlay_active(&unloaded, OVERLAY_NET_IRC_DEVICE));
        let before = unloaded.clone();
        assert_eq!(raise_error_write(&unloaded), None);
        assert_eq!(unloaded, before, "RAM byte-identical");

        // The table's send entry is not our stub: nothing written either.
        let mut replaced = ram.clone();
        put32(&mut replaced, DEV_TABLE_ADDR + DEV_TABLE_SEND_OFFSET, 0x0201_0001);
        assert_eq!(raise_error_write(&replaced), None);
    }

    #[test]
    fn the_in_ring_never_gets_more_packets_than_the_game_has_room_for() {
        // Packets reach us in bursts over the network; the game's poll empties the ring once a
        // frame. Writing past the 16 slots would overwrite packets it has not read yet.
        let packet = |seq: u32| {
            let mut p = [0u8; PACKET_SIZE];
            p[0] = seq as u8;
            p
        };
        let mut ram = vec![0u8; RAM_LEN];
        let mut queue: Vec<(u32, [u8; PACKET_SIZE])> = (0..20).map(|seq| (seq, packet(seq))).collect();
        assert_eq!(in_ring_room(&ram), RING_SLOTS);
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 16, "only what fits");
        assert_eq!(queue.len(), 4, "the rest waits");
        assert_eq!(in_ring_room(&ram), 0);
        let mut budget = RECV_RING_FRAME_BUDGET;
        assert!(
            take_deliverable(&ram, &mut queue, &mut budget).is_empty(),
            "no room: nothing written"
        );
        // The game read 10 of them: 10 slots are free again.
        put32(&mut ram, IN_READ_ADDR, 10);
        assert_eq!(in_ring_room(&ram), 10);
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 20);
        assert!(queue.is_empty());
        // Seq 16..19 went to slots 0..3 (already read); slots 10..15 still hold 10..15 unread.
        assert_eq!(ram[off(IN_RING_ADDR)], 16);
        assert_eq!(ram[off(IN_RING_ADDR + 10 * RING_SLOT_SIZE)], 10);
    }

    fn sized_packet(seq: u32, size: u8, flags: u8) -> [u8; PACKET_SIZE] {
        let mut packet = [0u8; PACKET_SIZE];
        packet[0] = seq as u8;
        packet[2] = size;
        packet[4] = flags;
        packet
    }

    fn in_slot(ram: &[u8], seq: u32) -> [u8; PACKET_SIZE] {
        let at = off(IN_RING_ADDR + (seq % RING_SLOTS) * RING_SLOT_SIZE);
        ram[at..at + PACKET_SIZE].try_into().unwrap()
    }

    #[test]
    fn a_frames_recv_budget_fits_two_93_byte_fragments_and_keeps_the_third_queued() {
        // The bug: 3 x 93-byte party-sync fragments = 279 B in one frame exceeded the game's
        // 192-byte receive ring (free > size), so the game raised its connection error. 2 x 93 =
        // 186 fits; the third waits for the next frame's fresh budget.
        assert_eq!(NET_RECV_RING_BYTES, 192);
        assert_eq!(RECV_RING_FRAME_BUDGET, 191);
        let long = |seq| sized_packet(seq, 93, 2);
        let mut ram = vec![0u8; RAM_LEN];
        let mut queue: Vec<(u32, [u8; PACKET_SIZE])> = (0..3).map(|seq| (seq, long(seq))).collect();
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 2, "two fragments delivered");
        assert_eq!(queue, vec![(2, long(2))], "the third stays queued, in order");
        assert_eq!(budget, RECV_RING_FRAME_BUDGET - 186);
        assert_eq!(in_slot(&ram, 0), long(0));
        assert_eq!(in_slot(&ram, 1), long(1));
        assert!(ram[off(IN_RING_ADDR + 2 * RING_SLOT_SIZE)..off(IN_RING_ADDR + 2 * RING_SLOT_SIZE) + PACKET_SIZE]
            .iter()
            .all(|b| *b == 0), "slot 2 untouched");

        // Next frame with a fresh budget takes the third.
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 3);
        assert!(queue.is_empty());
        assert_eq!(in_slot(&ram, 2), long(2));
        assert_eq!(budget, RECV_RING_FRAME_BUDGET - 93);
    }

    #[test]
    fn a_mixed_burst_fits_exactly_and_preserves_sequence_order() {
        let mut ram = vec![0u8; RAM_LEN];
        let packets = vec![
            (0, sized_packet(0, 93, 2)),
            (1, sized_packet(1, 5, 1)),
            (2, sized_packet(2, 93, 2)),
            (3, sized_packet(3, 5, 1)),
        ];
        let mut queue = packets.clone();
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        // 93 + 5 + 93 = 191 exactly fills the frame; the fourth packet waits.
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 3);
        assert_eq!(queue, vec![packets[3]]);
        assert_eq!(budget, 0);
        for (seq, packet) in packets.iter().take(3) {
            assert_eq!(in_slot(&ram, *seq), *packet, "packet {seq} in order");
        }

        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 4);
        assert!(queue.is_empty());
        assert_eq!(in_slot(&ram, 3), packets[3].1);
    }

    #[test]
    fn the_slot_limit_and_the_byte_budget_hold_together() {
        // Enough slots, not enough bytes: 20-byte packets stop at 9 (180 B <= 191).
        let packet = |seq| sized_packet(seq, 20, 0);
        let mut ram = vec![0u8; RAM_LEN];
        let mut queue: Vec<_> = (0..20).map(|seq| (seq, packet(seq))).collect();
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 9);
        assert_eq!(queue.len(), 11);
        assert_eq!(in_ring_room(&ram), RING_SLOTS - 9);
        assert_eq!(budget, RECV_RING_FRAME_BUDGET - 180);

        // Enough bytes, not enough slots: small packets stop at the 16-slot ring.
        let small = |seq| sized_packet(seq, 5, 0);
        let mut ram = vec![0u8; RAM_LEN];
        let mut queue: Vec<_> = (0..20).map(|seq| (seq, small(seq))).collect();
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 16, "only 16 slots");
        assert_eq!(queue.len(), 4);
        assert_eq!(budget, RECV_RING_FRAME_BUDGET - 16 * 5);
        let mut budget = RECV_RING_FRAME_BUDGET;
        assert!(take_deliverable(&ram, &mut queue, &mut budget).is_empty());
    }

    #[test]
    fn an_oversized_head_is_delivered_alone_instead_of_wedging_the_queue() {
        // No observed battle packet exceeds 93 bytes. If one ever did (long flag plus a size byte
        // over 191), withholding it forever would block every later packet; deliver it alone on
        // an otherwise empty frame instead, so the game reports its connection error rather than
        // the link stalling silently with a growing queue.
        let mut ram = vec![0u8; RAM_LEN];
        let oversized = sized_packet(0, 0x20, 0x08); // 0x20 + 0xff = 287 bytes
        assert!(packet_recv_bytes(&oversized) > RECV_RING_FRAME_BUDGET);
        let next = sized_packet(1, 5, 0);
        let mut queue = vec![(0, oversized), (1, next)];
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 1, "only the oversized head");
        assert_eq!(queue, vec![(1, next)]);
        assert_eq!(budget, 0, "no budget left this frame");
        assert_eq!(in_slot(&ram, 0), oversized);

        // The packet behind it waits for the next frame, in order.
        let mut budget = RECV_RING_FRAME_BUDGET;
        let writes = take_deliverable(&ram, &mut queue, &mut budget);
        apply(&mut ram, &writes);
        assert_eq!(get32(&ram, IN_SEQ_ADDR), 2);
        assert!(queue.is_empty());
        assert_eq!(in_slot(&ram, 1), next);
    }

    #[test]
    fn the_payload_bytes_follow_the_games_size_byte_and_long_flag() {
        assert_eq!(packet_recv_bytes(&sized_packet(0, 93, 2)), 93);
        assert_eq!(packet_recv_bytes(&sized_packet(0, 5, 1)), 5);
        assert_eq!(packet_recv_bytes(&sized_packet(0, 0x20, 0x08)), 0x20 + 0xff);
        assert_eq!(packet_recv_bytes(&sized_packet(0, 0, 0)), 0);
    }

    #[test]
    fn an_out_ring_overrun_is_reported_not_read_as_packets() {
        let mut ram = vec![0u8; RAM_LEN];
        put32(&mut ram, OUT_SEQ_ADDR, 40);
        let mut last = 0;
        let drained = drain_out(&ram, &mut last);
        assert_eq!(drained.lost, 24, "the game overwrote 24 packets before we read them");
        assert_eq!(drained.packets.first().map(|(seq, _)| *seq), Some(24));
        assert_eq!(drained.packets.len(), 16);
        assert_eq!(last, 40);
    }

    #[test]
    fn the_rings_move_packets_by_seq_slot_and_keep_in_order() {
        let mut ram = vec![0u8; RAM_LEN];
        let packet = |tag: u8| {
            let mut p = [0u8; PACKET_SIZE];
            p[0] = tag;
            p[PACKET_SIZE - 1] = tag.wrapping_add(1);
            p
        };
        put32(&mut ram, OUT_SEQ_ADDR, 2);
        put_bytes(&mut ram, OUT_RING_ADDR, &packet(7));
        put_bytes(&mut ram, OUT_RING_ADDR + RING_SLOT_SIZE, &packet(8));
        let mut last = 0;
        let drained = drain_out(&ram, &mut last);
        assert_eq!(last, 2);
        assert_eq!(drained.packets, vec![(0, packet(7)), (1, packet(8))]);
        assert_eq!(drained.lost, 0);
        assert!(drain_out(&ram, &mut last).packets.is_empty(), "nothing new");

        // Ring wrap: seq 16 lands in slot 0.
        put32(&mut ram, OUT_SEQ_ADDR, 18);
        put_bytes(&mut ram, OUT_RING_ADDR, &packet(9));
        put_bytes(&mut ram, OUT_RING_ADDR + RING_SLOT_SIZE, &packet(10));
        last = 16;
        assert_eq!(
            drain_out(&ram, &mut last).packets,
            vec![(16, packet(9)), (17, packet(10))]
        );

        // In-ring ordering: out-of-order arrives first, then the gap fills in sequence order.
        let mut ring = InRing::new();
        assert!(ring.push(2, packet(3)).is_empty());
        assert_eq!(ring.push(0, packet(1)), vec![(0, packet(1))]);
        assert_eq!(
            ring.push(1, packet(2)),
            vec![(1, packet(2)), (2, packet(3))]
        );
        assert!(ring.push(0, packet(1)).is_empty(), "duplicate ignored");
        assert_eq!(ring.next_seq(), 3);
        let writes = in_ring_writes(&[(0, packet(1)), (1, packet(2))]);
        let mut ram2 = vec![0u8; RAM_LEN];
        apply(&mut ram2, &writes);
        assert_eq!(
            &ram2[off(IN_RING_ADDR)..off(IN_RING_ADDR) + PACKET_SIZE],
            packet(1)
        );
        assert_eq!(
            &ram2[off(IN_RING_ADDR + RING_SLOT_SIZE)..off(IN_RING_ADDR + RING_SLOT_SIZE) + PACKET_SIZE],
            packet(2)
        );
        assert_eq!(get32(&ram2, IN_SEQ_ADDR), 2);
        for write in &writes {
            assert!(
                write.addr >= IN_RING_ADDR && write.addr < IN_RING_ADDR + RING_BYTES as u32
                    || write.addr == IN_SEQ_ADDR
            );
        }
    }
}
