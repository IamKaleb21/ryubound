//! Boundless Black 2's level caps: the hack's own caps, built into the game (experience stops at
//! them), and the boss each one belongs to – souldew's `shared/hackprofiles.mjs` profile and its
//! "next cap" (`shared/routes.mjs` `romCapFor`).
//!
//! The caps are before each gym, in badge order: 15 before Cheren, 21 before Roxie, and so on to 58
//! before Marlon; after the eighth badge the Champion's 74. They are the hack's documentation's
//! (magickappy.github.io/boundless-black-2/docs › Level caps), not a leader's ace: Cheren's ace is
//! 14 and the cap 15.
//!
//! Souldew reads a hack's caps out of its trainers (`shared/live/romcaps.mjs`) where the game keeps
//! them; Boundless' class text has 445 trainer classes and its leaders come back in others, so its
//! profile's fixed table is what the app uses, and this module is that table for ryu.

use serde_json::{Value, json};

/// Boundless Black 2's game code (`shared/hackprofiles.mjs`: `IMWE`, not Black 2's `IREO`).
pub const GAME_CODE: &str = "IMWE";

/// The gym leaders' order, one cap each.
pub const LEADERS: [&str; 8] = [
    "Cheren", "Roxie", "Burgh", "Elesa", "Clay", "Skyla", "Drayden", "Marlon",
];

/// The hack's level caps, one per badge: the level a team may reach *before* that badge's gym.
pub const CAPS: [u8; 8] = [15, 21, 28, 34, 38, 45, 53, 58];

/// The cap after the last badge.
pub const FINAL: Cap = Cap { boss: "Champion", level: 74 };

/// One cap and the boss it belongs to, as the contract's `cap: { boss, level }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cap {
    /// The boss the cap is for ("Cheren", "Champion").
    pub boss: &'static str,
    /// The highest level allowed before it.
    pub level: u8,
}

impl Cap {
    /// The contract's `cap` object.
    #[must_use]
    pub fn to_json(self) -> Value {
        json!({ "boss": self.boss, "level": self.level })
    }
}

/// Is this ROM a Boundless Black 2 (by its game code, in any case)?
#[must_use]
pub fn is_boundless(code: &str) -> bool {
    code.trim().eq_ignore_ascii_case(GAME_CODE)
}

/// The cap for a run with `badges` badges: the one before the next gym, or the Champion's once all
/// eight are won (souldew's `romCapFor`: badges past the table keep the last cap).
#[must_use]
pub fn next_cap(badges: u8) -> Cap {
    match CAPS.get(usize::from(badges)) {
        Some(level) => Cap {
            boss: LEADERS[usize::from(badges)],
            level: *level,
        },
        None => FINAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_badge_brings_its_gyms_cap() {
        assert_eq!(next_cap(0), Cap { boss: "Cheren", level: 15 });
        assert_eq!(next_cap(1), Cap { boss: "Roxie", level: 21 });
        assert_eq!(next_cap(3), Cap { boss: "Elesa", level: 34 });
        assert_eq!(next_cap(7), Cap { boss: "Marlon", level: 58 });
        for badges in 0..8u8 {
            assert_eq!(next_cap(badges).level, CAPS[usize::from(badges)]);
            assert_eq!(next_cap(badges).boss, LEADERS[usize::from(badges)]);
        }
    }

    #[test]
    fn all_eight_badges_leave_the_champions_cap() {
        assert_eq!(next_cap(8), Cap { boss: "Champion", level: 74 });
        assert_eq!(next_cap(9), FINAL, "no caps past the table: the last one stands");
    }

    #[test]
    fn the_cap_is_the_contracts_object() {
        assert_eq!(next_cap(1).to_json(), json!({ "boss": "Roxie", "level": 21 }));
    }

    #[test]
    fn the_hack_is_known_by_its_game_code() {
        assert!(is_boundless("IMWE"));
        assert!(is_boundless("imwe"));
        assert!(!is_boundless("IREO"), "Black 2 itself: its caps are its trainers'");
        assert!(!is_boundless(""));
    }
}
