//! Everything that turns a key or a pointer into core input: `KeyboardEvent.code` → SDL keycode →
//! libretro joypad bit, a pointer position → libretro touch point, and the keyboard → joypad map the
//! windowed frontend used.
//!
//! Pure functions only, so the mappings are unit-tested without opening a window.

use retro_rs::input::Buttons;
use sdl3::keyboard::Keycode;

/// SDL keycode for a DOM `KeyboardEvent.code`, or `None` when the game has no button there.
///
/// `code` is the physical key, so the map holds on any layout (`KeyX` is where X is on QWERTY);
/// the shifted letters a browser reports as `X` are never seen, which keeps Shift free.
#[must_use]
pub fn keycode(code: &str) -> Option<Keycode> {
    let key = match code {
        "ArrowUp" => Keycode::Up,
        "ArrowDown" => Keycode::Down,
        "ArrowLeft" => Keycode::Left,
        "ArrowRight" => Keycode::Right,
        "KeyX" => Keycode::X,
        "KeyZ" => Keycode::Z,
        "KeyS" => Keycode::S,
        "KeyA" => Keycode::A,
        "KeyQ" => Keycode::Q,
        "KeyW" => Keycode::W,
        "Enter" | "NumpadEnter" => Keycode::Return,
        "ShiftRight" => Keycode::RShift,
        _ => return None,
    };
    Some(key)
}

/// The joypad mask of the held keys, in the tiny map above, through [`button_mask`].
#[must_use]
pub fn mask_of<'a>(codes: impl IntoIterator<Item = &'a str>) -> u16 {
    button_mask(codes.into_iter().filter_map(keycode))
}

/// The touch point of a position in core-frame pixels, when it falls on the bottom screen.
///
/// [`touch_point`] splits the stacked 256×384 framebuffer and scales into libretro's ±0x7FFF.
#[must_use]
pub fn touch(x: f32, y: f32, width: u16, height: u16) -> Option<(i16, i16)> {
    let whole = Rect::new(0, 0, i32::from(width), i32::from(height));
    let (_, bottom) = whole.split_vertical();
    touch_point(x, y, bottom)
}

/// Largest magnitude libretro uses for pointer coordinates.
pub const MAX_TOUCH: i32 = 0x7fff;

/// A rectangle in window pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// Split a stacked (top over bottom) framebuffer into its two screens.
    #[must_use]
    pub fn split_vertical(self) -> (Rect, Rect) {
        let top_h = self.h / 2;
        (
            Rect::new(self.x, self.y, self.w, top_h),
            Rect::new(self.x, self.y + top_h, self.w, self.h - top_h),
        )
    }

    /// True when a window-pixel position falls inside this rectangle.
    #[must_use]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        self.w > 0
            && self.h > 0
            && px >= self.x as f32
            && px < (self.x + self.w) as f32
            && py >= self.y as f32
            && py < (self.y + self.h) as f32
    }
}

/// libretro joypad button id for a keyboard key, if the key is mapped.
#[must_use]
pub fn joypad_id(code: Keycode) -> Option<u32> {
    let id = match code {
        Keycode::Up => libretro_id::UP,
        Keycode::Down => libretro_id::DOWN,
        Keycode::Left => libretro_id::LEFT,
        Keycode::Right => libretro_id::RIGHT,
        Keycode::X => libretro_id::A,
        Keycode::Z => libretro_id::B,
        Keycode::S => libretro_id::X,
        Keycode::A => libretro_id::Y,
        Keycode::Q => libretro_id::L,
        Keycode::W => libretro_id::R,
        Keycode::Return => libretro_id::START,
        Keycode::RShift => libretro_id::SELECT,
        _ => return None,
    };
    Some(id)
}

/// libretro joypad ids (see `RETRO_DEVICE_ID_JOYPAD_*`).
pub mod libretro_id {
    pub const B: u32 = 0;
    pub const Y: u32 = 1;
    pub const SELECT: u32 = 2;
    pub const START: u32 = 3;
    pub const UP: u32 = 4;
    pub const DOWN: u32 = 5;
    pub const LEFT: u32 = 6;
    pub const RIGHT: u32 = 7;
    pub const A: u32 = 8;
    pub const X: u32 = 9;
    pub const L: u32 = 10;
    pub const R: u32 = 11;
}

