//! Gamepads for ryu-desktop: SDL's event pump belongs to Tauri's window, so the emulator thread
//! polls `gilrs` instead — the same device rules as `ryu-frontend`, by position.
//!
//! The mapping itself is [`ryu_frontend::pad`]'s (souldew's defaults: A on the right button, the
//! left stick past half travel as the d-pad, ZR turbo, ZL/Home pause, the most controller-like
//! device picked); this module only translates gilrs' names for buttons and axes into the ones that
//! mapping speaks and keeps the edges of the hotkey switches.

use gilrs::{Axis as GilrsAxis, Button as GilrsButton, GamepadId, Gilrs, MappingSource};
use ryu_frontend::pad::{self, Candidate, Hotkey};
use sdl3::gamepad::{Axis, Button};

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
    sdl_button(button).and_then(pad::joypad_id)
}

/// The d-pad bits of the left stick, past half travel ([`pad::stick_mask`]).
#[must_use]
pub fn stick_bits(x: f32, y: f32) -> u16 {
    pad::stick_mask(travel(x), travel(y))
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

/// A trigger's pull as `ryu_frontend::pad` reads it: its travel, or full travel when the pad reports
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
    /// ZL / LT past [`pad::TRIGGER_THRESHOLD`].
    pub left: bool,
    /// ZR / RT past the threshold.
    pub right: bool,
}

/// The hotkeys pressed between two polls (a press, never a hold).
#[must_use]
pub fn hotkeys(prev: Triggers, now: Triggers) -> Vec<Hotkey> {
    let mut pressed = Vec::new();
    if now.guide && !prev.guide {
        pressed.extend(pad::button_hotkey(Button::Guide));
    }
    if now.left && !prev.left {
        pressed.extend(pad::axis_hotkey(
            Axis::TriggerLeft,
            trigger_travel(1.0, true),
        ));
    }
    if now.right && !prev.right {
        pressed.extend(pad::axis_hotkey(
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
            let choice = self.gilrs.as_ref().and_then(pick);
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
            left: pad::axis_hotkey(
                Axis::TriggerLeft,
                trigger_travel(
                    gamepad.value(GilrsAxis::LeftZ),
                    gamepad.is_pressed(GilrsButton::LeftTrigger2),
                ),
            )
            .is_some(),
            right: pad::axis_hotkey(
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

/// Pick the pad that plays: the most controller-like device, the first of equals ([`pad::pick`]),
/// so a microphone never takes the game over.
fn pick(gilrs: &Gilrs) -> Option<(GamepadId, String)> {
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
    pad::pick(&candidates).map(|index| (pads[index].0, pads[index].1.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ryu_frontend::input::libretro_id;

    #[test]
    fn face_buttons_follow_the_position_not_the_printed_letter() {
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
        // A known-layout pad beats a microphone, as `ryu-frontend`'s own pick does.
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
        assert_eq!(pad::pick(&[mic, pad]), Some(1));
    }
}
