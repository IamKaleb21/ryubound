//! The room code shared by the players: validation and the readable random generator.
//!
//! The front end mirrors the validation in `frontend/js/room.js` so the launcher can show the
//! message as the field changes; Play validates again here before anything starts.

/// The long-standing room every Boundless session used; old configs load with it.
pub const DEFAULT: &str = "boundless";

/// Shortest accepted room code.
pub const MIN_LEN: usize = 3;

/// Longest accepted room code.
pub const MAX_LEN: usize = 32;

/// Length of a generated code (60 bits from the 32-character alphabet).
pub const CODE_LEN: usize = 12;

/// Unambiguous uppercase letters and digits: no `I`, `O`, `0` or `1`.
/// Exactly 32 characters, so `byte % 32` over `random_16` bytes is unbiased.
pub const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Validate a room code typed in the launcher and return it trimmed.
pub fn validate(input: &str) -> Result<String, String> {
    let room = input.trim();
    if room.is_empty() {
        return Err("Enter a room code.".to_string());
    }
    if !room
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Room code can only use letters, digits, - and _.".to_string());
    }
    let len = room.chars().count();
    if !(MIN_LEN..=MAX_LEN).contains(&len) {
        return Err("Room code must be 3 to 32 characters long.".to_string());
    }
    Ok(room.to_string())
}

/// A random room code from the app's random helper.
pub fn generate() -> String {
    generate_from(&crate::random::random_16())
}

/// Map the first `CODE_LEN` bytes onto the 32-character alphabet (32 divides 256, so no bias).
fn generate_from(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(CODE_LEN)
        .map(|byte| ALPHABET[usize::from(byte % ALPHABET.len() as u8)] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_room_is_still_boundless() {
        assert_eq!(DEFAULT, "boundless");
        assert_eq!(validate(DEFAULT).expect("valid"), "boundless");
    }

    #[test]
    fn a_room_code_is_trimmed_and_must_not_be_empty() {
        assert_eq!(validate("  K7Q2M9X4  ").expect("valid"), "K7Q2M9X4");
        assert_eq!(validate("   ").unwrap_err(), "Enter a room code.");
        assert_eq!(validate("").unwrap_err(), "Enter a room code.");
    }

    #[test]
    fn a_room_code_only_uses_letters_digits_dash_and_underscore() {
        for good in ["abc", "A-b_9", "Boundless"] {
            assert!(validate(good).is_ok(), "{good}");
        }
        for bad in ["room name", "room/name", "room?x=1", "a.b", "ñandú"] {
            assert_eq!(
                validate(bad).unwrap_err(),
                "Room code can only use letters, digits, - and _.",
                "{bad}"
            );
        }
    }

    #[test]
    fn a_room_code_has_length_bounds() {
        assert_eq!(MIN_LEN, 3);
        assert_eq!(MAX_LEN, 32);
        assert_eq!(
            validate("ab").unwrap_err(),
            "Room code must be 3 to 32 characters long."
        );
        assert_eq!(
            validate(&"a".repeat(MAX_LEN + 1)).unwrap_err(),
            "Room code must be 3 to 32 characters long."
        );
        assert!(validate(&"a".repeat(MIN_LEN)).is_ok());
        assert!(validate(&"a".repeat(MAX_LEN)).is_ok());
    }

    #[test]
    fn the_alphabet_is_unambiguous_and_32_chars() {
        assert_eq!(ALPHABET.len(), 32);
        for bad in b"IO01" {
            assert!(!ALPHABET.contains(bad), "{}", *bad as char);
        }
        assert!(ALPHABET.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()));
    }

    #[test]
    fn the_generator_maps_bytes_onto_the_alphabet() {
        let bytes = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        assert_eq!(generate_from(&bytes), "ABCDEFGHJKLM");
    }

    #[test]
    fn a_generated_code_is_readable_and_hard_to_guess() {
        let first = generate();
        let second = generate();
        assert_eq!(first.len(), CODE_LEN);
        assert!(first.len() >= 10);
        assert!(
            first.bytes().all(|b| ALPHABET.contains(&b)),
            "unexpected character in {first}"
        );
        assert_eq!(validate(&first).expect("generated codes are valid"), first);
        assert_ne!(first, second, "two generated codes differ");
    }
}
