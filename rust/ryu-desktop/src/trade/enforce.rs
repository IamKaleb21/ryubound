//! The pure timing gates for trading: a stable overworld before any write, the recurring
//! enforcement pass while a journal entry is not saved, and the settle window after a battery-save
//! write before an entry may be marked saved.

use crate::emu::ram::PartyLayout;

/// Emulated frames an overworld state must stay unchanged before a write is allowed (~3 s at
/// 59.8 fps): the party pointer, party count and zone must hold still, with the battle flag off.
pub const STABLE_FRAMES: u64 = 180;

/// Emulated frames between enforcement checks while a journal entry is not saved (~2 s).
pub const ENFORCE_EVERY_FRAMES: u64 = 120;

/// Emulated frames with no further battery-save write before a save counts as settled (~6 s): longer
/// than `sram::Saver`'s ~5 s periodic check so a still-changing save is written again and restarts
/// the window.
pub const SAVE_SETTLE_FRAMES: u64 = 360;

/// The stable-overworld gate: the same per-frame conditions as `safe_to_write`, held unchanged for
/// [`STABLE_FRAMES`] emulated frames.
#[derive(Clone, Debug, Default)]
pub struct StableGate {
    signature: Option<(u32, u32, u16)>,
    since: u64,
}

impl StableGate {
    #[must_use]
    pub fn new() -> StableGate {
        StableGate::default()
    }

    /// Observe one frame; `true` once the state has been safe and unchanged for the settling time.
    pub fn observe(
        &mut self,
        frame: u64,
        ram: &[u8],
        layout: PartyLayout,
        game_code: &[u8],
        battle: Option<&ryu_core::battle::BattleFlag>,
        zones: Option<&dyn super::executor::ZoneTable>,
    ) -> bool {
        let Ok(signature) = super::executor::frame_state(ram, layout, game_code, battle, zones) else {
            self.signature = None;
            return false;
        };
        if self.signature != Some(signature) {
            self.signature = Some(signature);
            self.since = frame;
            return false;
        }
        frame.saturating_sub(self.since) >= STABLE_FRAMES
    }
}

/// The recurring enforcement cadence: due on the first stable frame and then every
/// [`ENFORCE_EVERY_FRAMES`].
#[derive(Clone, Debug, Default)]
pub struct Enforcer {
    next: u64,
}

impl Enforcer {
    #[must_use]
    pub fn new() -> Enforcer {
        Enforcer::default()
    }

    /// Whether an enforcement pass is due at `frame`.
    pub fn due(&mut self, frame: u64) -> bool {
        if frame < self.next {
            return false;
        }
        self.next = frame.saturating_add(ENFORCE_EVERY_FRAMES);
        true
    }
}

/// Tracks the most recent battery-save write and the journal entries that were eligible (the party
/// held the received PID and not the given PID) at that write.
#[derive(Clone, Debug, Default)]
pub struct SaveGate {
    last_write: Option<u64>,
    candidates: Vec<String>,
}

impl SaveGate {
    #[must_use]
    pub fn new() -> SaveGate {
        SaveGate::default()
    }

    /// A battery-save write happened at `frame` with these eligible entry ids; a new write restarts
    /// the settle window.
    pub fn on_write(&mut self, frame: u64, eligible: Vec<String>) {
        self.last_write = Some(frame);
        self.candidates = eligible;
    }

    /// Once [`SAVE_SETTLE_FRAMES`] passed without another battery-save write, return the candidate
    /// ids to mark saved.
    pub fn settle(&mut self, frame: u64) -> Vec<String> {
        if !self.due(frame) {
            return Vec::new();
        }
        std::mem::take(&mut self.candidates)
    }

    /// Whether the write settled at `frame` (true once per write); for a caller with no candidate
    /// ids, such as the shared world's post-save cleaning.
    pub fn settled(&mut self, frame: u64) -> bool {
        self.due(frame)
    }

