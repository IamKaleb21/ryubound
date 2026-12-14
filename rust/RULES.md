# Port rules

Behavior the Gen 5 readers in `ryu-core/src/port/` (ported from souldew) must keep exactly, learned
from corrections. The recorded cases in `ryu-core/tests/cases/` pin most of it; these rules cover
what they do not.

- A read past a struct's end behaves as JS does: a boxed 136-byte Pokémon has level undefined and hp, maxHp, status 0 (never panic).
- Use JS truthiness, not presence: confirmFaints leaves a falsy (empty) key alone, and an empty trainer in playerParty5 means no trainer.
- A clone in the team is two Pokémon: use `port::party5::key_clones` (never a restated copy) and key clones before confirmFaints, the order souldew's live loop uses.
- A level or max HP change counts only once two reads agree (souldew `settled`): call it after `keyClones` and before `confirmFaints`, and keep the team shown while it is not settled.
- The battle reader takes the heap's party copies already decoded by the party port (`readParty5`): its structs count only when their `pp` pointer leads into one of those copies AND the PID there is the mon's. Never re-decode a copy inside the battle port.
- A Gen 5 battle struct window starts at its `pp` word (struct address − 0x0C): species at +0x0C, max HP +0x0E, HP +0x10, level +0x18, status words +0x1C onward. `gen5Status` bits (0 for none) cross to the consumer; its labels are the relay's, not the port's.
- The Gen 5 battle-order pointer arrays hold each struct's `pp` word, `struct address − 0x0C` (not `+ 0x0C`). Mapped right they are the game's record of which party slot is out: a switched mon moves to the front of one array (confirmed live: 0x229CB6C changed `[Luke, webito, paloma]` to `[webito, Luke, paloma]` on a switch and back).
- The hack ability cap is the table input tables.maxAbility (when absent, 298 as souldew's pkMon passes): a deliberate extension of the adapter so ryu-core passes the ROM's ability-bank size and names hack abilities past 298; a value of 0 uses the retail 164-ability branch. The ability tag is 'B2A' plus version 1 at +0x44..+0x47 with the high byte at +0x43.
