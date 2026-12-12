//! Gamepad → DS joypad mapping, ported from souldew's defaults
//! (`web/lib/controls.mjs`, `PAD_PRESETS` / `PAD_HOTKEY_DEFAULTS` / `pickPad`).
//!
//! SDL reports the *position* of each face button (South, East, West, North)
//! whatever the pad prints on it, so DS `A` always sits on the right button:
//! `A ← East`, `B ← South`, `X ← North`, `Y ← West`. That is souldew's default
//! `nintendo` preset — "where the buttons sit on a Game Boy Advance / DS: A
//! right, B bottom, X top, Y left" — and it gives a Switch or an Xbox pad the
//! same fingers.
//!
//! Pure functions only: the mapping is unit-tested without opening a device.

use sdl3::gamepad::{Axis, Button};

use crate::input::libretro_id;

/// Half of the stick's travel, in SDL's `i16` axis units: souldew turns the
/// stick into a d-pad direction at `lx < -0.5` / `lx > 0.5`
/// (`nativeplayer.mjs`, `startPads`), i.e. a deadzone of exactly half.
pub const STICK_DEADZONE: i16 = 0x4000;

/// How far a trigger has to travel to count as pressed: a quarter of the
/// range. The browser reports a trigger as `pressed` on its own, very small
/// threshold; a quarter keeps a resting finger from pausing the game.
pub const TRIGGER_THRESHOLD: i16 = 0x2000;

/// What a pad button asks the frontend to do beyond the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotkey {
    /// Stop stepping frames; the window keeps answering and audio goes silent.
    Pause,
    /// Step the fast-forward speed: 1× → 2× → 3× → 4× → 1×.
    Turbo,
}

/// libretro joypad id for a pad button, by position, or `None` when the button
/// is not one the DS has.
#[must_use]
pub fn joypad_id(button: Button) -> Option<u32> {
    let id = match button {
        // souldew's `nintendo` preset: A BUTTON_2 (right), B BUTTON_1 (bottom),
        // X BUTTON_4 (top), Y BUTTON_3 (left).
        Button::East => libretro_id::A,
        Button::South => libretro_id::B,
        Button::North => libretro_id::X,
        Button::West => libretro_id::Y,
        Button::LeftShoulder => libretro_id::L,
        Button::RightShoulder => libretro_id::R,
        Button::Back => libretro_id::SELECT,
        Button::Start => libretro_id::START,
        Button::DPadUp => libretro_id::UP,
        Button::DPadDown => libretro_id::DOWN,
        Button::DPadLeft => libretro_id::LEFT,
        Button::DPadRight => libretro_id::RIGHT,
        _ => return None,
    };
    Some(id)
}

/// The hotkey a pad button carries: `Guide` (Home) always pauses — souldew's
/// `padActions` adds `{ [HOME]: 'pause' }` on top of the player's hotkeys, "so
/// the game can always be stopped".
#[must_use]
pub fn button_hotkey(button: Button) -> Option<Hotkey> {
    (button == Button::Guide).then_some(Hotkey::Pause)
}

/// The hotkey a trigger carries, when it is pulled past [`TRIGGER_THRESHOLD`].
///
/// souldew's `PAD_HOTKEY_DEFAULTS` puts `turbo` on `RIGHT_BOTTOM_SHOULDER`
/// (ZR / RT) and `pause` on `LEFT_BOTTOM_SHOULDER` (ZL / LT); SDL exposes
/// those two as `TriggerRight` / `TriggerLeft` axes instead of buttons.
#[must_use]
pub fn axis_hotkey(axis: Axis, value: i16) -> Option<Hotkey> {
    if value < TRIGGER_THRESHOLD {
        return None;
    }
    match axis {
        Axis::TriggerRight => Some(Hotkey::Turbo),
        Axis::TriggerLeft => Some(Hotkey::Pause),
        _ => None,
    }
}

/// The d-pad bits the left stick asks for. Both axes are read separately, as
/// souldew does, so a diagonal holds two directions.
#[must_use]
pub fn stick_mask(left_x: i16, left_y: i16) -> u16 {
    let mut mask = 0u16;
    if left_x <= -STICK_DEADZONE {
        mask |= 1 << libretro_id::LEFT;
    }
    if left_x >= STICK_DEADZONE {
        mask |= 1 << libretro_id::RIGHT;
    }
    if left_y <= -STICK_DEADZONE {
        mask |= 1 << libretro_id::UP;
    }
    if left_y >= STICK_DEADZONE {
        mask |= 1 << libretro_id::DOWN;
    }
    mask
}

/// The turbo step after one press: souldew's `turbo` action takes "the next
/// step up, after the highest back to 1×" (`play.mjs`, over speeds 1..4).
#[must_use]
pub fn turbo_after_step(current: u8) -> u8 {
    match current {
        2 => 3,
        3 => 4,
        4 | 0 => 1,
        _ => 2,
    }
}

/// Which make a pad is, from its USB vendor and its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadFamily {
    Generic,
    PlayStation,
    Xbox,
    Nintendo,
}