    fn due(&mut self, frame: u64) -> bool {
        let Some(last) = self.last_write else {
            return false;
        };
        if frame.saturating_sub(last) < SAVE_SETTLE_FRAMES {
            return false;
        }
        self.last_write = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::ram;
    use crate::trade::executor::{self, ZoneTable, reconcile_plan};
    use crate::trade::journal::{Entry, JournalPhase};
    use crate::trade::test_support::slot_bytes;

    const GAME_CODE: &[u8] = b"IMWE";
    const PTR_A: u32 = 0x0220_0000;
    const PTR_B: u32 = 0x0224_0000;
    const ZONE_COPY: u32 = 0x5232C;
    const BATTLE_AT: u32 = 0x0230_0000;
    const OVERLAY80_AT: u32 = 0x021EA860;
    const X_MENU_AT: u32 = 0x02233B0C;
    const PARTY_OVERLAY_AT: u32 = 0x02199A00;
    const BAG_OVERLAY_AT: u32 = 0x021998C0;
    const PARTY_SIG: [u8; 32] = [
        0xF8, 0xB5, 0x0D, 0x1C, 0x06, 0x1C, 0x28, 0x68, 0x14, 0x1C, 0x00, 0x28, 0x02, 0xD0, 0x01,
        0x28, 0x14, 0xD0, 0x1A, 0xE0, 0x03, 0x22, 0x01, 0x20, 0x17, 0x21, 0x12, 0x04, 0x01, 0x27,
        0xA0, 0xF6,
    ];
    const BAG_SIG: [u8; 32] = [
        0x02, 0x1C, 0x04, 0x48, 0x04, 0x4B, 0x11, 0x50, 0x23, 0x21, 0x89, 0x01, 0x50, 0x58, 0x09,
        0x1D, 0x51, 0x58, 0x18, 0x47, 0xFC, 0x04, 0x00, 0x00, 0xB5, 0xDE, 0x03, 0x02, 0x02, 0x4A,
        0x03, 0x49,
    ];
    const OVERLAY80_SIG: [u8; 32] = [
        0x01, 0x60, 0x70, 0x47, 0x00, 0x4B, 0x18, 0x47, 0x61, 0xA8, 0x1E, 0x02, 0x70, 0xB5, 0x84,
        0xB0, 0x05, 0x1C, 0x29, 0x89, 0x1D, 0x48, 0x60, 0xF6, 0xDB, 0xF8, 0x04, 0x1C, 0xA8, 0x69,
        0x2C, 0xF6,
    ];

    struct FakeZones(&'static [u16]);

    impl ZoneTable for FakeZones {
        fn names(&self, zone: u16) -> bool {
            self.0.contains(&zone)
        }
    }

    fn zones() -> FakeZones {
        FakeZones(&[443, 444])
    }

    fn layout() -> PartyLayout {
        ram::layout_for_game_code(GAME_CODE)
    }

    fn battle_flag() -> ryu_core::battle::BattleFlag {
        ryu_core::battle::BattleFlag {
            addr: BATTLE_AT,
            at: BATTLE_AT,
            bytes: vec![1, 2, 3, 4],
            overlay: 167,
            family: "b2w2".into(),
        }
    }

    fn off(addr: u32) -> usize {
        (addr - ram::DS_RAM_START) as usize
    }

    fn put16(ram_bytes: &mut [u8], addr: u32, value: u16) {
        ram_bytes[off(addr)..off(addr) + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(ram_bytes: &mut [u8], addr: u32, value: u32) {
        ram_bytes[off(addr)..off(addr) + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Synthetic main RAM in the overworld at `ptr` with `slots` and `zone`.
    fn safe_ram(ptr: u32, slots: &[u32], zone: u16) -> Vec<u8> {
        let mut ram_bytes = vec![0u8; (ram::DS_RAM_END - ram::DS_RAM_START) as usize];
        put32(&mut ram_bytes, ram::PARTY_PTR_ADDR, ptr);
        put32(&mut ram_bytes, ptr + layout().count_offset, slots.len() as u32);
        let slots_base = ptr + layout().slots_offset;
        for (i, pid) in slots.iter().enumerate() {
            let bytes = slot_bytes(*pid, 25);
            let addr = slots_base + i as u32 * ram::PARTY_SLOT_LEN as u32;
            ram_bytes[off(addr)..off(addr) + 220].copy_from_slice(&bytes);
        }
        put16(&mut ram_bytes, ptr + ZONE_COPY + 0x30, zone);
        let o80 = off(OVERLAY80_AT);
        ram_bytes[o80..o80 + 32].copy_from_slice(&OVERLAY80_SIG);
        ram_bytes
    }

    fn entry(given_pid: u32, received_pid: u32) -> Entry {
        Entry {
            id: "t1".into(),
            partner: "ana".into(),
            slot: 0,
            given_pid,
            given_bytes: crate::trade::hex_encode(&slot_bytes(given_pid, 25)),
            received_pid,
            received_bytes: crate::trade::hex_encode(&slot_bytes(received_pid, 25)),
            phase: JournalPhase::Written,
            received_slot: 0,
            role: "proposer".into(),
            save: crate::trade::identity::SaveIdentity::default(),
        }
    }

    #[test]
    fn the_in_field_rule_accepts_the_field() {
        let ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        assert_eq!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones())
            ),
            Ok(())
        );
    }

    #[test]
    fn the_in_field_rule_refuses_title_garbage_zone() {
        let ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 2697);
        assert!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones())
            )
            .is_err(),
            "a zone the ROM table does not name is the title, not the field"
        );
    }

    #[test]
    fn the_in_field_rule_refuses_battle() {
        let mut ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        let flag = battle_flag();
        let at = off(BATTLE_AT);
        ram_bytes[at..at + 4].copy_from_slice(&flag.bytes);
        assert!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&flag),
                Some(&zones())
            )
            .is_err()
        );
    }

    #[test]
    fn the_in_field_rule_refuses_the_x_menu() {
        let mut ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        ram_bytes[off(X_MENU_AT)] = 0x16;
        assert!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones())
            )
            .is_err(),
            "the X menu marker is not the field"
        );
    }

    #[test]
    fn the_in_field_rule_refuses_the_party_menu() {
        let mut ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        let at = off(PARTY_OVERLAY_AT);
        ram_bytes[at..at + 32].copy_from_slice(&PARTY_SIG);
        assert!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones())
            )
            .is_err(),
            "overlay 165 is the party menu"
        );
    }

    #[test]
    fn the_in_field_rule_refuses_the_bag() {
        let mut ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        let at = off(BAG_OVERLAY_AT);
        ram_bytes[at..at + 32].copy_from_slice(&BAG_SIG);
        assert!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones())
            )
            .is_err(),
            "overlay 142 is the bag"
        );
    }

    #[test]
    fn the_in_field_rule_refuses_without_the_overlay80_signature() {
        let mut ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        let at = off(OVERLAY80_AT);
        ram_bytes[at..at + 32].fill(0);
        assert!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&battle_flag()),
                Some(&zones())
            )
            .is_err()
        );
    }

    #[test]
    fn the_in_field_rule_refuses_other_game_codes() {
        let ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        assert!(
            executor::safe_to_write(
                &ram_bytes,
                layout(),
                b"IREO",
                Some(&battle_flag()),
                Some(&zones())
            )
            .is_err(),
            "trades are off on any other game code"
        );
    }

    #[test]
    fn stable_gate_waits_for_the_settling_time_and_resets_on_battle() {
        let ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        let flag = battle_flag();
        let mut gate = StableGate::new();
        assert!(!gate.observe(0, &ram_bytes, layout(), GAME_CODE, Some(&flag), Some(&zones())));
        assert!(
            !gate.observe(
                STABLE_FRAMES - 1,
                &ram_bytes,
                layout(),
                GAME_CODE,
                Some(&flag),
                Some(&zones())
            ),
            "one frame short of the settling time"
        );
        assert!(gate.observe(
            STABLE_FRAMES,
            &ram_bytes,
            layout(),
            GAME_CODE,
            Some(&flag),
            Some(&zones())
        ));

        // A battle frame resets the whole window.
        let mut in_battle = ram_bytes.clone();
        let at = off(BATTLE_AT);
        in_battle[at..at + 4].copy_from_slice(&flag.bytes);
        assert!(!gate.observe(
            STABLE_FRAMES + 10,
            &in_battle,
            layout(),
            GAME_CODE,
            Some(&flag),
            Some(&zones())
        ));
        assert!(!gate.observe(
            STABLE_FRAMES + 20,
            &ram_bytes,
            layout(),
            GAME_CODE,
            Some(&flag),
            Some(&zones())
        ));
        assert!(gate.observe(
            2 * STABLE_FRAMES + 20,
            &ram_bytes,
            layout(),
            GAME_CODE,
            Some(&flag),
            Some(&zones())
        ));
    }

    #[test]
    fn stable_gate_refuses_changes_even_when_each_frame_alone_looks_safe() {
        let flag = battle_flag();
        let ptr_a = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        let ptr_b = safe_ram(PTR_B, &[0x1111, 0x2222], 443);
        let count_three = safe_ram(PTR_A, &[0x1111, 0x2222, 0x3333], 443);
        let zone_444 = safe_ram(PTR_A, &[0x1111, 0x2222], 444);
        for frame in [&ptr_a, &ptr_b, &count_three, &zone_444] {
            assert!(
                executor::safe_to_write(frame, layout(), GAME_CODE, Some(&flag), Some(&zones())).is_ok(),
                "each single frame is readable and not in battle"
            );
        }

        let cases: Vec<(&str, Vec<&Vec<u8>>)> = vec![
            ("party pointer", vec![&ptr_a, &ptr_b]),
            ("party count", vec![&ptr_a, &count_three]),
            ("zone", vec![&ptr_a, &zone_444]),
        ];
        for (name, frames) in cases {
            let mut gate = StableGate::new();
            let mut ever_stable = false;
            for frame in 0..STABLE_FRAMES * 4 {
                let ram_bytes = frames[((frame / 60) as usize) % frames.len()];
                if gate.observe(frame, ram_bytes, layout(), GAME_CODE, Some(&flag), Some(&zones())) {
                    ever_stable = true;
                }
            }
            assert!(
                !ever_stable,
                "{name} changed every 60 frames: the write gate must never settle"
            );
        }
    }

    fn write_record(save: &mut [u8], off: usize, len: usize, pid: u32) {
        let rec = &mut save[off..off + len];
        if pid == 0 {
            rec.fill(0);
        } else {
            rec[0..4].copy_from_slice(&pid.to_le_bytes());
            rec[6..8].copy_from_slice(&1u16.to_le_bytes());
        }
    }

    /// A synthetic 1 MiB `.sav` with the canonical body and its +0xC5000 mirror.
    fn save_with(party: &[u32], boxes: &[(usize, usize, u32)]) -> Vec<u8> {
        let mut save = vec![0u8; 0x100000];
        save[0x18E00..0x18E04].copy_from_slice(&6u32.to_le_bytes());
        save[0x18E04..0x18E08].copy_from_slice(&(party.len() as u32).to_le_bytes());
        for (i, pid) in party.iter().enumerate() {
            write_record(&mut save, 0x18E08 + i * 220, 220, *pid);
        }
        for &(bx, slot, pid) in boxes {
            write_record(&mut save, 0x400 + bx * 0x1000 + slot * 136, 136, pid);
        }
        let regions = (
            save[0x18E00..0x19330].to_vec(),
            save[0x400..0x18400].to_vec(),
        );
        save[0xC5000 + 0x18E00..0xC5000 + 0x19330].copy_from_slice(&regions.0);
        save[0xC5000 + 0x400..0xC5000 + 0x18400].copy_from_slice(&regions.1);
        save
    }

    #[test]
    fn save_check_marks_saved_when_received_is_in_the_party() {
        let save = save_with(&[0x9999, 0x2222], &[]);
        assert_eq!(
            executor::save_eligible(&save, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::Eligible
        );
    }

    #[test]
    fn save_check_marks_saved_when_received_is_only_in_a_box() {
        let save = save_with(&[0x2222], &[(3, 7, 0x9999)]);
        assert_eq!(
            executor::save_eligible(&save, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::Eligible
        );
    }

    #[test]
    fn save_check_refuses_when_the_given_pid_is_still_present() {
        let in_party = save_with(&[0x1111, 0x9999], &[]);
        assert_eq!(
            executor::save_eligible(&in_party, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::Ineligible
        );
        let in_box = save_with(&[0x9999], &[(0, 0, 0x1111)]);
        assert_eq!(
            executor::save_eligible(&in_box, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::Ineligible
        );
        let absent = save_with(&[0x2222], &[]);
        assert_eq!(
            executor::save_eligible(&absent, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::Ineligible,
            "received PID missing"
        );
    }

    #[test]
    fn save_check_waits_when_the_party_mirror_disagrees() {
        let mut save = save_with(&[0x9999], &[]);
        save[0xC5000 + 0x18E08] ^= 0x01;
        assert_eq!(
            executor::save_eligible(&save, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::NotSettled
        );
    }

    #[test]
    fn save_check_waits_when_the_box_mirror_disagrees() {
        let mut save = save_with(&[0x2222], &[(3, 7, 0x9999)]);
        save[0xC5000 + 0x400 + 3 * 0x1000 + 7 * 136] ^= 0x01;
        assert_eq!(
            executor::save_eligible(&save, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::NotSettled
        );
    }

    #[test]
    fn save_check_ignores_empty_records() {
        let save = save_with(&[0, 0x9999, 0, 0, 0, 0], &[]);
        assert_eq!(
            executor::save_eligible(&save, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::Eligible,
            "all-zero PID and checksum records are empty, not Pokémon"
        );
        let only_empty = save_with(&[0, 0, 0, 0, 0, 0], &[]);
        assert_eq!(
            executor::save_eligible(&only_empty, &entry(0x1111, 0x9999)),
            crate::trade::executor::SaveVerdict::Ineligible
        );
    }

    #[test]
    fn saved_waits_for_the_settle_time_without_another_battery_save_write() {
        let mut gate = SaveGate::new();
        assert!(gate.settle(1000).is_empty(), "no save write yet");

        gate.on_write(100, vec!["t1".to_string()]);
        assert!(
            gate.settle(100 + SAVE_SETTLE_FRAMES - 1).is_empty(),
            "one frame short of the settle time"
        );
        assert_eq!(
            gate.settle(100 + SAVE_SETTLE_FRAMES),
            vec!["t1".to_string()]
        );
        assert!(gate.settle(100 + SAVE_SETTLE_FRAMES + 100).is_empty());

        // Another battery-save write restarts the window and replaces the candidates.
        gate.on_write(100, vec!["t1".to_string()]);
        gate.on_write(200, vec!["t2".to_string()]);
        assert!(
            gate.settle(100 + SAVE_SETTLE_FRAMES).is_empty(),
            "the second write restarted the window"
        );
        assert_eq!(
            gate.settle(200 + SAVE_SETTLE_FRAMES),
            vec!["t2".to_string()]
        );
    }

    #[test]
    fn enforcement_reapplies_after_a_simulated_load_overwrite_on_a_later_tick() {
        let entry = entry(0x1111, 0x9999);
        let mut ram_bytes = safe_ram(PTR_A, &[0x1111, 0x2222], 443);
        let original = ram_bytes.clone();
        let mut enforcer = Enforcer::new();

        assert!(enforcer.due(0));
        let plan = reconcile_plan(&ram_bytes, layout(), &entry, None)
            .expect("no error")
            .expect("the given PID is present and the received one is absent");
        let start = off(plan.addr);
        ram_bytes[start..start + plan.bytes.len()].copy_from_slice(&plan.bytes);

        // A retry before the cadence is not due.
        assert!(!enforcer.due(ENFORCE_EVERY_FRAMES - 1));

        // The game's Continue load overwrites the primary party with the saved (pre-trade) one.
        ram_bytes = original;
        assert!(
            reconcile_plan(&ram_bytes, layout(), &entry, None)
                .expect("no error")
                .is_some(),
            "after the overwrite the given PID is back"
        );

        // On a later tick the enforcement pass is due again and re-applies the same write.
        assert!(enforcer.due(ENFORCE_EVERY_FRAMES));
        let again = reconcile_plan(&ram_bytes, layout(), &entry, None)
            .expect("no error")
            .expect("enforcement is not one-shot: it heals again after the load overwrite");
        assert_eq!(again.addr, plan.addr);
        assert_eq!(again.bytes, plan.bytes);
        assert_eq!(again.bytes, slot_bytes(0x9999, 25));
        let start = off(again.addr);
        ram_bytes[start..start + again.bytes.len()].copy_from_slice(&again.bytes);
        assert!(
            reconcile_plan(&ram_bytes, layout(), &entry, None)
                .expect("no error")
                .is_none(),
            "once the received PID is in place the pass is idempotent"
        );
    }
}
