//! Trades between two running games: the pure app<->app protocol, the local journal, received-slot
//! validation, and the pure write/reconcile plans the emulator thread executes.

pub mod enforce;
pub mod executor;
pub mod identity;
pub mod journal;
pub mod protocol;
pub mod recovery;
pub mod validate;

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use protocol::Action;

/// One page action with the channel the emulator thread answers the Tauri command on, so a refused
/// command (a reserved Pokémon, a prepared trade that cannot be cancelled) reaches the page as an
/// error.
pub struct Request {
    pub action: Action,
    pub reply: Option<Sender<Result<(), String>>>,
}

#[cfg(test)]
mod handle_tests {
    use super::*;

    #[test]
    fn the_handle_waits_for_the_emulator_and_queues_page_actions() {
        let (handle, inbox) = channel();
        let responder = std::thread::spawn(move || {
            let mut actions = Vec::new();
            while let Ok(request) = inbox.rx.recv() {
                actions.push(request.action);
                if let Some(reply) = request.reply {
                    let _ = reply.send(Ok(()));
                }
            }
            actions
        });
        let id = handle.offer("ana".to_string(), 2).expect("offer");
        assert!(!id.is_empty());
        handle.answer(id.clone(), Some(1)).expect("answer");
        handle.confirm(id.clone()).expect("confirm");
        handle.cancel(id.clone()).expect("cancel");
        drop(handle);
        let actions = responder.join().expect("responder");
        assert_eq!(
            actions,
            vec![
                protocol::Action::Offer {
                    id: id.clone(),
                    to: "ana".to_string(),
                    slot: 2,
                },
                protocol::Action::Answer {
                    id: id.clone(),
                    slot: Some(1),
                },
                protocol::Action::Confirm { id: id.clone() },
                protocol::Action::Cancel { id },
            ]
        );
    }

    #[test]
    fn a_command_refused_by_the_emulator_returns_its_error() {
        let (handle, inbox) = channel();
        let responder = std::thread::spawn(move || {
            if let Ok(request) = inbox.rx.recv()
                && let Some(reply) = request.reply
            {
                let _ = reply.send(Err("that Pokémon is already in another open trade".into()));
            }
        });
        let error = handle
            .offer("ana".to_string(), 0)
            .expect_err("refused by the runtime");
        assert!(error.contains("already in another open trade"), "{error}");
        let _ = responder.join();
    }
}

#[cfg(test)]
mod id_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn trade_ids_are_random_hex_not_time_only() {
        let mut seen = HashSet::new();
        for _ in 0..64 {
            let id = new_id();
            assert!(id.starts_with('t'), "{id}");
            let hex = &id[1..];
            assert_eq!(hex.len(), 32, "128 random bits: {id}");
            assert!(hex.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
            assert!(seen.insert(id), "an id repeated");
        }
    }
}

/// A handle the page's Tauri commands use to send actions to the emulator thread.
#[derive(Clone, Debug)]
pub struct Handle {
    tx: Sender<Request>,
}

impl Handle {
    /// Offer the Pokémon in `slot` to `to`; returns the new trade id once the emulator accepted it.
    pub fn offer(&self, to: String, slot: u8) -> Result<String, String> {
        let id = new_id();
        self.request(Action::Offer {
            id: id.clone(),
            to,
            slot,
        })?;
        Ok(id)
    }

    /// Answer a partner's offer: `Some(slot)` accepts with that slot, `None` declines.
    pub fn answer(&self, id: String, slot: Option<u8>) -> Result<(), String> {
        self.request(Action::Answer { id, slot })
    }

    /// The proposer confirms the partner's answer.
    pub fn confirm(&self, id: String) -> Result<(), String> {
        self.request(Action::Confirm { id })
    }

    /// Cancel a trade that has not been prepared yet.
    pub fn cancel(&self, id: String) -> Result<(), String> {
        self.request(Action::Cancel { id })
    }

    fn request(&self, action: Action) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Request {
                action,
                reply: Some(tx),
            })
            .map_err(|_| "The game is not running.".to_string())?;
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(result) => result,
            Err(_) => Err("The game did not answer the trade command.".to_string()),
        }
    }
}

