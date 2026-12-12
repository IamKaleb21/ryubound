# Port rules

Behavior the port must keep exactly, learned from corrections. Every agent prompt rust-anything writes includes these rules. Edit them by hand, or add one with `rust-anything rules --add`.

- A read past a struct's end behaves as JS does: a boxed 136-byte Pokémon has level undefined and hp, maxHp, status 0 (never panic).
- Use JS truthiness, not presence: confirmFaints leaves a falsy (empty) key alone, and an empty trainer in playerParty5 means no trainer.
- A clone in the team is two Pokémon: call the original keyClones from shared/live/parse.mjs (never a restated copy) and key clones before confirmFaints, the order souldew's live loop uses.
- Narrow the domain in the .guard.ts rather than porting a TypeError: non-object party members and non-integer sp5.map entries are rejected with a TypeError.
- A level or max HP change counts only once two reads agree (souldew `settled`): call it after `keyClones` and before `confirmFaints`, and keep the team shown while it is not settled.
- A port whose original reads a file cannot trust a relative path: the recording and `diff` run from a temporary folder. The adapter hands the bytes (as hex, like `party5.ts`'s windows) and the crate keeps a byte-level function for the real file (`battle5-rs`).
- A second napi crate linked into one binary must not register a global allocator: give it a `global-allocator` feature, default on, and set `default-features = false` where it is an rlib dependency (`ryu-core`).
