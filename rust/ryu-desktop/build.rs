//! Build script: Tauri's context plus the Windows link and icon setup.
//!
//! On Windows SDL3 is linked dynamically against the official devel package: the CI workflow
//! downloads `SDL3-devel-<ver>-VC.zip` and sets `SDL3_LIB_DIR` to the folder holding `SDL3.lib`
//! (and `SDL3.dll`). Tauri's Windows resource needs an `.ico`, and the repository keeps only PNG
//! icons, so a one-entry PNG-compressed ICO is generated into `OUT_DIR` for Windows targets.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=SDL3_LIB_DIR");
    if let Some(dir) = std::env::var_os("SDL3_LIB_DIR") {
        println!("cargo:rustc-link-search=native={}", PathBuf::from(dir).display());
    }

    let mut attributes = tauri_build::Attributes::new();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && let Some(icon) = windows_icon()
    {
        attributes = attributes
            .windows_attributes(tauri_build::WindowsAttributes::new().window_icon_path(icon));
    }
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}

/// Wrap the repository's 32x32 PNG in a one-entry `.ico` under `OUT_DIR` for `tauri-build`.
fn windows_icon() -> Option<PathBuf> {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    let png_path = manifest.join("icons").join("32x32.png");
    println!("cargo:rerun-if-changed={}", png_path.display());
    let png = std::fs::read(&png_path).ok()?;
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR")?);
    let ico_path = out_dir.join("icon.ico");
    let mut ico = Vec::with_capacity(22 + png.len());
    ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]); // ICONDIR: reserved 0, type 1 (icon), count 1
    ico.extend_from_slice(&[32, 32, 0, 0, 1, 0, 32, 0]); // 32x32, 0 colours, planes 1, bpp 32
    ico.extend_from_slice(&u32::try_from(png.len()).ok()?.to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(&png);
    std::fs::write(&ico_path, ico).ok()?;
    Some(ico_path)
}
