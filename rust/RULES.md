# Port rules

Behavior the port must keep exactly, learned from corrections. Every agent prompt rust-anything writes includes these rules. Edit them by hand, or add one with `rust-anything rules --add`.

- A read past a struct's end behaves as JS does: a boxed 136-byte Pokémon has level undefined and hp, maxHp, status 0 (never panic).
- Use JS truthiness, not presence: confirmFaints leaves a falsy (empty) key alone, and an empty trainer in playerParty5 means no trainer.
- A clone in the team is two Pokémon: call the original keyClones from shared/live/parse.mjs (never a restated copy) and key clones before confirmFaints, the order souldew's live loop uses.
- Narrow the domain in the .guard.ts rather than porting a TypeError: non-object party members and non-integer sp5.map entries are rejected with a TypeError.