/// Bit mask of the buttons currently held.
#[must_use]
pub fn button_mask(keys: impl IntoIterator<Item = Keycode>) -> u16 {
    keys.into_iter()
        .filter_map(joypad_id)
        .fold(0u16, |mask, id| {
            mask | u16::try_from(1u32 << id).unwrap_or(0)
        })
}

/// Build retro-rs `Buttons` from a mask produced by [`button_mask`].
#[must_use]
pub fn buttons_from_mask(mask: u16) -> Buttons {
    Buttons::from(mask as i16)
}

/// Map a window-pixel mouse position to libretro pointer coordinates.
///
/// Returns `None` when the position is outside `screen`.
#[must_use]
pub fn touch_point(px: f32, py: f32, screen: Rect) -> Option<(i16, i16)> {
    if !screen.contains(px, py) {
        return None;
    }
    let scale = |pos: f32, origin: i32, extent: i32| -> i16 {
        let denom = (extent - 1).max(1) as f32;
        let unit = (pos - origin as f32) / denom;
        let scaled = unit.mul_add(2.0 * MAX_TOUCH as f32, -(MAX_TOUCH as f32));
        #[allow(clippy::cast_possible_truncation)]
        let value = scaled.round() as i32;
        i16::try_from(value.clamp(-MAX_TOUCH, MAX_TOUCH)).unwrap_or(0)
    };
    Some((scale(px, screen.x, screen.w), scale(py, screen.y, screen.h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl3::keyboard::Keycode;

    #[test]
    fn the_documented_keys_map_to_the_documented_buttons() {
        // The same twelve pairs the keyboard map documents, by physical key.
        let cases = [
            ("ArrowUp", Keycode::Up, 4u32),
            ("ArrowDown", Keycode::Down, 5),
            ("ArrowLeft", Keycode::Left, 6),
            ("ArrowRight", Keycode::Right, 7),
            ("KeyX", Keycode::X, 8),
            ("KeyZ", Keycode::Z, 0),
            ("KeyS", Keycode::S, 9),
            ("KeyA", Keycode::A, 1),
            ("KeyQ", Keycode::Q, 10),
            ("KeyW", Keycode::W, 11),
            ("Enter", Keycode::Return, 3),
            ("ShiftRight", Keycode::RShift, 2),
        ];
        for (code, key, id) in cases {
            assert_eq!(keycode(code), Some(key), "{code}");
            assert_eq!(mask_of([code]), 1 << id, "{code} is button {id}");
        }
    }

    #[test]
    fn unmapped_keys_press_nothing() {
        assert_eq!(keycode("KeyK"), None);
        assert_eq!(keycode("Escape"), None);
        assert_eq!(keycode("KeyT"), None, "T is the turbo hotkey, not a button");
        assert_eq!(keycode("KeyP"), None, "P is the pause hotkey, not a button");
        assert_eq!(mask_of(["Escape", "KeyK"]), 0);
        assert_eq!(mask_of(std::iter::empty()), 0);
    }

    #[test]
    fn the_numpad_enter_presses_start_and_shift_left_does_not() {
        assert_eq!(mask_of(["NumpadEnter"]), 1 << 3);
        assert_eq!(mask_of(["ShiftLeft"]), 0, "only ShiftRight is Select");
    }

    #[test]
    fn several_keys_make_one_mask() {
        assert_eq!(mask_of(["KeyX", "ArrowLeft"]), (1 << 8) | (1 << 6));
        assert_eq!(
            mask_of(["KeyZ", "KeyZ"]),
            1 << 0,
            "a repeated key is one bit"
        );
    }

    #[test]
    fn touch_maps_the_bottom_screen_corners_and_centre() {
        assert_eq!(touch(127.5, 287.5, 256, 384), Some((0, 0)));
        assert_eq!(touch(0.0, 192.0, 256, 384), Some((-32767, -32767)));
        assert_eq!(touch(255.0, 383.0, 256, 384), Some((32767, 32767)));
    }

    #[test]
    fn touch_rejects_the_top_screen_and_the_edges() {
        assert_eq!(touch(128.0, 100.0, 256, 384), None, "top screen");
        assert_eq!(touch(256.0, 288.0, 256, 384), None, "past the right edge");
        assert_eq!(touch(-1.0, 288.0, 256, 384), None, "left of the screen");
    }

    #[test]
    fn key_map_matches_the_documented_keys() {
        let cases = [
            (Keycode::Up, 4u32),
            (Keycode::Down, 5),
            (Keycode::Left, 6),
            (Keycode::Right, 7),
            (Keycode::X, 8),
            (Keycode::Z, 0),
            (Keycode::S, 9),
            (Keycode::A, 1),
            (Keycode::Q, 10),
            (Keycode::W, 11),
            (Keycode::Return, 3),
            (Keycode::RShift, 2),
        ];
        for (code, expected) in cases {
            assert_eq!(joypad_id(code), Some(expected), "{code:?}");
        }
        assert_eq!(joypad_id(Keycode::K), None);
        assert_eq!(joypad_id(Keycode::Escape), None);
    }

    /// The documented keyboard map, complete: adding gamepad support must not move a key,
    /// and the new turbo / pause hotkeys (`T`, `P`) must not be DS buttons.
    #[test]
    fn keyboard_map_is_unchanged_and_the_hotkeys_are_not_buttons() {
        let documented = [
            (Keycode::Up, "up", 4u32),
            (Keycode::Down, "down", 5),
            (Keycode::Left, "left", 6),
            (Keycode::Right, "right", 7),
            (Keycode::X, "A", 8),
            (Keycode::Z, "B", 0),
            (Keycode::S, "X", 9),
            (Keycode::A, "Y", 1),
            (Keycode::Q, "L", 10),
            (Keycode::W, "R", 11),
            (Keycode::Return, "Start", 3),
            (Keycode::RShift, "Select", 2),
        ];
        for (code, name, id) in documented {
            assert_eq!(joypad_id(code), Some(id), "{name} on {code:?}");
        }
        assert_eq!(joypad_id(Keycode::T), None, "T is the turbo hotkey");
        assert_eq!(joypad_id(Keycode::P), None, "P is the pause hotkey");
        assert_eq!(button_mask([Keycode::T, Keycode::P]), 0);
    }

    #[test]
    fn mask_sets_only_pressed_buttons() {
        let mask = button_mask([Keycode::X, Keycode::Left]);
        assert_eq!(mask, (1 << 8) | (1 << 6));
        assert_eq!(button_mask(std::iter::empty()), 0);
    }

    #[test]
    fn mask_survives_duplicate_keys() {
        assert_eq!(button_mask([Keycode::Q, Keycode::Q]), 1 << 10);
    }

    #[test]
    fn buttons_from_mask_round_trips_through_retro_rs() {
        let buttons = buttons_from_mask((1 << 8) | (1 << 0));
        assert!(buttons.get(8), "A bit");
        assert!(buttons.get(0), "B bit");
        assert!(!buttons.get(1), "Y bit must stay clear");
        assert_eq!(i16::from(buttons_from_mask(0)), 0);
    }

    #[test]
    fn stacked_framebuffer_splits_into_two_screens() {
        let (top, bottom) = Rect::new(0, 0, 256, 384).split_vertical();
        assert_eq!(top, Rect::new(0, 0, 256, 192));
        assert_eq!(bottom, Rect::new(0, 192, 256, 192));
    }

    #[test]
    fn touch_point_maps_corners_and_centre() {
        let screen = Rect::new(0, 192, 256, 192);
        assert_eq!(touch_point(127.5, 287.5, screen), Some((0, 0)));
        assert_eq!(touch_point(0.0, 192.0, screen), Some((-32767, -32767)));
        assert_eq!(touch_point(255.0, 383.0, screen), Some((32767, 32767)));
    }

    #[test]
    fn touch_point_rejects_positions_outside_the_screen() {
        let screen = Rect::new(0, 192, 256, 192);
        assert_eq!(touch_point(128.0, 100.0, screen), None, "top screen");
        assert_eq!(touch_point(256.0, 288.0, screen), None, "past right edge");
        assert_eq!(touch_point(-1.0, 288.0, screen), None, "left of screen");
    }
}