/// souldew's `padFamily`: vendor ids first (exact), then names.
#[must_use]
pub fn family(name: &str, vendor: Option<u16>) -> PadFamily {
    if vendor == Some(0x054c) {
        return PadFamily::PlayStation;
    }
    if vendor == Some(0x045e) {
        return PadFamily::Xbox;
    }
    if vendor == Some(0x057e) {
        return PadFamily::Nintendo;
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("xbox") || lower.contains("xinput") {
        return PadFamily::Xbox;
    }
    if lower.starts_with("wireless controller")
        || ["dualsense", "dualshock", "playstation"]
            .iter()
            .any(|word| lower.contains(word))
    {
        return PadFamily::PlayStation;
    }
    if ["pro controller", "joy-con", "nintendo", "switch"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return PadFamily::Nintendo;
    }
    PadFamily::Generic
}

/// Words in a device's name that say it is no controller (souldew's
/// `NOT_A_PAD`: the player's "DGM20 USB Microphone" came up as a gamepad in
/// the browser and took the game over). Matched per word, so "Microphone"
/// matches "mic" only as a whole word.
fn not_a_pad(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("stream deck") {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .any(|word| {
            matches!(
                word,
                "mic"
                    | "mics"
                    | "microphone"
                    | "microphones"
                    | "headset"
                    | "headsets"
                    | "headphone"
                    | "headphones"
                    | "earphone"
                    | "earphones"
                    | "earbud"
                    | "earbuds"
                    | "speaker"
                    | "speakers"
                    | "audio"
                    | "sound"
                    | "webcam"
                    | "camera"
                    | "keyboard"
                    | "mouse"
                    | "dac"
                    | "yeti"
                    | "quadcast"
            )
        })
}

/// One connected device, as much as choosing between them needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate<'a> {
    pub name: &'a str,
    pub vendor: Option<u16>,
    /// SDL knows the device's layout (it has a controller mapping).
    pub standard: bool,
    pub buttons: usize,
    pub axes: usize,
}

/// How much a device looks like a game controller: -1 = not one (a microphone,
/// headset, or anything with fewer than four buttons and no known layout),
/// else higher = more likely. souldew's `padScore`.
#[must_use]
pub fn score(pad: &Candidate<'_>) -> i32 {
    if !pad.standard && (pad.buttons < 4 || not_a_pad(pad.name)) {
        return -1;
    }
    let mut score = 0;
    if pad.standard {
        score += 8;
    }
    if family(pad.name, pad.vendor) != PadFamily::Generic {
        score += 4;
    }
    if pad.buttons >= 10 {
        score += 2;
    }
    if pad.axes >= 2 {
        score += 1;
    }
    score
}

/// The device that plays: the most controller-like one, the lowest index among
/// equals (so the first suitable pad), or `None` when nothing looks like one.
#[must_use]
pub fn pick(pads: &[Candidate<'_>]) -> Option<usize> {
    let mut best: Option<(usize, i32)> = None;
    for (index, pad) in pads.iter().enumerate() {
        let score = score(pad);
        best = match best {
            Some((_, best_score)) if score <= best_score => best,
            _ => Some((index, score)),
        };
    }
    best.filter(|(_, score)| *score >= 0)
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_buttons_follow_the_position_not_the_printed_letter() {
        // souldew's nintendo preset: A right, B bottom, X top, Y left.
        assert_eq!(joypad_id(Button::East), Some(libretro_id::A));
        assert_eq!(joypad_id(Button::South), Some(libretro_id::B));
        assert_eq!(joypad_id(Button::North), Some(libretro_id::X));
        assert_eq!(joypad_id(Button::West), Some(libretro_id::Y));
    }

    #[test]
    fn shoulders_start_select_and_dpad_map_to_their_ds_buttons() {
        assert_eq!(joypad_id(Button::LeftShoulder), Some(libretro_id::L));
        assert_eq!(joypad_id(Button::RightShoulder), Some(libretro_id::R));
        assert_eq!(joypad_id(Button::Start), Some(libretro_id::START));
        assert_eq!(joypad_id(Button::Back), Some(libretro_id::SELECT));
        assert_eq!(joypad_id(Button::DPadUp), Some(libretro_id::UP));
        assert_eq!(joypad_id(Button::DPadDown), Some(libretro_id::DOWN));
        assert_eq!(joypad_id(Button::DPadLeft), Some(libretro_id::LEFT));
        assert_eq!(joypad_id(Button::DPadRight), Some(libretro_id::RIGHT));
    }

    #[test]
    fn buttons_the_ds_does_not_have_are_not_joypad_buttons() {
        for button in [
            Button::Guide,
            Button::LeftStick,
            Button::RightStick,
            Button::Touchpad,
            Button::Misc1,
            Button::LeftPaddle1,
        ] {
            assert_eq!(joypad_id(button), None, "{button:?}");
        }
    }

    #[test]
    fn guide_pauses_and_the_shoulders_do_not() {
        assert_eq!(button_hotkey(Button::Guide), Some(Hotkey::Pause));
        assert_eq!(button_hotkey(Button::LeftShoulder), None);
        assert_eq!(button_hotkey(Button::RightShoulder), None);
        assert_eq!(button_hotkey(Button::East), None);
    }

    #[test]
    fn triggers_carry_turbo_and_pause_past_their_threshold() {
        // RT / ZR steps the turbo, LT / ZL pauses (PAD_HOTKEY_DEFAULTS).
        assert_eq!(
            axis_hotkey(Axis::TriggerRight, TRIGGER_THRESHOLD),
            Some(Hotkey::Turbo)
        );
        assert_eq!(
            axis_hotkey(Axis::TriggerLeft, i16::MAX),
            Some(Hotkey::Pause)
        );
        assert_eq!(
            axis_hotkey(Axis::TriggerRight, TRIGGER_THRESHOLD - 1),
            None,
            "a resting finger"
        );
        assert_eq!(axis_hotkey(Axis::TriggerRight, 0), None);
        assert_eq!(axis_hotkey(Axis::LeftX, i16::MAX), None, "a stick axis");
    }

    #[test]
    fn the_left_stick_drives_the_dpad_past_half_travel() {
        assert_eq!(stick_mask(0, 0), 0, "centred");
        assert_eq!(stick_mask(-20000, 0), 1 << libretro_id::LEFT);
        assert_eq!(stick_mask(20000, 0), 1 << libretro_id::RIGHT);
        assert_eq!(stick_mask(0, -20000), 1 << libretro_id::UP);
        assert_eq!(stick_mask(0, 20000), 1 << libretro_id::DOWN);
        assert_eq!(stick_mask(16383, 0), 0, "inside the deadzone");
        assert_eq!(stick_mask(-16383, 0), 0, "inside the deadzone");
        assert_eq!(stick_mask(STICK_DEADZONE, 0), 1 << libretro_id::RIGHT);
        assert_eq!(stick_mask(-STICK_DEADZONE, 0), 1 << libretro_id::LEFT);
        assert_eq!(
            stick_mask(-20000, -20000),
            (1 << libretro_id::LEFT) | (1 << libretro_id::UP),
            "a diagonal holds both"
        );
    }

    #[test]
    fn turbo_steps_up_to_four_and_back_to_one() {
        assert_eq!(turbo_after_step(1), 2);
        assert_eq!(turbo_after_step(2), 3);
        assert_eq!(turbo_after_step(3), 4);
        assert_eq!(turbo_after_step(4), 1);
        assert_eq!(turbo_after_step(0), 1, "never below 1×");
    }

    fn candidate<'a>(name: &'a str, vendor: Option<u16>, standard: bool) -> Candidate<'a> {
        Candidate {
            name,
            vendor,
            standard,
            buttons: 11,
            axes: 4,
        }
    }

    #[test]
    fn family_comes_from_the_vendor_then_the_name() {
        assert_eq!(
            family("Wireless Controller", Some(0x054c)),
            PadFamily::PlayStation
        );
        assert_eq!(
            family("Xbox Wireless Controller", Some(0x045e)),
            PadFamily::Xbox
        );
        assert_eq!(family("Pro Controller", Some(0x057e)), PadFamily::Nintendo);
        assert_eq!(family("Xbox 360 Controller", None), PadFamily::Xbox);
        assert_eq!(family("DUALSHOCK 4", None), PadFamily::PlayStation);
        assert_eq!(
            family("Nintendo Switch Pro Controller", None),
            PadFamily::Nintendo
        );
        assert_eq!(family("Generic USB Joystick", None), PadFamily::Generic);
    }

    #[test]
    fn a_microphone_is_not_a_controller() {
        let mic = Candidate {
            name: "DGM20 USB Microphone",
            vendor: None,
            standard: false,
            buttons: 2,
            axes: 0,
        };
        assert_eq!(score(&mic), -1);
        assert_eq!(pick(&[mic]), None, "nothing suitable is picked");
    }

    #[test]
    fn a_known_layout_beats_the_name_and_a_plain_pad_still_counts() {
        let known_mic = Candidate {
            name: "USB Microphone",
            vendor: None,
            standard: true,
            buttons: 4,
            axes: 2,
        };
        assert!(score(&known_mic) >= 0, "a known layout is trusted");
        let plain = Candidate {
            name: "Generic USB Joystick",
            vendor: None,
            standard: false,
            buttons: 4,
            axes: 2,
        };
        assert_eq!(score(&plain), 1);
    }

    #[test]
    fn the_most_controller_like_pad_plays_and_ties_keep_the_first() {
        let mic = Candidate {
            name: "USB Audio Device",
            vendor: None,
            standard: false,
            buttons: 2,
            axes: 0,
        };
        let xbox = candidate("Xbox Wireless Controller", Some(0x045e), true);
        assert_eq!(pick(&[mic, xbox]), Some(1), "the real pad wins");
        let generic = Candidate {
            name: "Generic USB Joystick",
            vendor: None,
            standard: false,
            buttons: 4,
            axes: 2,
        };
        assert_eq!(pick(&[generic, xbox]), Some(1));
        assert_eq!(pick(&[xbox, xbox]), Some(0), "the first of equals");
        assert_eq!(pick(&[]), None);
    }
}
