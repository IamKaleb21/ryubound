//! The Rust port of `rust/adapter/pk5.ts`, which wraps souldew's PK4/PK5 crypto
//! (`shared/gen4save.mjs`: `cryptArray`, `decryptPK4`, `encryptPK4`).
//!
//! Bytes cross as lowercase hex. The guard (`rust/adapter/pk5.guard.ts`) runs before every call,
//! so only 136-, 220- or 236-byte Pokémon reach this code.

#![forbid(unsafe_code)]

/// Block order per shuffle value, as in `BLOCK_POSITION` (`shared/gen4save.mjs:18`).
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

/// Inverse shuffle rows, as in `BLOCK_POSITION_INVERT` (`shared/gen4save.mjs:24`).
const BLOCK_POSITION_INVERT: [usize; 24] = [
    0, 1, 2, 4, 3, 5, 6, 7, 12, 18, 13, 19, 8, 10, 14, 20, 16, 22, 9, 11, 15, 21, 17, 23,
];

/// Start and end of the checksummed, PRNG-encrypted block area.
const BLOCKS_START: usize = 8;
const BLOCKS_END: usize = 136;
const BLOCK_SIZE: usize = 32;

fn from_hex(hex: &str) -> Result<Vec<u8>, String> {
    (0..hex.len() / 2)
        .map(|i| {
            hex.get(i * 2..i * 2 + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| "TypeError: hex must be lowercase byte pairs".to_string())
        })
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// `cryptArray`: XOR each little-endian u16 with the high half of the Gen 4/5 LCRNG.
fn crypt_array(b: &mut [u8], start: usize, end: usize, mut seed: u32) {
    for i in (start..end).step_by(2) {
        seed = seed.wrapping_mul(0x41c6_4e6d).wrapping_add(0x6073);
        let v = u16_at(b, i) ^ (seed >> 16) as u16;
        b[i..i + 2].copy_from_slice(&v.to_le_bytes());
    }
}

/// Shuffle row picked by bits 13..17 of the PID.
fn shuffle_index(pid: u32) -> usize {
    ((pid >> 13) & 31) as usize % 24
}

/// Copy the four 32-byte blocks of `src` into `out` in the order `row` gives.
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

/// `decryptPK4` on raw bytes: returns the plain Pokémon and whether its checksum matched.
pub fn decrypt_bytes(src: &[u8]) -> (Vec<u8>, bool) {
    let mut d = src.to_vec();
    let pid = u32_at(&d, 0);
    let chk = u16_at(&d, 6);
    crypt_array(&mut d, BLOCKS_START, BLOCKS_END, u32::from(chk));
    if d.len() > BLOCKS_END {
        let len = d.len();
        crypt_array(&mut d, BLOCKS_END, len, pid);
    }
    let mut out = d.clone();
    shuffle(&d, &mut out, BLOCK_POSITION[shuffle_index(pid)]);
    let ok = checksum(&out) == chk;
    (out, ok)
}

/// `encryptPK4` on raw bytes: the inverse of [`decrypt_bytes`].
pub fn encrypt_bytes(plain: &[u8]) -> Vec<u8> {
    let mut d = plain.to_vec();
    let pid = u32_at(&d, 0);
    let sum = checksum(&d);
    d[6..8].copy_from_slice(&sum.to_le_bytes());
    let mut out = d.clone();
    shuffle(
        &d,
        &mut out,
        BLOCK_POSITION[BLOCK_POSITION_INVERT[shuffle_index(pid)]],
    );
    crypt_array(&mut out, BLOCKS_START, BLOCKS_END, u32::from(sum));
    if out.len() > BLOCKS_END {
        let len = out.len();
        crypt_array(&mut out, BLOCKS_END, len, pid);
    }
    out
}

/// Port of `decryptPk` (`rust/adapter/pk5.ts:20`).
pub fn decrypt_pk(hex: String) -> Result<serde_json::Value, String> {
    let (data, checksum_ok) = decrypt_bytes(&from_hex(&hex)?);
    Ok(serde_json::json!({ "data": to_hex(&data), "checksumOk": checksum_ok }))
}

/// Port of `encryptPk` (`rust/adapter/pk5.ts:27`).
pub fn encrypt_pk(hex: String) -> Result<String, String> {
    Ok(to_hex(&encrypt_bytes(&from_hex(&hex)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(size: usize, pid: u32) -> Vec<u8> {
        let mut b: Vec<u8> = (0..size).map(|i| (i * 7 + 3) as u8).collect();
        b[0..4].copy_from_slice(&pid.to_le_bytes());
        b
    }

    #[test]
    fn round_trip_every_size_and_block_order() {
        for size in [136, 220, 236] {
            for shift in 0..32u32 {
                let plain = sample(size, 0x1234_0000 ^ (shift << 13));
                let (back, ok) = decrypt_bytes(&encrypt_bytes(&plain));
                assert!(ok, "checksum for size {size}, shift {shift}");
                assert_eq!(back[8..], plain[8..], "body for size {size}, shift {shift}");
                assert_eq!(back[0..4], plain[0..4]);
            }
        }
    }

    #[test]
    fn corrupt_byte_fails_checksum() {
        let mut enc = encrypt_bytes(&sample(220, 0xdead_beef));
        enc[40] ^= 0xff;
        assert!(!decrypt_bytes(&enc).1);
    }

    #[test]
    fn encrypt_writes_checksum_at_offset_6() {
        let plain = sample(136, 7);
        let enc = encrypt_bytes(&plain);
        assert_eq!(u16_at(&enc, 6), checksum(&plain));
    }

    #[test]
    fn hex_wrappers_match_bytes() {
        let plain = sample(220, 42);
        let enc = encrypt_pk(to_hex(&plain)).unwrap();
        let v = decrypt_pk(enc).unwrap();
        assert_eq!(v["checksumOk"], true);
        assert_eq!(v["data"].as_str().unwrap()[16..], to_hex(&plain)[16..]);
    }
}