/// The emulator thread's end of the page action channel.
pub struct Inbox {
    rx: Receiver<Request>,
}

impl Inbox {
    /// Every request queued since the last call, in order.
    pub fn requests(&self) -> Vec<Request> {
        let mut requests = Vec::new();
        while let Ok(request) = self.rx.try_recv() {
            requests.push(request);
        }
        requests
    }
}

/// Create the page-command channel: a handle for the Tauri commands and an inbox for the emulator
/// thread.
pub fn channel() -> (Handle, Inbox) {
    let (tx, rx) = mpsc::channel();
    (Handle { tx }, Inbox { rx })
}

/// A random 128-bit trade id (no time-only ids): 16 bytes from `/dev/urandom`, or a mixed fallback
/// when the device is unavailable.
pub fn new_id() -> String {
    new_prefixed_id('t')
}

/// A random 128-bit id with the given prefix (`t` for trades, `b` for battles).
pub fn new_prefixed_id(prefix: char) -> String {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
    if read.is_err() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos() as u64);
        let mut state = nanos
            ^ (u64::from(std::process::id()) << 32)
            ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for chunk in bytes.chunks_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let raw = state.to_le_bytes();
            chunk.copy_from_slice(&raw[..chunk.len()]);
        }
    }
    format!("{prefix}{}", hex_encode(&bytes))
}

/// Lowercase hex of `bytes`, two digits per byte.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
    }
    out
}

/// Bytes of an even-length hex string; an odd length or a non-hex pair is an error.
pub fn hex_decode(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("hex must have an even number of digits".to_string());
    }
    (0..hex.len() / 2)
        .map(|i| {
            u8::from_str_radix(hex.get(i * 2..i * 2 + 2).ok_or("hex is too short")?, 16)
                .map_err(|_| "hex must be lowercase or uppercase byte pairs".to_string())
        })
        .collect()
}

/// Decode a 220-byte party slot from hex.
pub fn slot_from_hex(hex: &str) -> Result<[u8; protocol::SLOT_LEN], String> {
    let bytes = hex_decode(hex)?;
    let len = bytes.len();
    bytes
        .try_into()
        .map_err(|_| format!("a party slot is {} bytes, not {len}", protocol::SLOT_LEN))
}

/// Fixed data for unit tests: a valid encrypted PK5 record and a `<mon>` page object.
#[cfg(test)]
pub(crate) mod test_support {
    use serde_json::{Value, json};

    use super::protocol::{Mon, SLOT_LEN};

    const BLOCKS_START: usize = 8;
    const BLOCKS_END: usize = 136;
    const BLOCK_SIZE: usize = 32;

    const BLOCK_POSITION: [[usize; 4]; 24] = [
        [0, 1, 2, 3],
        [0, 1, 3, 2],
        [0, 2, 1, 3],
        [0, 3, 1, 2],
        [0, 2, 3, 1],
        [0, 3, 2, 1],
        [1, 0, 2, 3],
        [1, 0, 3, 2],
        [2, 0, 1, 3],
        [3, 0, 1, 2],
        [2, 0, 3, 1],
        [3, 0, 2, 1],
        [1, 2, 0, 3],
        [1, 3, 0, 2],
        [2, 1, 0, 3],
        [3, 1, 0, 2],
        [2, 3, 0, 1],
        [3, 2, 0, 1],
        [1, 2, 3, 0],
        [1, 3, 2, 0],
        [2, 1, 3, 0],
        [3, 1, 2, 0],
        [2, 3, 1, 0],
        [3, 2, 1, 0],
    ];

    const BLOCK_POSITION_INVERT: [usize; 24] = [
        0, 1, 2, 4, 3, 5, 6, 7, 12, 18, 13, 19, 8, 10, 14, 20, 16, 22, 9, 11, 15, 21, 17, 23,
    ];

    fn u16_at(b: &[u8], o: usize) -> u16 {
        u16::from_le_bytes([b[o], b[o + 1]])
    }

    fn u32_at(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    }

