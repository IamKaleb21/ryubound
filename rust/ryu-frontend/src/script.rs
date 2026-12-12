//! Headless input scripts: hold buttons over frame ranges, to walk, open menus or start battles
//! in automated checks.
//!
//! One step per line, `<from>-<to> <button>[+<button>...]` (frames inclusive, 1-based); blank
//! lines and `#` comments are ignored. Example:
//!
//! ```text
//! # get past the title screen, then walk down for a second
//! 1-1500   a@90
//! 1600-1660 down
//! ```
//!
//! `<button>@<n>` taps the button for 6 frames every `n` frames inside the range instead of holding it.

/// One scripted step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub from: u64,
    pub to: u64,
    /// libretro joypad ids, each with an optional tap period.
    pub buttons: Vec<(u32, Option<u64>)>,
}

/// Frames a tapped button stays held.
const TAP_HOLD: u64 = 6;

/// libretro joypad id for a button name.
pub fn button_id(name: &str) -> Option<u32> {
    use crate::input::libretro_id as id;
    Some(match name.to_ascii_lowercase().as_str() {
        "a" => id::A,
        "b" => id::B,
        "x" => id::X,
        "y" => id::Y,
        "l" => id::L,
        "r" => id::R,
        "start" => id::START,
        "select" => id::SELECT,
        "up" => id::UP,
        "down" => id::DOWN,
        "left" => id::LEFT,
        "right" => id::RIGHT,
        _ => return None,
    })
}

/// Parse a script; errors name the line.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let bad = |why: &str| format!("script line {}: {why}: {raw:?}", i + 1);
        let (range, buttons) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| bad("expected <from>-<to> <buttons>"))?;
        let (from, to) = range
            .split_once('-')
            .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)))
            .ok_or_else(|| bad("bad frame range"))?;
        if from == 0 || from > to {
            return Err(bad("frames start at 1 and <from> must not be after <to>"));
        }
        let buttons = buttons
            .trim()
            .split('+')
            .map(|b| {
                let (name, every) = match b.split_once('@') {
                    Some((name, n)) => {
                        let n = n.parse::<u64>().ok().filter(|n| *n > 0);
                        (
                            name,
                            Some(n.ok_or_else(|| bad("tap period must be a positive number"))?),
                        )
                    }
                    None => (b, None),
                };
                Ok((button_id(name).ok_or_else(|| bad("unknown button"))?, every))
            })
            .collect::<Result<Vec<_>, String>>()?;
        steps.push(Step { from, to, buttons });
    }
    Ok(steps)
}

/// Button mask (bit = libretro id) the script holds at `frame`.
pub fn mask_at(steps: &[Step], frame: u64) -> u16 {
    steps
        .iter()
        .filter(|s| (s.from..=s.to).contains(&frame))
        .flat_map(|s| &s.buttons)
        .filter(|(_, every)| every.is_none_or(|n| frame >= n && frame % n < TAP_HOLD))
        .fold(0, |mask, (id, _)| mask | (1 << id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::libretro_id as id;

    #[test]
    fn parses_ranges_buttons_and_taps() {
        let steps = parse("# title\n1-1500 a@90\n\n1600-1660 down+b\n").expect("script");
        assert_eq!(
            steps,
            vec![
                Step {
                    from: 1,
                    to: 1500,
                    buttons: vec![(id::A, Some(90))]
                },
                Step {
                    from: 1600,
                    to: 1660,
                    buttons: vec![(id::DOWN, None), (id::B, None)]
                },
            ]
        );
    }

    #[test]
    fn rejects_bad_lines_with_their_number() {
        assert!(parse("1-10 z").unwrap_err().contains("line 1"));
        assert!(parse("a\n10-1 a").unwrap_err().contains("line 1"));
        assert!(
            parse("10-1 a").unwrap_err().contains("line 1"),
            "from after to"
        );
        assert!(parse("1-10 a@0").is_err(), "zero tap period");
    }

    #[test]
    fn holds_and_taps_inside_their_range() {
        let steps = parse("1-100 a@50\n60-70 down").expect("script");
        assert_eq!(mask_at(&steps, 50), 1 << id::A);
        assert_eq!(mask_at(&steps, 56), 0, "tap released after 6 frames");
        assert_eq!(mask_at(&steps, 60), 1 << id::DOWN);
        assert_eq!(mask_at(&steps, 71), 0);
        assert_eq!(mask_at(&steps, 100), 1 << id::A);
        assert_eq!(mask_at(&steps, 150), 0, "past the range");
    }
}
