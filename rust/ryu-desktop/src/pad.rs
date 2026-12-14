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
//! The mapping rules are pure and unit-tested without opening a device. For
//! ryu-desktop's emulator thread, whose window owns SDL's event pump, the
//! adapter at the end polls `gilrs` instead and translates its button and axis
//! names for this mapping; the pad rules are the same either way.

use gilrs::{Axis as GilrsAxis, Button as GilrsButton, GamepadId, Gilrs, MappingSource};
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

/// The gilrs buttons this frontend asks about every frame (all the DS has, by position).
const BUTTONS: [GilrsButton; 12] = [
    GilrsButton::South,
    GilrsButton::East,
    GilrsButton::North,
    GilrsButton::West,
    GilrsButton::LeftTrigger,
    GilrsButton::RightTrigger,
    GilrsButton::Select,
    GilrsButton::Start,
    GilrsButton::DPadUp,
    GilrsButton::DPadDown,
    GilrsButton::DPadLeft,
    GilrsButton::DPadRight,
];

/// The SDL button at the same place on the pad as a gilrs one.
///
/// gilrs names buttons by position too (South is the bottom one, whatever the pad prints), and its
/// two shoulder buttons are SDL's shoulders; ZL/ZR arrive as triggers, below.
#[must_use]
pub fn sdl_button(button: GilrsButton) -> Option<Button> {
    let button = match button {
        GilrsButton::South => Button::South,
        GilrsButton::East => Button::East,
        GilrsButton::North => Button::North,
        GilrsButton::West => Button::West,
        GilrsButton::LeftTrigger => Button::LeftShoulder,
        GilrsButton::RightTrigger => Button::RightShoulder,
        GilrsButton::Select => Button::Back,
        GilrsButton::Start => Button::Start,
        GilrsButton::DPadUp => Button::DPadUp,
        GilrsButton::DPadDown => Button::DPadDown,
        GilrsButton::DPadLeft => Button::DPadLeft,
        GilrsButton::DPadRight => Button::DPadRight,
        _ => return None,
    };
    Some(button)
}

/// The DS joypad bit of a gilrs button, through the frontend's positional mapping.
#[must_use]
pub fn joypad_bit(button: GilrsButton) -> Option<u32> {
    sdl_button(button).and_then(joypad_id)
}

/// The d-pad bits of the left stick, past half travel ([`stick_mask`]).
#[must_use]
pub fn stick_bits(x: f32, y: f32) -> u16 {
    stick_mask(travel(x), travel(y))
}

/// A stick axis from gilrs' -1..1 to SDL's `i16` range.
fn travel(value: f32) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation)]
    let scaled = (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
    scaled
}

/// A trigger's pull as this module reads it: its travel, or full travel when the pad reports
/// the trigger as a button (some do) rather than an axis.
#[must_use]
pub fn trigger_travel(value: f32, pressed: bool) -> i16 {
    if pressed {
        return i16::MAX;
    }
    if !value.is_finite() {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation)]
    let scaled = (value.clamp(0.0, 1.0) * f32::from(i16::MAX)).round() as i16;
    scaled
}

/// The hotkey switches as one poll saw them, for the press edges.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Triggers {
    /// Home / Guide, which always pauses.
    pub guide: bool,
    /// ZL / LT past [`TRIGGER_THRESHOLD`].
    pub left: bool,
    /// ZR / RT past the threshold.
    pub right: bool,
}

/// The hotkeys pressed between two polls (a press, never a hold).
#[must_use]
pub fn hotkeys(prev: Triggers, now: Triggers) -> Vec<Hotkey> {
    let mut pressed = Vec::new();
    if now.guide && !prev.guide {
        pressed.extend(button_hotkey(Button::Guide));
    }
    if now.left && !prev.left {
        pressed.extend(axis_hotkey(
            Axis::TriggerLeft,
            trigger_travel(1.0, true),
        ));
    }
    if now.right && !prev.right {
        pressed.extend(axis_hotkey(
            Axis::TriggerRight,
            trigger_travel(1.0, true),
        ));
    }
    pressed
}

/// What one poll of the pad asks the loop to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Poll {
    /// The buttons and d-pad held, as a libretro joypad mask.
    pub mask: u16,
    /// The hotkeys switched since the last poll.
    pub hotkeys: Vec<Hotkey>,
}

