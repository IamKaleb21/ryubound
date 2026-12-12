//! Battery save (`.sav`) handling: copy the file into the core's save memory at start and write it
//! back on exit, as RetroArch does with `.srm` files.

use std::path::Path;

use retro_rs::Emulator;
use retro_rs::libretro as ffi;

/// Copy `src` into the start of `dst`; returns how many bytes were copied.
pub fn fill_from(dst: &mut [u8], src: &[u8]) -> usize {
    let n = dst.len().min(src.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

/// The core's save memory, writable. retro-rs only hands out a shared slice, so ask the core.
fn save_ram_mut(emu: &mut Emulator) -> Option<&mut [u8]> {
    type GetData = unsafe extern "C" fn(u32) -> *mut std::ffi::c_void;
    type GetSize = unsafe extern "C" fn(u32) -> usize;
    let data = emu.get_symbol::<GetData>(b"retro_get_memory_data")?;
    let size = emu.get_symbol::<GetSize>(b"retro_get_memory_size")?;
    // SAFETY: both are libretro API functions of the loaded core, called with a valid memory id;
    // the core owns the buffer for its whole lifetime and reports its length through
    // `retro_get_memory_size`. The `&mut Emulator` borrow keeps the core alive and stops any other
    // access while the slice lives.
    unsafe {
        let ptr = data(ffi::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
        let len = size(ffi::RETRO_MEMORY_SAVE_RAM);
        (!ptr.is_null() && len > 0).then(|| std::slice::from_raw_parts_mut(ptr, len))
    }
}

/// Load a `.sav` into the core. A missing file is not an error: the game starts without a save.
pub fn load(emu: &mut Emulator, path: &Path) -> Result<usize, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
    };
    let dst = save_ram_mut(emu).ok_or("the core exposes no save memory")?;
    Ok(fill_from(dst, &bytes))
}

/// Write the core's save memory to `path`.
pub fn store(emu: &Emulator, path: &Path) -> Result<usize, String> {
    let data = emu.save_ram();
    if data.is_empty() {
        return Err("the core exposes no save memory".into());
    }
    std::fs::write(path, data).map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_a_shorter_file_and_keeps_the_rest() {
        let mut dst = [0xffu8; 6];
        assert_eq!(fill_from(&mut dst, &[1, 2, 3]), 3);
        assert_eq!(dst, [1, 2, 3, 0xff, 0xff, 0xff]);
    }

    #[test]
    fn truncates_a_longer_file() {
        let mut dst = [0u8; 2];
        assert_eq!(fill_from(&mut dst, &[7, 8, 9]), 2);
        assert_eq!(dst, [7, 8]);
    }
}
