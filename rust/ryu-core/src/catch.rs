//! The chance that one ball catches a wild Pokémon, for a Gen 5 game (souldew's
//! `shared/catchrate.mjs`, the Gen 5 branch: Bulbapedia's "Catch rate (Generation V)" and The Cave of
//! Dragonflies' "Gen V Capture Mechanics").
//!
//! X = ⌊((3·MaxHP − 2·HP)·rate·ball) / (3·MaxHP)⌋, then X = ⌊(X·status + 2048) / 4096⌋ with the ball
//! in 4096ths (Poké 4096, Great 6144, Ultra 8192, Net 12288 on a Water or Bug foe) and the status
//! ×2.5 asleep or frozen, ×1.5 with any other condition. A caught-at-255 X is certain; the chance is
//! three shake checks, Y = ⌊65536 / ⁴√(255 / X)⌋, each rounded to 1/4096 as the game does.
//!
//! Left out on purpose, as souldew leaves them out: critical captures (they depend on the Pokédex and
//! only ever raise the chance) and the dark-grass penalty — neither is in what the battle reader sees.
//!
//! The status is the contract's word (`"PSN"`, `"TOX"`, `"PAR"`, `"SLP"`, `"BRN"`, `"FRZ"`); none or
//! an unrecognised one adds nothing, as a status souldew cannot read does.

/// One of the balls the panel offers for a wild Pokémon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ball {
    Poke,
    Great,
    Ultra,
    Net,
}

impl Ball {
    /// The ball's name as the page writes it.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Ball::Poke => "poke",
            Ball::Great => "great",
            Ball::Ultra => "ultra",
            Ball::Net => "net",
        }
    }

    /// The ball's bonus in 4096ths as Gen 5 stores it (`sBallCatchBonuses` in 4096ths).
    fn bonus(self) -> u64 {
        match self {
            Ball::Poke => 4096,
            Ball::Great => 6144,
            Ball::Ultra => 8192,
            Ball::Net => 3 * 4096,
        }
    }
}

/// The multiplier of the foe's status in 4096ths (`souldew`'s `statusKind` × s): asleep or frozen
/// ×2.5, poisoned, badly poisoned, burned or paralysed ×1.5, nothing ×1.
fn status_multiplier(status: Option<&str>) -> u64 {
    match status.map(str::to_ascii_uppercase).as_deref() {
        Some("SLP" | "FRZ") => 10240,
        Some("PSN" | "TOX" | "BRN" | "PAR") => 6144,
        _ => 4096,
    }
}

/// The chance (0–1) that `ball` catches a wild Pokémon with this species catch rate, current and
/// maximum HP and status. `None` when the numbers cannot be a Pokémon's (no rate, no max HP, more HP
/// than max) – the page shows "–" rather than a made-up chance.
#[must_use]
pub fn catch_chance(
    rate: u8,
    hp: u16,
    max_hp: u16,
    status: Option<&str>,
    ball: Ball,
) -> Option<f64> {
    if rate == 0 || max_hp == 0 || hp > max_hp {
        return None;
    }
    let (m, h, rate) = (
        u64::from(max_hp),
        u64::from(hp),
        u64::from(rate),
    );
    // X in 4096ths, then the status on top (The Cave of Dragonflies: every step rounded down).
    let x = ((m * 3 - h * 2) * rate * ball.bonus()) / (m * 3);
    let x = (x * status_multiplier(status) + 2048) / 4096;
    let x = x as f64 / 4096.0;
    if x >= 255.0 {
        return Some(1.0);
    }
    if x <= 0.0 {
        return Some(0.0);
    }
    // Three shake checks, each rounded to 1/4096 as the game does, Y = ⌊65536 / ⁴√(255 / X)⌋.
    let r4 = |v: f64| (v * 4096.0).round() / 4096.0;
    let y = (65536.0 / r4(r4(r4(255.0 / x).sqrt()).sqrt())).floor();
    Some((y / 65536.0).min(1.0).powi(3))
}

/// A chance as the panel shows it: whole percent, 0–100.
#[must_use]
pub fn percent(chance: f64) -> u8 {
    (chance * 100.0).round().clamp(0.0, 100.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chances souldew's own `catchChance({ gen: 5, … })` gives for the same inputs (oracle run
    /// on `shared/catchrate.mjs`, 2026-12-12; the numbers are compared exactly, as both sides do the
    /// same IEEE 754 steps).
    #[test]
    fn the_chances_are_the_ones_souldew_computes() {
        type Case = (u8, u16, u16, Option<&'static str>, Ball, f64);
        let cases: &[Case] = &[
            (45, 13, 13, None, Ball::Poke, 0.11944252092943586),
            (45, 13, 13, None, Ball::Great, 0.16190418818936436),
            (45, 13, 13, Some("PSN"), Ball::Poke, 0.16190418818936436),
            (45, 13, 13, Some("SLP"), Ball::Ultra, 0.3993706582176344),
            (255, 1, 13, None, Ball::Poke, 0.9614587828110182),
            (255, 23, 23, Some("TOX"), Ball::Poke, 0.5945715948730594),
            (3, 4, 5, Some("PAR"), Ball::Ultra, 0.04596555525245094),
            (200, 12, 40, Some("FRZ"), Ball::Great, 1.0),
            (1, 999, 999, Some("BRN"), Ball::Poke, 0.009316504684164784),
            (120, 60, 120, None, Ball::Net, 0.9552293360251234),
            (45, 13, 13, None, Ball::Net, 0.2722068319294273),
        ];
        for (rate, hp, max_hp, status, ball, want) in cases {
            let got = catch_chance(*rate, *hp, *max_hp, *status, *ball)
                .unwrap_or_else(|| panic!("{rate}/{hp}/{max_hp} {status:?} {ball:?}"));
            assert_eq!(got, *want, "{rate}/{hp}/{max_hp} {status:?} {ball:?}");
        }
    }

    #[test]
    fn a_healed_or_impossible_pokemon_has_no_chance() {
        assert_eq!(catch_chance(0, 13, 13, None, Ball::Poke), None, "no catch rate");
        assert_eq!(catch_chance(45, 13, 0, None, Ball::Poke), None, "no max HP");
        assert_eq!(catch_chance(45, 14, 13, None, Ball::Poke), None, "more HP than max");
        assert_eq!(catch_chance(45, 13, 13, Some("fainted"), Ball::Poke),
                   catch_chance(45, 13, 13, None, Ball::Poke), "an unknown word adds nothing");
        assert_eq!(catch_chance(45, 13, 13, Some("psn"), Ball::Poke),
                   catch_chance(45, 13, 13, Some("PSN"), Ball::Poke), "any case");
    }

    #[test]
    fn full_hp_is_a_lower_chance_than_a_hurt_one_and_the_balls_only_help() {
        let full = catch_chance(45, 13, 13, None, Ball::Poke).expect("chance");
        let hurt = catch_chance(45, 1, 13, None, Ball::Poke).expect("chance");
        assert!(hurt > full, "{hurt} > {full}");
        assert!(catch_chance(45, 13, 13, None, Ball::Ultra).expect("chance") > full);
        assert!(catch_chance(45, 13, 13, Some("SLP"), Ball::Poke).expect("chance") > full);
    }

    #[test]
    fn a_chance_reads_as_whole_percent() {
        assert_eq!(percent(0.0), 0);
        assert_eq!(percent(0.394), 39);
        assert_eq!(percent(0.395), 40);
        assert_eq!(percent(1.0), 100);
        assert_eq!(percent(0.009), 1);
    }
}