    fn crypt_array(b: &mut [u8], start: usize, end: usize, mut seed: u32) {
        for i in (start..end).step_by(2) {
            seed = seed.wrapping_mul(0x41c6_4e6d).wrapping_add(0x6073);
            let v = u16_at(b, i) ^ (seed >> 16) as u16;
            b[i..i + 2].copy_from_slice(&v.to_le_bytes());
        }
    }

    fn shuffle(src: &[u8], out: &mut [u8], row: [usize; 4]) {
        for (i, &from) in row.iter().enumerate() {
            let s = BLOCKS_START + from * BLOCK_SIZE;
            let d = BLOCKS_START + i * BLOCK_SIZE;
            out[d..d + BLOCK_SIZE].copy_from_slice(&src[s..s + BLOCK_SIZE]);
        }
    }

    fn checksum(b: &[u8]) -> u16 {
        (BLOCKS_START..BLOCKS_END)
            .step_by(2)
            .fold(0u16, |sum, i| sum.wrapping_add(u16_at(b, i)))
    }

    /// A plain, valid PK5 party record for `pid` of `species`.
    fn plain(pid: u32, species: u16) -> Vec<u8> {
        let mut b = vec![0u8; SLOT_LEN];
        b[0..4].copy_from_slice(&pid.to_le_bytes());
        b[0x08..0x0a].copy_from_slice(&species.to_le_bytes());
        b[0x0c..0x0e].copy_from_slice(&7u16.to_le_bytes());
        b[0x0e..0x10].copy_from_slice(&9u16.to_le_bytes());
        b[0x15] = 9;
        for (i, ch) in "PIKA".bytes().enumerate() {
            b[0x48 + i * 2..0x4a + i * 2].copy_from_slice(&u16::from(ch).to_le_bytes());
        }
        b[0x28..0x2a].copy_from_slice(&33u16.to_le_bytes());
        b[0x40] = 0;
        b[0x41] = 5;
        b[0x8c] = 12;
        b[0x8e..0x90].copy_from_slice(&5u16.to_le_bytes());
        b[0x90..0x92].copy_from_slice(&20u16.to_le_bytes());
        for off in (0x92..0x9c).step_by(2) {
            b[off..off + 2].copy_from_slice(&10u16.to_le_bytes());
        }
        b
    }

    /// Encrypt a plain record as the game stores it.
    fn encrypt(plain: &[u8]) -> [u8; SLOT_LEN] {
        let mut d = plain.to_vec();
        let pid = u32_at(&d, 0);
        let sum = checksum(&d);
        d[6..8].copy_from_slice(&sum.to_le_bytes());
        let mut out = d.clone();
        shuffle(
            &d,
            &mut out,
            BLOCK_POSITION[BLOCK_POSITION_INVERT[((pid >> 13) & 31) as usize % 24]],
        );
        crypt_array(&mut out, BLOCKS_START, BLOCKS_END, u32::from(sum));
        let len = out.len();
        crypt_array(&mut out, BLOCKS_END, len, pid);
        out.try_into().expect("220 bytes")
    }

    /// A valid encrypted 220-byte slot carrying `pid`.
    pub fn slot_bytes(pid: u32, species: u16) -> [u8; SLOT_LEN] {
        encrypt(&plain(pid, species))
    }

    /// A `<mon>` page object: the party entry fields the trade tests care about plus `slot`.
    pub fn mon_json(pid: u32, slot: u8) -> Value {
        json!({
            "key": format!("{pid:08x}-7-9"),
            "species": 25,
            "name": "PIKACHU",
            "nickname": "PIKA",
            "level": 12,
            "hp": 5,
            "maxHp": 20,
            "item": null,
            "isEgg": false,
            "dead": false,
            "gender": "M",
            "shiny": false,
            "status": null,
            "types": ["Electric"],
            "ability": "Static",
            "nature": "Modest",
            "moves": [],
            "slot": slot,
        })
    }

    /// A [`Mon`] with its raw slot bytes.
    pub fn mon(pid: u32, slot: u8) -> Mon {
        Mon {
            slot,
            pid,
            json: mon_json(pid, slot),
            bytes: Some(slot_bytes(pid, 25)),
        }
    }
}
