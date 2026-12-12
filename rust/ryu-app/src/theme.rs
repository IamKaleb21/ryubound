//! The launcher's look as values: the palette (the icon's own colours), the column
//! it is laid out in, and the small decisions about what the window shows when.
//! Pure, so the window and its tests agree on them.

use std::time::Duration;

use eframe::egui::Color32;

/// The window background, top to bottom: the icon's own gradient ends.
pub const BG_TOP: Color32 = Color32::from_rgb(0x1b, 0x2a, 0x3a);
pub const BG_BOTTOM: Color32 = Color32::from_rgb(0x0d, 0x14, 0x1c);

/// The setup panel that sits on the gradient.
pub const SURFACE: Color32 = Color32::from_rgb(0x16, 0x22, 0x30);
/// Buttons at rest, and the disabled primary action.
pub const SURFACE_RAISED: Color32 = Color32::from_rgb(0x1e, 0x2d, 0x3d);
/// Buttons under the pointer.
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(0x26, 0x38, 0x4b);
pub const BORDER: Color32 = Color32::from_rgb(0x2a, 0x3b, 0x4e);

pub const TEXT: Color32 = Color32::from_rgb(0xe7, 0xef, 0xf7);
/// Field labels and explanations.
pub const MUTED: Color32 = Color32::from_rgb(0x9d, 0xb0, 0xc2);
/// The quietest line: where the form is remembered.
pub const FAINT: Color32 = Color32::from_rgb(0x77, 0x8a, 0x9d);

/// The one accent: primary action, selection, the room address.
pub const ACCENT: Color32 = Color32::from_rgb(0x5c, 0xc8, 0xff);
/// Text on the accent.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x08, 0x14, 0x1d);
/// The ROM is the right game.
pub const READY: Color32 = Color32::from_rgb(0x3d, 0xdc, 0x97);
/// Anything the player has to fix.
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0x92, 0x82);

/// The widest the content column gets, so a full-screen window still reads as one page.
pub const COLUMN: f32 = 440.0;
/// Space kept between that column and the window edge.
pub const MARGIN: f32 = 22.0;

/// The content width for a window this wide: centred, never wider than [`COLUMN`].
pub fn column_width(available: f32) -> f32 {
    (available - 2.0 * MARGIN).clamp(0.0, COLUMN)
}

/// What still stands between the player and Play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// Nothing: Play is on.
    Nothing,
    /// A file dialog is open.
    Dialog,
    /// The emulator core was not found.
    Core,
    /// No ROM chosen yet.
    Rom,
    /// A ROM is chosen, but it is another game (the row says why).
    WrongRom,
    /// The name is blank.
    Name,
}

impl Waiting {
    /// The line under Play that says why it is off.
    pub fn hint(self) -> Option<&'static str> {
        match self {
            Waiting::Nothing => None,
            Waiting::Dialog => Some("Choosing a file…"),
            Waiting::Core => Some("The game core was not found; the reason is above."),
            Waiting::Rom => Some("Choose the Boundless Black 2 ROM to start."),
            Waiting::WrongRom => None,
            Waiting::Name => Some("Type your name to start."),
        }
    }
}

/// Why Play is off, in the order the player has to fix it.
pub fn waiting(
    core_ok: bool,
    rom: Option<&Result<(), String>>,
    name: &str,
    picking: bool,
) -> Waiting {
    if picking {
        Waiting::Dialog
    } else if !core_ok {
        Waiting::Core
    } else if rom.is_none() {
        Waiting::Rom
    } else if !matches!(rom, Some(Ok(()))) {
        Waiting::WrongRom
    } else if name.trim().is_empty() {
        Waiting::Name
    } else {
        Waiting::Nothing
    }
}

/// How long the copy button says "Copied".
pub const COPIED_FOR: Duration = Duration::from_millis(1400);

/// The copy button's label, `age` after the last copy.
pub fn copy_label(age: Option<Duration>) -> &'static str {
    match age {
        Some(age) if age < COPIED_FOR => "Copied",
        _ => "Copy",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_column_is_centred_and_never_too_wide() {
        assert_eq!(column_width(800.0), COLUMN);
        assert_eq!(column_width(520.0), COLUMN);
        assert_eq!(column_width(400.0), 400.0 - 2.0 * MARGIN);
        assert_eq!(column_width(10.0), 0.0);
    }

    #[test]
    fn play_waits_for_the_dialog_first() {
        let rom = Ok(());
        assert_eq!(waiting(true, Some(&rom), "Ash", true), Waiting::Dialog);
    }

    #[test]
    fn play_waits_for_the_core_then_the_rom_then_the_name() {
        let rom = Ok(());
        assert_eq!(waiting(false, Some(&rom), "Ash", false), Waiting::Core);
        assert_eq!(waiting(true, None, "Ash", false), Waiting::Rom);
        let other = Err("This is not Boundless Black 2 (game code IREO).".to_string());
        assert_eq!(waiting(true, Some(&other), "Ash", false), Waiting::WrongRom);
        assert_eq!(waiting(true, Some(&rom), "   ", false), Waiting::Name);
        assert_eq!(waiting(true, Some(&rom), "Ash", false), Waiting::Nothing);
    }

    /// The row already says which game the ROM is, so nothing is repeated under Play.
    #[test]
    fn a_wrong_rom_needs_no_second_explanation() {
        assert_eq!(Waiting::WrongRom.hint(), None);
    }

    #[test]
    fn nothing_to_wait_for_shows_no_hint() {
        assert_eq!(Waiting::Nothing.hint(), None);
        assert!(Waiting::Rom.hint().is_some_and(|hint| hint.contains("ROM")));
        assert!(
            Waiting::Name
                .hint()
                .is_some_and(|hint| hint.contains("name"))
        );
        assert!(
            Waiting::Dialog
                .hint()
                .is_some_and(|hint| hint.contains("Choosing"))
        );
    }

    #[test]
    fn the_copy_button_says_copied_then_goes_back() {
        assert_eq!(copy_label(None), "Copy");
        assert_eq!(copy_label(Some(Duration::from_millis(0))), "Copied");
        assert_eq!(copy_label(Some(COPIED_FOR - Duration::from_millis(1))), "Copied");
        assert_eq!(copy_label(Some(COPIED_FOR)), "Copy");
        assert_eq!(copy_label(Some(Duration::from_secs(30))), "Copy");
    }
}
