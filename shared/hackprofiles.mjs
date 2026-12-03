// ROM hacks that changed their header's game code, so the base game's code no longer says what they are. A hack that
// kept its base game's code (Blaze Black 2 Redux, Renegade Platinum …) needs nothing here: it reads as its base game,
// with its own data from the ROM (server/lib/romloc.mjs). A hack that kept the code but changed the title is told apart
// by the title instead (Pokémon Quetzal: shared/live/quetzal.mjs).
//
// A profile says what the hack is built on (`baseCode`: every reader that goes by the game code reads it as that game –
// baseCodeOf), which catalog hack it is (`hackId`) and what isn't safe for it (`off`: features souldew
// switches off and says so). `verified` stays false until the profile was checked against a real patched ROM – until
// then its fields come from the hack's documentation and other tools, not from souldew's own measurements; `unchecked`
// names what the real game hasn't shown yet.

/**
 * Pokémon Boundless Black 2 (magickappy, released 28 November 2026): a Black 2 hack with all 1,025 Pokémon, Megas,
 * regional forms and a second region (Johto).
 *
 * Checked with the real game – v1.0.8, boundless-black-2-v1.0.8.xdelta from the download/ folder of
 * github.com/magickappy/boundless-black-2 (not a release) on Black 2 (USA, Europe) CRC32 D4427FD1, the result's
 * SHA-256 dccaf33c… (in full in docs/TESTED_GAMES.md) – from a new game to Route 19
 * (scripts/rom-matrix/plans/boundless-black-2.json, docs/TESTED_GAMES.md › "Boundless Black 2"):
 * - game code IMWE instead of Black 2's IREO (as a community randomizer for the hack checks for it,
 *   github.com/sidtharthj/boundless-black-randomiser bb2rando/randomizer.py GAMECODE);
 * - Black 2's party struct (PK5, 220 bytes) and save blocks; species 1–649 at their National Dex numbers, the later
 *   ones by the names in the ROM (shared/live/romspecies.mjs gen5Species: all 1,025 found) – Skwovet and Pawmi live;
 * - abilities at +0x15 (Blaze, Cheek Pouch, Water Absorb read live); the high byte at +0x43 for abilities past 255
 *   ("B2A\x01" at +0x44, shared/monstats.mjs) comes from the community's PKHeX fork and wasn't met yet;
 * - regional forms as the form number at +0x40 (Galarian Zigzagoon, Paldean Wooper: form 1), their types from the
 *   ROM's form entries.
 * Not checked yet (`unchecked`): the PC boxes, places in Johto, Megas, faints, badges past 0 and an item the hack
 * numbers differently from Black 2.
 */
const BOUNDLESS_BLACK_2 = Object.freeze({
  hackId: 'boundless-black-2',
  system: 'nds',
  code: 'IMWE',
  baseCode: 'IREO',
  baseGameId: 'pokemon-black-2',
  // its battles, structs and Pokémon (1,025, Megas) aren't Black 2's: a link session with another game – or another
  // version of it – can't be assumed to work; raids write the base game's battle structs; the cheats would write the
  // base game's item numbers into a bag whose items the hack renumbered (1,179 items)
  off: Object.freeze(['link', 'raid', 'cheats']),
  // 40 PC boxes: 1–24 where Black 2 keeps them, 25–40 in the hack's own part of the save (not read) – so the boxes read
  // are only part of the PC: their Pokémon count as catches, but one that isn't in them may just sit in box 25–40
  boxes: 40,
  // souldew's randomizer (UPR ZX 4.6.1) only knows Black 2's 649 Pokémon and its file sizes: it can't randomize it
  randomizer: 'unsupported',
  // its own level caps, built into the game (experience stops at them): the hack's documentation (magickappy.github.io/
  // boundless-black-2/docs › Level caps) – the same in every mode. Not read from its trainers: its trainer-class text has
  // 445 classes and its leaders come back in other classes (the Johto post-game, the PWT), and the caps are the
  // hack's, not a leader's ace (Cheren's is 14, the cap 15). The ROM test checks each against its leader's ace.
  caps: Object.freeze({
    caps: Object.freeze([15, 21, 28, 34, 38, 45, 53, 58]),
    leaders: Object.freeze(['Cheren', 'Roxie', 'Burgh', 'Elesa', 'Clay', 'Skyla', 'Drayden', 'Marlon']),
    final: Object.freeze({ name: 'Champion', cap: 74 }),
  }),
  verified: true,
  // what the real game hasn't shown yet: the profile's fields for these still come from the hack's documentation
  unchecked: Object.freeze(['boxes', 'johto', 'mega', 'faint', 'badges', 'renumbered items', 'abilities past 255']),
});

export const HACK_PROFILES = Object.freeze([BOUNDLESS_BLACK_2]);

const norm = (v) => String(v || '').trim().toUpperCase();

/**
 * The profile of a ROM (its header, a run manifest's game, a live bridge's HELLO – { system | platform, code } – or
 * a catalog hack id as `hackId`), or null.
 */
export function hackProfile(h) {
  if (!h) return null;
  if (h.hackId) {
    const byId = HACK_PROFILES.find((p) => p.hackId === h.hackId);
    if (byId) return byId;
  }
  const code = norm(h.code);
  if (!code) return null;
  const sys = String(h.system || h.platform || '').toLowerCase();
  return HACK_PROFILES.find((p) => p.code === code && (!sys || sys === p.system)) || null;
}

/** The game code a DS reader should go by: the base game's for a hack that changed it (IMWE → IREO), else `code`. */
export function baseCodeOf(code) {
  const c = norm(code);
  return HACK_PROFILES.find((p) => p.system === 'nds' && p.code === c)?.baseCode || c;
}

/** Is `feature` ('link' | 'raid' | 'cheats') off for this ROM / game? */
export function hackOff(h, feature) {
  return !!hackProfile(h)?.off.includes(feature);
}
