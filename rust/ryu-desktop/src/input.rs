//! Everything the page sends to the core: `KeyboardEvent.code` → SDL keycode → libretro joypad bit,
//! and a pointer position → libretro touch point.
//!
//! The mappings themselves are `ryu_frontend`'s, so the window, the launcher and this page press the
//! same buttons on the same keys: this module only names the keys a browser reports.

/// SDL keycode for a DOM `KeyboardEvent.code`, or `None` when the game has no button there.
///
/// `code` is the physical key, so the map holds on any layout (`KeyX` is where X is on QWERTY);
/// the shifted letters a browser reports as `X` are never seen, which keeps Shift free.
#[must_use]
pub fn keycode(code: &str) -> Option<sdl3::keyboard::Keycode> {
    use sdl3::keyboard::Keycode;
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

/// The joypad mask of the held keys, in the tiny map above, through `ryu_frontend`'s button map.
#[must_use]
pub fn mask_of<'a>(codes: impl IntoIterator<Item = &'a str>) -> u16 {
    ryu_frontend::input::button_mask(codes.into_iter().filter_map(keycode))
}

/// The touch point of a position in core-frame pixels, when it falls on the bottom screen.
///
/// `ryu_frontend::input` splits the stacked 256×384 framebuffer and scales into libretro's ±0x7FFF.
#[must_use]
pub fn touch(x: f32, y: f32, width: u16, height: u16) -> Option<(i16, i16)> {
    let whole = ryu_frontend::input::Rect::new(0, 0, i32::from(width), i32::from(height));
    let (_, bottom) = whole.split_vertical();
    ryu_frontend::input::touch_point(x, y, bottom)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl3::keyboard::Keycode;

    #[test]
    fn the_documented_keys_map_to_the_documented_buttons() {
        // The same twelve pairs `ryu-frontend`'s keyboard map documents, by physical key.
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
}
