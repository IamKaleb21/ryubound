// Black/White and Black 2/White 2: where the "battle flag" of the running game is, read from the game's own ROM.
//
// The English games' flag (addresses.json inBattle: 0x2100 in battle) is a word of the battle's own code – the game loads
// its battle overlay (Black/White overlay 93, Black 2/White 2 overlay 167) over the field's code for each battle, and the
// field's code comes back when it ends. Every other language (German, French, Spanish, Italian, Japanese, Korean) and a
// hack whose program grew are built with other sizes, so their overlays load elsewhere and the English address says
// nothing there. Trusting it once it had shown both of its values (as up to 3.0.3) could end a battle in the middle of
// it: two Thumb words as common as these (`movs r1, #0` / `cmp r0, #0`) can pass by at any address (#21).
//
// The ROM says where the code is: its overlay table (the NDS header's ARM9 overlay table, 32 bytes per overlay: id, RAM
// address, size, …, file id, flags – compressed with NitroSDK's backward LZ when bit 24 of the flags is set) puts each
// overlay at a fixed RAM address, so the bytes of the battle code found in an overlay of this very ROM stand at that
// overlay's address + their offset while the battle runs. Checked against the four US/EU ROMs it reproduces each
// English flag (Black 0x021D0798 in overlay 93 at 0x021B6100 + 0x1A698, White 0x021D07B8, Black 2 0x021B5138 in overlay
// 167 at 0x021998C0 + 0x1B86C, White 2 0x021B5178 at 0x02199900 + 0x1B86C) and finds Boundless Black 2's (overlay 167
// unchanged: 0x021B5138). The other languages' ROMs weren't at hand: for them the address comes from their own overlay
// table the same way – where the bytes aren't in exactly one overlay, there is no flag from the ROM (null) and the live
// reader stays careful (shared/live/parse.mjs battleDS: no "battle over" from a timer alone).

import { blzDecompress } from '../nds.mjs';
import { baseCodeOf } from '../hackprofiles.mjs';

/**
 * The bytes of that code (Thumb, without any address in them) and where in them the English flag word is (`flag`).
 * Checked against the overlays and ARM9 code of the four US/EU ROMs: in each they occur once – in the battle overlay.
 */
export const BATTLE_CODE5 = Object.freeze({
  bw: Object.freeze({ bytes: Object.freeze([0x00, 0x21, 0x21, 0x54, 0x92, 0x30, 0x21, 0x54, 0x01, 0x20, 0x28, 0x60, 0x75, 0x4e, 0x70, 0x1e]), flag: 0, overlay: 93 }),
  b2w2: Object.freeze({ bytes: Object.freeze([0x30, 0x1c, 0xfc, 0x30, 0x03, 0x60, 0x20, 0x1f, 0x32, 0x50, 0x10, 0x1c, 0x00, 0x21, 0x03, 0x22, 0x00, 0x23, 0x00, 0x24]), flag: 12, overlay: 167 }),
});

/** The family of a Gen 5 game code (a hack's by its base game's – Boundless Black 2's IMWE is IREO): 'bw', 'b2w2' or null. */
export function gen5CodeFamily(code) {
  const c = String(baseCodeOf(code) || '').slice(0, 3).toUpperCase();
  return c === 'IRB' || c === 'IRA' ? 'bw' : c === 'IRE' || c === 'IRD' ? 'b2w2' : null;
}

const u32 = (b, o) => (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) >>> 0;
const ascii = (b, o, n) => String.fromCharCode(...b.subarray(o, o + n)).replace(/\0+$/, '');

function findAll(hay, needle, max = 4) {
  const out = [];
  const n = needle.length;
  outer: for (let i = 0; i + n <= hay.length; i++) {
    if (hay[i] !== needle[0] || hay[i + 1] !== needle[1]) continue;
    for (let j = 2; j < n; j++) if (hay[i + j] !== needle[j]) continue outer;
    out.push(i);
    if (out.length >= max) break;
  }
  return out;
}

/** The ARM9 overlays of an NDS ROM with their RAM addresses: [{ id, ram, bytes }] (decompressed where flagged). */
export function ndsOverlaysAt(rom) {
  const out = [];
  if (!rom || rom.length < 0x200) return out;
  const off = u32(rom, 0x50);
  const size = u32(rom, 0x54);
  const fat = u32(rom, 0x48);
  const fatSize = u32(rom, 0x4c);
  if (!off || off + size > rom.length || fat + fatSize > rom.length) return out;
  for (let o = off; o + 32 <= off + size; o += 32) {
    const file = u32(rom, o + 0x18);
    if ((file + 1) * 8 > fatSize) continue;
    const start = u32(rom, fat + file * 8);
    const end = u32(rom, fat + file * 8 + 4);
    if (end <= start || end > rom.length) continue;
    let bytes = rom.subarray(start, end);
    if (u32(rom, o + 0x1c) & 0x01000000) {
      try {
        bytes = blzDecompress(bytes);
      } catch {
        continue;
      }
    }
    out.push({ id: u32(rom, o), ram: u32(rom, o + 4), bytes });
  }
  return out;
}

/**
 * Where a Black/White or Black 2/White 2 ROM (any language, a hack built on one) has its battle flag: the battle code's
 * bytes in exactly one of its overlays → { addr (the flag word's RAM address), at (the bytes' RAM address), bytes (what
 * stands there in a battle – this ROM's own), overlay, family }. null for any other game, or when the bytes aren't in
 * exactly one overlay, or another overlay that loads over that place holds the same bytes there (they would say
 * nothing). `rom`: the whole ROM (Uint8Array).
 */
export function gen5BattleCode(rom) {
  if (!rom || rom.length < 0x200) return null;
  const family = gen5CodeFamily(ascii(rom, 0x0c, 4));
  const sig = family && BATTLE_CODE5[family];
  if (!sig) return null;
  const ovls = ndsOverlaysAt(rom);
  const found = [];
  for (const o of ovls) for (const k of findAll(o.bytes, sig.bytes)) found.push({ o, k });
  if (found.length !== 1) return null;
  const { o, k } = found[0];
  const at = o.ram + k;
  const n = sig.bytes.length;
  if (at < 0x02000000 || at + n > 0x02400000) return null;
  // another overlay that loads over the same place (the field's, a menu's): its bytes there must differ
  for (const x of ovls) {
    if (x === o || at < x.ram || at + n > x.ram + x.bytes.length) continue;
    const b = x.bytes.subarray(at - x.ram, at - x.ram + n);
    if (sig.bytes.every((v, i) => b[i] === v)) return null;
  }
  return { addr: at + sig.flag, at, bytes: [...sig.bytes], overlay: o.id, family };
}

/** A battle code from the ROM data (JSON from the server) that the live reader can use, else null. */
export function validBattleCode5(c) {
  if (!c || !Number.isInteger(c.at) || !Array.isArray(c.bytes) || c.bytes.length < 8 || c.bytes.length > 64) return null;
  if (c.at < 0x02000000 || c.at + c.bytes.length > 0x02400000) return null;
  if (!c.bytes.every((b) => Number.isInteger(b) && b >= 0 && b <= 255)) return null;
  return c;
}
