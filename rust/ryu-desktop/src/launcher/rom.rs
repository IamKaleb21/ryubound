//! The ROM header check: only Boundless Black 2 (game code `IMWE`) is accepted.

use std::path::Path;

/// The game code of Boundless Black 2, at bytes `0x0C..0x10` of the ROM header.
pub const GAME_CODE: [u8; 4] = *b"IMWE";

/// The name shown to the player.
pub const NAME: &str = "Boundless Black 2";

/// Read the 4-byte game code at `0x0C`.
pub fn game_code(path: &Path) -> Result<[u8; 4], String> {
    use std::io::Read;

    let mut header = [0u8; 0x10];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|err| format!("Cannot read the ROM header: {err}"))?;
    let mut code = [0u8; 4];
    code.copy_from_slice(&header[0x0C..0x10]);
    Ok(code)
}

/// `Ok(())` when `path` is Boundless Black 2; otherwise the message shown in the window.
pub fn check(path: &Path) -> Result<(), String> {
    let code = game_code(path)?;
    if code == GAME_CODE {
        Ok(())
    } else {
        Err(format!(
            "This is not {NAME} (game code {}).",
            String::from_utf8_lossy(&code)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::scratch::TempDir;

    fn rom(tag: &str, code: &[u8; 4]) -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new(tag);
        let path = dir.file("game.nds");
        let mut header = [0u8; 0x10];
        header[0x0C..0x10].copy_from_slice(code);
        std::fs::write(&path, header).expect("write the ROM");
        (dir, path)
    }

    #[test]
    fn boundless_black_2_is_accepted() {
        let (_dir, path) = rom("rom-boundless", b"IMWE");
        assert_eq!(game_code(&path), Ok(*b"IMWE"));
        assert_eq!(check(&path), Ok(()));
    }

    #[test]
    fn another_game_is_refused_with_the_clear_message() {
        let (_dir, path) = rom("rom-other", b"IREO");
        let message = check(&path).expect_err("a retail ROM is refused");
        assert!(
            message.contains("This is not Boundless Black 2"),
            "unexpected message: {message}"
        );
        assert!(message.contains("IREO"), "the code is shown: {message}");
    }

    #[test]
    fn a_file_too_short_to_have_a_header_is_refused() {
        let dir = TempDir::new("rom-short");
        let path = dir.file("short.nds");
        std::fs::write(&path, [0u8; 4]).expect("write");
        let message = check(&path).expect_err("short file");
        assert!(message.contains("Cannot read the ROM header"), "{message}");
    }

    #[test]
    fn a_missing_file_is_refused() {
        let dir = TempDir::new("rom-missing");
        assert!(check(&dir.file("nope.nds")).is_err());
    }
}