/// The pad that plays, as gilrs sees it.
pub struct Gamepads {
    gilrs: Option<Gilrs>,
    current: Option<GamepadId>,
    name: Option<String>,
    triggers: Triggers,
}

impl Gamepads {
    /// Open gilrs, or report that gamepads are off and play on without them.
    #[must_use]
    pub fn open() -> Gamepads {
        let gilrs = match Gilrs::new() {
            Ok(gilrs) => {
                eprintln!(
                    "gamepads: gilrs ready, {} device(s) connected",
                    gilrs.gamepads().count()
                );
                Some(gilrs)
            }
            Err(err) => {
                eprintln!("gamepads disabled: {err}");
                None
            }
        };
        Gamepads {
            gilrs,
            current: None,
            name: None,
            triggers: Triggers::default(),
        }
    }

    /// The name of the pad that plays, for the page's status line.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Pump the pad events and read the state: the buttons, the stick, and the switch presses.
    pub fn poll(&mut self) -> Poll {
        let mut repick = self.current.is_none();
        {
            let Some(gilrs) = self.gilrs.as_mut() else {
                return Poll::default();
            };
            while let Some(event) = gilrs.next_event() {
                match event.event {
                    gilrs::EventType::Connected | gilrs::EventType::Disconnected => repick = true,
                    _ => {}
                }
            }
        }
        if repick {
            let choice = self.gilrs.as_ref().and_then(pick_device);
            let name = choice.as_ref().map(|(_, name)| name.clone());
            if name != self.name {
                match &name {
                    Some(name) => {
                        eprintln!("gamepad: {name} plays (by position; A on the right)");
                    }
                    None => {
                        eprintln!("gamepad: nothing that looks like a controller is connected");
                    }
                }
            }
            self.current = choice.as_ref().map(|(id, _)| *id);
            self.name = name;
            self.triggers = Triggers::default();
        }
        let Some(gilrs) = self.gilrs.as_ref() else {
            return Poll::default();
        };
        let Some(id) = self.current else {
            return Poll::default();
        };
        let Some(gamepad) = gilrs.connected_gamepad(id) else {
            self.current = None;
            self.name = None;
            self.triggers = Triggers::default();
            return Poll::default();
        };

        let mut mask = 0u16;
        for button in BUTTONS {
            if gamepad.is_pressed(button)
                && let Some(id) = joypad_bit(button)
            {
                mask |= 1 << id;
            }
        }
        mask |= stick_bits(
            gamepad.value(GilrsAxis::LeftStickX),
            gamepad.value(GilrsAxis::LeftStickY),
        );

        let triggers = Triggers {
            guide: gamepad.is_pressed(GilrsButton::Mode),
            left: axis_hotkey(
                Axis::TriggerLeft,
                trigger_travel(
                    gamepad.value(GilrsAxis::LeftZ),
                    gamepad.is_pressed(GilrsButton::LeftTrigger2),
                ),
            )
            .is_some(),
            right: axis_hotkey(
                Axis::TriggerRight,
                trigger_travel(
                    gamepad.value(GilrsAxis::RightZ),
                    gamepad.is_pressed(GilrsButton::RightTrigger2),
                ),
            )
            .is_some(),
        };
        let hotkeys = hotkeys(self.triggers, triggers);
        self.triggers = triggers;
        Poll { mask, hotkeys }
    }
}

