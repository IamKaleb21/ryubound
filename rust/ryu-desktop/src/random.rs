//! Random 128-bit tokens and ids: `/dev/urandom` when available, else a mixed fallback.
//!
//! The fallback mixes the clock, the process id, a counter and a stack address through splitmix64
//! so a Windows build still gets sixteen non-trivial bytes and never a time-only token.

use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Sixteen random bytes for a loopback token or a trade/battle id.
#[must_use]
pub fn random_16() -> [u8; 16] {
    let mut bytes = [0u8; 16];
    if read_urandom(&mut bytes).is_ok() {
        return bytes;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let counter = NEXT.fetch_add(1, Ordering::Relaxed);
    let local = 0u8;
    let address = (&raw const local) as usize as u64;
    fill_mixed(
        &mut bytes,
        fallback_seed(nanos, std::process::id(), counter, address),
    );
    bytes
}

fn read_urandom(bytes: &mut [u8]) -> std::io::Result<()> {
    let mut file = std::fs::File::open("/dev/urandom")?;
    file.read_exact(bytes)
}

/// The mixed seed of the fallback: clock, process id, per-process counter and stack address.
fn fallback_seed(nanos: u128, pid: u32, counter: u64, address: u64) -> u64 {
    let low = nanos as u64;
    let high = (nanos >> 64) as u64;
    low ^ high.rotate_left(29)
        ^ (u64::from(pid) << 32)
        ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ address.rotate_left(17)
}

/// Fill `bytes` with splitmix64 output seeded by `seed`.
fn fill_mixed(bytes: &mut [u8], seed: u64) {
    let mut state = seed;
    for chunk in bytes.chunks_mut(8) {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let raw = z.to_le_bytes();
        chunk.copy_from_slice(&raw[..chunk.len()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_fills_all_sixteen_bytes_and_changes_with_the_seed() {
        let mut a = [0u8; 16];
        let mut b = [0u8; 16];
        let seed = fallback_seed(1_700_000_000_000_000_000, 42, 0, 0x1000);
        fill_mixed(&mut a, seed);
        fill_mixed(&mut b, fallback_seed(1_700_000_000_000_000_001, 42, 0, 0x1000));
        assert_ne!(a, [0u8; 16], "the fallback fills every byte");
        assert_ne!(a, b, "a later clock gives different bytes");
        let mut same = [0u8; 16];
        fill_mixed(&mut same, seed);
        assert_eq!(a, same, "the mixer is deterministic for a given seed");
        let mut other = [0u8; 16];
        fill_mixed(&mut other, fallback_seed(1_700_000_000_000_000_000, 43, 0, 0x1000));
        assert_ne!(a, other, "another process gives different bytes");
    }

    #[test]
    fn two_tokens_are_sixteen_bytes_and_differ() {
        let first = random_16();
        let second = random_16();
        assert_eq!(first.len(), 16);
        assert_ne!(first, second, "two tokens differ");
        assert_ne!(first, [0u8; 16]);
    }
}
