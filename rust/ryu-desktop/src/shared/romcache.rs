//! The cached ghost-patched ROM image.
//!
//! The source ROM is never modified: the patched image is built once with
//! [`ryu_core::world::rom::patch_rom`] and kept at
//! `$XDG_CACHE_HOME/ryubound/rom/<sha256 of the source ROM>-<patch format version>.nds`, written
//! to a temporary file and renamed into place. A session that finds a complete image reuses it.

use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The format version of the ghost patch: bump it when the patched image layout changes.
pub const PATCH_FORMAT_VERSION: u32 = 3;

/// The cache file name for one source ROM hash and patch format version.
#[must_use]
pub fn cache_file_name(hash_hex: &str, version: u32) -> String {
    format!("{hash_hex}-{version}.nds")
}

/// Lowercase hex SHA-256 of a file, read in chunks.
pub fn source_sha256(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// The sidecar with the SHA-256 of the full cached image, written atomically after the image.
#[must_use]
pub fn cache_sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".sha256");
    PathBuf::from(name)
}

/// Lowercase SHA-256 of bytes in memory.
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Write `bytes` atomically with a unique temporary name next to `path` (two sessions building
/// the same cache entry cannot collide), then rename it over `path`.
fn write_atomic_unique(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp.{}.{seq}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let result = std::fs::File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(err) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {err}", path.display()));
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::File::open(dir).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

/// A cached image is complete when it exists, has the source ROM's exact length, keeps the
/// source's ARM9/ARM7 binaries byte-identical, and its full SHA-256 matches the sidecar written
/// with it.
fn cache_is_complete(path: &Path, source: &Path, source_len: u64) -> bool {
    let exists = std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == source_len);
    if !exists || !cache_code_matches(source, path, source_len) {
        return false;
    }
    let Ok(sidecar) = std::fs::read_to_string(cache_sidecar(path)) else {
        return false;
    };
    let expected = sidecar.trim();
    if expected.len() != 64 {
        return false;
    }
    source_sha256(path).is_ok_and(|actual| actual == expected)
}

/// The `(offset, size)` a header describes for one executable region, if nonzero.
fn header_span(header: &[u8], offset_at: usize, size_at: usize) -> Option<(u64, u64)> {
    let offset = u32::from_le_bytes(header.get(offset_at..offset_at + 4)?.try_into().ok()?);
    let size = u32::from_le_bytes(header.get(size_at..size_at + 4)?.try_into().ok()?);
    (size > 0).then_some((u64::from(offset), u64::from(size)))
}

/// Whether the cached image keeps the source's ARM9 and ARM7 binaries intact.
fn cache_code_matches(source: &Path, cache: &Path, source_len: u64) -> bool {
    if source_len < 0x40 {
        return true;
    }
    let Ok(mut source_file) = std::fs::File::open(source) else {
        return false;
    };
    let Ok(mut cache_file) = std::fs::File::open(cache) else {
        return false;
    };
    let mut source_header = [0u8; 0x40];
    let mut cache_header = [0u8; 0x40];
    if source_file.read_exact(&mut source_header).is_err()
        || source_file
            .seek(SeekFrom::Start(0))
            .ok()
            .and_then(|_| cache_file.read_exact(&mut cache_header).ok())
            .is_none()
    {
        return false;
    }
    for (offset_at, size_at) in [(0x20usize, 0x2Cusize), (0x30, 0x3C)] {
        let Some((offset, size)) = header_span(&source_header, offset_at, size_at) else {
            continue;
        };
        if offset.checked_add(size).is_none_or(|end| end > source_len) {
            continue;
        }
        let Ok(len) = usize::try_from(size) else {
            return false;
        };
        let mut source_bytes = vec![0u8; len];
        let mut cache_bytes = vec![0u8; len];
        let read_source = source_file
            .seek(SeekFrom::Start(offset))
            .and_then(|_| source_file.read_exact(&mut source_bytes));
        let read_cache = cache_file
            .seek(SeekFrom::Start(offset))
            .and_then(|_| cache_file.read_exact(&mut cache_bytes));
        if read_source.is_err() || read_cache.is_err() || source_bytes != cache_bytes {
            return false;
        }
    }
    true
}

/// One header-described executable region: `(offset, size)` words in the NDS header.
fn code_region(bytes: &[u8], offset_at: usize, size_at: usize) -> Option<(usize, usize)> {
    let offset = u32::from_le_bytes(bytes.get(offset_at..offset_at + 4)?.try_into().ok()?) as usize;
    let size = u32::from_le_bytes(bytes.get(size_at..size_at + 4)?.try_into().ok()?) as usize;
    if size == 0 {
        return None;
    }
    let end = offset.checked_add(size)?;
    (end <= bytes.len()).then_some((offset, end))
}

/// A ghost patch only changes the zone event archive and its FAT entry; the ARM9/ARM7 binaries
/// named by the header must stay byte-identical or the ROM will not boot.
fn verify_code_regions(source: &[u8], patched: &[u8]) -> Result<(), String> {
    for (name, offset_at, size_at) in [("ARM9", 0x20usize, 0x2Cusize), ("ARM7", 0x30, 0x3C)] {
        if let Some((start, end)) = code_region(source, offset_at, size_at)
            && source[start..end] != patched[start..end]
        {
            return Err(format!(
                "the ROM patch overwrote the {name} binary at 0x{start:X}..0x{end:X}"
            ));
        }
    }
    Ok(())
}

/// Build or reuse the patched image for `source` in `cache_dir` using `patch` to produce the
/// patched bytes. Returns the path of the complete cached image.
pub fn ensure_cached(
    source: &Path,
    cache_dir: &Path,
    version: u32,
    mut patch: impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    let source_len = std::fs::metadata(source)
        .map_err(|err| format!("cannot read {}: {err}", source.display()))?
        .len();
    let hash = source_sha256(source)?;
    let path = cache_dir.join(cache_file_name(&hash, version));
    if cache_is_complete(&path, source, source_len) {
        return Ok(path);
    }
    let bytes = std::fs::read(source).map_err(|err| format!("cannot read {}: {err}", source.display()))?;
    let patched = patch(&bytes)?;
    if patched.len() != bytes.len() {
        return Err(format!(
            "the patched ROM is {} bytes, the source is {} bytes",
            patched.len(),
            bytes.len()
        ));
    }
    verify_code_regions(&bytes, &patched)?;
    std::fs::create_dir_all(cache_dir)
        .map_err(|err| format!("cannot create {}: {err}", cache_dir.display()))?;
    write_atomic_unique(&path, &patched)?;
    let sidecar = cache_sidecar(&path);
    write_atomic_unique(&sidecar, format!("{}\n", sha256_hex(&patched)).as_bytes())?;
    Ok(path)
}

/// Build or reuse the ghost-patched ROM image for `source` in the user's cache directory.
pub fn ensure_patched_rom(source: &Path) -> Result<PathBuf, String> {
    let cache_dir = crate::launcher::config::rom_cache_dir();
    ensure_cached(source, &cache_dir, PATCH_FORMAT_VERSION, |rom| {
        ryu_core::world::rom::patch_rom(rom).map(|patched| patched.image)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;

    #[test]
    fn the_cache_name_is_hash_dash_version_nds() {
        assert_eq!(
            cache_file_name(
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                1
            ),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad-1.nds"
        );
    }

    #[test]
    fn the_source_hash_is_lowercase_sha256() {
        let dir = TempDir::new("romcache-hash");
        let source = dir.file("source.nds");
        std::fs::write(&source, b"abc").expect("write");
        assert_eq!(
            source_sha256(&source).expect("hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_complete_cached_image_is_reused_and_a_truncated_one_rebuilt() {
        let dir = TempDir::new("romcache-reuse");
        let source = dir.file("source.nds");
        let original = b"source-rom-bytes".to_vec();
        std::fs::write(&source, &original).expect("write");
        let cache_dir = dir.file("cache/ryubound/rom");
        let calls = std::cell::Cell::new(0u32);
        let mut patch = |bytes: &[u8]| -> Result<Vec<u8>, String> {
            calls.set(calls.get() + 1);
            let mut out = bytes.to_vec();
            out[0] = b'P';
            Ok(out)
        };

        let first = ensure_cached(&source, &cache_dir, 1, &mut patch).expect("first build");
        assert_eq!(calls.get(), 1);
        assert_eq!(
            first.file_name().and_then(|n| n.to_str()),
            Some(format!("{}-1.nds", source_sha256(&source).expect("hash")).as_str())
        );
        assert_eq!(std::fs::read(&first).expect("read"), b"Pource-rom-bytes");
        assert_eq!(std::fs::read(&source).expect("source"), original, "source never written");
        let tmp = PathBuf::from(format!("{}.tmp", first.display()));
        assert!(!tmp.exists(), "the temporary file is renamed away");

        let second = ensure_cached(&source, &cache_dir, 1, &mut patch).expect("reuse");
        assert_eq!(second, first);
        assert_eq!(calls.get(), 1, "a complete cache is not patched again");

        // A truncated cache image is incomplete and is rebuilt.
        std::fs::write(&first, b"trunc").expect("truncate");
        let third = ensure_cached(&source, &cache_dir, 1, &mut patch).expect("rebuild");
        assert_eq!(third, first);
        assert_eq!(calls.get(), 2);
        assert_eq!(std::fs::read(&third).expect("read"), b"Pource-rom-bytes");

        // Another format version is another cache entry.
        let other_version = ensure_cached(&source, &cache_dir, 2, &mut patch).expect("v2");
        assert_ne!(other_version, first);
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn a_patch_that_overwrites_the_arm9_or_arm7_binary_is_refused() {
        let dir = TempDir::new("romcache-arm9");
        let source = dir.file("source.nds");
        let mut rom = vec![0u8; 0x200];
        rom[0x20..0x24].copy_from_slice(&0x80u32.to_le_bytes()); // ARM9ROMOffset
        rom[0x2C..0x30].copy_from_slice(&0x20u32.to_le_bytes()); // ARM9Size
        rom[0x30..0x34].copy_from_slice(&0x100u32.to_le_bytes()); // ARM7ROMOffset
        rom[0x3C..0x40].copy_from_slice(&0x10u32.to_le_bytes()); // ARM7Size
        rom[0x80..0xA0].fill(0xAA);
        rom[0x100..0x110].fill(0xBB);
        std::fs::write(&source, &rom).expect("write");
        let cache_dir = dir.file("cache");
        let err = ensure_cached(&source, &cache_dir, 1, |bytes| {
            let mut out = bytes.to_vec();
            out[0x88] ^= 0x01; // the relocated patch overwrote ARM9 code
            Ok(out)
        })
        .expect_err("overwritten ARM9 refused");
        assert!(err.contains("ARM9"), "{err}");
        assert!(std::fs::read_dir(&cache_dir).map(|d| d.count() == 0).unwrap_or(true));
        let err = ensure_cached(&source, &cache_dir, 1, |bytes| {
            let mut out = bytes.to_vec();
            out[0x104] ^= 0x01; // ARM7 code
            Ok(out)
        })
        .expect_err("overwritten ARM7 refused");
        assert!(err.contains("ARM7"), "{err}");
        // A patch that leaves both binaries alone is accepted.
        let ok = ensure_cached(&source, &cache_dir, 1, |bytes| Ok(bytes.to_vec()));
        assert!(ok.is_ok(), "{ok:?}");
    }

    #[test]
    fn a_cached_image_that_does_not_match_the_source_code_is_not_reused() {
        let dir = TempDir::new("romcache-cachecode");
        let source = dir.file("source.nds");
        let mut rom = vec![0u8; 0x200];
        rom[0x20..0x24].copy_from_slice(&0x80u32.to_le_bytes());
        rom[0x2C..0x30].copy_from_slice(&0x20u32.to_le_bytes());
        rom[0x80..0xA0].fill(0xAA);
        std::fs::write(&source, &rom).expect("write");
        let cache_dir = dir.file("cache");
        let calls = std::cell::Cell::new(0u32);
        let mut patch = |bytes: &[u8]| -> Result<Vec<u8>, String> {
            calls.set(calls.get() + 1);
            Ok(bytes.to_vec())
        };
        let path = ensure_cached(&source, &cache_dir, 1, &mut patch).expect("build");
        assert_eq!(calls.get(), 1);
        // Corrupt the cached copy's ARM9 bytes but keep its length: it must not be reused.
        let mut cached = std::fs::read(&path).expect("read cache");
        cached[0x88] ^= 0x01;
        std::fs::write(&path, &cached).expect("corrupt cache");
        let again = ensure_cached(&source, &cache_dir, 1, &mut patch).expect("rebuild");
        assert_eq!(again, path);
        assert_eq!(calls.get(), 2, "the damaged cache is rebuilt");
        assert_eq!(
            std::fs::read(&again).expect("read"),
            rom,
            "the rebuilt cache matches the source code again"
        );
    }

    #[test]
    fn an_old_version_cache_file_is_ignored_and_rebuilt() {
        let dir = TempDir::new("romcache-oldversion");
        let source = dir.file("source.nds");
        let body = b"source-rom-bytes".to_vec();
        std::fs::write(&source, &body).expect("write");
        let cache_dir = dir.file("cache");
        std::fs::create_dir_all(&cache_dir).expect("cache dir");
        let hash = source_sha256(&source).expect("hash");
        let previous = PATCH_FORMAT_VERSION - 1;
        let old_path = cache_dir.join(cache_file_name(&hash, previous));
        std::fs::write(&old_path, &body).expect("old cache");
        let calls = std::cell::Cell::new(0u32);
        let mut patch = |bytes: &[u8]| -> Result<Vec<u8>, String> {
            calls.set(calls.get() + 1);
            let mut out = bytes.to_vec();
            out[0] = b'N';
            Ok(out)
        };
        let path = ensure_cached(&source, &cache_dir, PATCH_FORMAT_VERSION, &mut patch)
            .expect("rebuild");
        assert_eq!(calls.get(), 1, "the old-version cache must not be reused");
        assert_ne!(path, old_path, "the new cache has its own versioned name");
        assert!(path.ends_with(cache_file_name(&hash, PATCH_FORMAT_VERSION)));
        assert_eq!(std::fs::read(&path).expect("new cache"), b"Nource-rom-bytes");
    }

    #[test]
    fn a_failed_patch_leaves_no_cache_file_and_keeps_the_source() {
        let dir = TempDir::new("romcache-fail");
        let source = dir.file("source.nds");
        let original = b"source-rom-bytes".to_vec();
        std::fs::write(&source, &original).expect("write");
        let cache_dir = dir.file("cache");
        let err = ensure_cached(&source, &cache_dir, 1, |_| Err("no padding".into()))
            .expect_err("patch fails");
        assert!(err.contains("no padding"), "{err}");
        let entries: Vec<_> = std::fs::read_dir(&cache_dir)
            .map(|dir| dir.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(entries.is_empty(), "no cache file or tmp left: {entries:?}");
        assert_eq!(std::fs::read(&source).expect("source"), original);
    }

    #[test]
    fn a_cache_without_its_sha256_sidecar_is_rebuilt() {
        let dir = TempDir::new("cache-sidecar");
        let source = dir.file("source.nds");
        std::fs::write(&source, b"source-rom-bytes").unwrap();
        let cache = dir.file("cache");
        let calls = std::cell::Cell::new(0u32);
        let mut patch = |bytes: &[u8]| -> Result<Vec<u8>, String> {
            calls.set(calls.get() + 1);
            Ok(bytes.to_vec())
        };
        let path = ensure_cached(&source, &cache, 3, &mut patch).unwrap();
        assert!(cache_sidecar(&path).is_file(), "sidecar written after the image");
        std::fs::write(cache_sidecar(&path), b"stale").unwrap();
        ensure_cached(&source, &cache, 3, &mut patch).unwrap();
        assert_eq!(calls.get(), 2, "mismatched sidecar forces a rebuild");
        assert_eq!(
            std::fs::read_to_string(cache_sidecar(&path)).unwrap().trim(),
            sha256_hex(&std::fs::read(&path).unwrap())
        );
    }

    #[test]
    fn concurrent_builds_use_unique_temp_names_and_leave_no_temp_files() {
        let dir = TempDir::new("cache-concurrent");
        let source = dir.file("source.nds");
        std::fs::write(&source, b"source-rom-bytes").unwrap();
        let cache = dir.file("cache");
        let source_a = source.clone();
        let cache_a = cache.clone();
        let source_b = source;
        let cache_b = cache.clone();
        let a = std::thread::spawn(move || {
            ensure_cached(&source_a, &cache_a, 3, |bytes| Ok(bytes.to_vec()))
        });
        let b = std::thread::spawn(move || {
            ensure_cached(&source_b, &cache_b, 3, |bytes| Ok(bytes.to_vec()))
        });
        let pa = a.join().unwrap().expect("thread a");
        let pb = b.join().unwrap().expect("thread b");
        assert_eq!(pa, pb);
        assert!(cache_sidecar(&pa).is_file());
        for entry in std::fs::read_dir(&cache).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".tmp."), "temp file left behind: {name}");
        }
    }

    #[test]
    fn verifier_rebuild_same_size_cache_with_altered_payload() {
        let dir = TempDir::new("cache-payload");
        let source = dir.file("source.nds");
        let cache = dir.file("cache");
        std::fs::write(&source, [0u8; 512]).unwrap();
        let patch = |src: &[u8]| {
            let mut out = src.to_vec();
            out[400] = 7;
            Ok(out)
        };
        let path = ensure_cached(&source, &cache, 3, patch).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[400] = 8;
        std::fs::write(&path, bytes).unwrap();
        ensure_cached(&source, &cache, 3, patch).unwrap();
        assert_eq!(std::fs::read(path).unwrap()[400], 7);
    }
}