/// Pick the pad that plays: the most controller-like device, the first of equals ([`pick`]),
/// so a microphone never takes the game over.
fn pick_device(gilrs: &Gilrs) -> Option<(GamepadId, String)> {
    let pads: Vec<(GamepadId, String, Option<u16>, bool, usize, usize)> = gilrs
        .gamepads()
        .map(|(id, gamepad)| {
            (
                id,
                gamepad.name().to_string(),
                gamepad.vendor_id(),
                gamepad.mapping_source() != MappingSource::None,
                gamepad.state().buttons().count(),
                gamepad.state().axes().count(),
            )
        })
        .collect();
    let candidates: Vec<Candidate<'_>> = pads
        .iter()
        .map(|(_, name, vendor, standard, buttons, axes)| Candidate {
            name,
            vendor: *vendor,
            standard: *standard,
            buttons: *buttons,
            axes: *axes,
        })
        .collect();
    pick(&candidates).map(|index| (pads[index].0, pads[index].1.clone()))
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

    #[test]
    fn gilrs_face_buttons_follow_the_position_not_the_printed_letter() {
        assert_eq!(
            joypad_bit(GilrsButton::East),
            Some(libretro_id::A),
            "A on the right"
        );
        assert_eq!(joypad_bit(GilrsButton::South), Some(libretro_id::B));
        assert_eq!(joypad_bit(GilrsButton::North), Some(libretro_id::X));
        assert_eq!(joypad_bit(GilrsButton::West), Some(libretro_id::Y));
    }

    #[test]
    fn shoulders_menu_and_dpad_map_to_their_ds_buttons() {
        assert_eq!(joypad_bit(GilrsButton::LeftTrigger), Some(libretro_id::L));
        assert_eq!(joypad_bit(GilrsButton::RightTrigger), Some(libretro_id::R));
        assert_eq!(joypad_bit(GilrsButton::Select), Some(libretro_id::SELECT));
        assert_eq!(joypad_bit(GilrsButton::Start), Some(libretro_id::START));
        assert_eq!(joypad_bit(GilrsButton::DPadUp), Some(libretro_id::UP));
        assert_eq!(joypad_bit(GilrsButton::DPadDown), Some(libretro_id::DOWN));
        assert_eq!(joypad_bit(GilrsButton::DPadLeft), Some(libretro_id::LEFT));
        assert_eq!(joypad_bit(GilrsButton::DPadRight), Some(libretro_id::RIGHT));
        assert_eq!(
            joypad_bit(GilrsButton::Mode),
            None,
            "Home pauses; it is no button"
        );
        assert_eq!(joypad_bit(GilrsButton::LeftThumb), None);
        assert_eq!(joypad_bit(GilrsButton::C), None);
    }

    #[test]
    fn the_left_stick_is_the_dpad_past_half_travel() {
        assert_eq!(stick_bits(0.0, 0.0), 0);
        assert_eq!(stick_bits(-0.8, 0.0), 1 << libretro_id::LEFT);
        assert_eq!(stick_bits(0.8, 0.0), 1 << libretro_id::RIGHT);
        assert_eq!(stick_bits(0.0, -0.8), 1 << libretro_id::UP);
        assert_eq!(stick_bits(0.0, 0.8), 1 << libretro_id::DOWN);
        assert_eq!(stick_bits(0.4, -0.4), 0, "inside the deadzone");
        assert_eq!(
            stick_bits(-0.8, 0.8),
            (1 << libretro_id::LEFT) | (1 << libretro_id::DOWN),
            "a diagonal holds both"
        );
        assert_eq!(stick_bits(f32::NAN, 0.0), 0);
    }

    #[test]
    fn a_trigger_rests_at_zero_and_pulls_to_full() {
        assert_eq!(trigger_travel(0.0, false), 0);
        assert_eq!(trigger_travel(-1.0, false), 0, "some pads rest at -1");
        assert!(
            (16_383..=16_384).contains(&trigger_travel(0.5, false)),
            "half travel lands at half the range"
        );
        assert_eq!(trigger_travel(0.0, true), i16::MAX, "reported as a button");
        assert_eq!(trigger_travel(f32::NAN, false), 0);
    }

    #[test]
    fn the_switches_act_on_the_press_only() {
        let rest = Triggers::default();
        let guide = Triggers {
            guide: true,
            ..rest
        };
        assert_eq!(hotkeys(rest, guide), vec![Hotkey::Pause]);
        assert!(hotkeys(guide, guide).is_empty(), "a held Home is one press");
        let left = Triggers { left: true, ..rest };
        assert_eq!(hotkeys(rest, left), vec![Hotkey::Pause], "ZL pauses");
        let right = Triggers {
            right: true,
            ..rest
        };
        assert_eq!(
            hotkeys(rest, right),
            vec![Hotkey::Turbo],
            "ZR steps the speed"
        );
        assert!(hotkeys(rest, rest).is_empty());
    }

    #[test]
    fn the_pad_rules_are_the_frontends() {
        // A known-layout pad beats a microphone, as `pick` does.
        let mic = Candidate {
            name: "DGM20 USB Microphone",
            vendor: None,
            standard: false,
            buttons: 2,
            axes: 0,
        };
        let pad = Candidate {
            name: "Pro Controller",
            vendor: Some(0x057e),
            standard: true,
            buttons: 11,
            axes: 4,
        };
        assert_eq!(pick(&[mic, pad]), Some(1));
    }
}
