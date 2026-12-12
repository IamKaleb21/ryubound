/* global URL, console */
// Builds the small synthetic NDS images the battle5-rs recording points at: each one is a header, an
// ARM9 overlay table and the overlay files it names, so `gen5BattleCode` walks the same code it would
// over a real ROM (a 512 MB ROM has no place in a recorded case). Deterministic; run from the crate
// folder: `node gen/fixtures.mjs`.
import { mkdirSync, writeFileSync } from 'node:fs';
import { blzCompressTo } from '../../../shared/nds.mjs';

// `BATTLE_CODE5` (shared/live/battle5.mjs): the battle code's Thumb bytes.
const BW = [0x00, 0x21, 0x21, 0x54, 0x92, 0x30, 0x21, 0x54, 0x01, 0x20, 0x28, 0x60, 0x75, 0x4e, 0x70, 0x1e];
const B2W2 = [0x30, 0x1c, 0xfc, 0x30, 0x03, 0x60, 0x20, 0x1f, 0x32, 0x50, 0x10, 0x1c, 0x00, 0x21, 0x03, 0x22, 0x00, 0x23, 0x00, 0x24];

const w32 = (b, o, v) => {
  b[o] = v & 0xff;
  b[o + 1] = (v >>> 8) & 0xff;
  b[o + 2] = (v >>> 16) & 0xff;
  b[o + 3] = (v >>> 24) & 0xff;
};

/** An overlay's bytes: filler with the battle code at `at`. */
function overlay(sig, at) {
  const bytes = new Uint8Array(at + sig.length + 0x20);
  for (let i = 0; i < bytes.length; i++) bytes[i] = (i * 7) & 0x0f;
  bytes.set(sig, at);
  return bytes;
}

/** A packed copy of `raw` (`blzCompressTo` keeps a prefix and packs the rest back to front). */
function packed(raw) {
  for (let size = raw.length - 16; size > 8; size -= 8) {
    const out = blzCompressTo(raw, size, 0);
    if (out) return out;
  }
  throw new Error('cannot pack the overlay');
}

/**
 * A minimal ROM: 0x200-byte header, overlay table at 0x400, FAT at 0x600, overlay files from 0x800.
 * `overlays` are `{ id, ram, bytes, compressed }`.
 */
function rom({ code, overlays }) {
  const table = 0x400;
  const fat = 0x600;
  const files = 0x800;
  let cursor = files;
  const placed = overlays.map((o) => {
    const data = o.compressed ? packed(o.bytes) : o.bytes;
    const at = { data, start: cursor, end: cursor + data.length };
    cursor = (cursor + data.length + 3) & ~3;
    return { ...o, ...at };
  });
  const out = new Uint8Array(cursor);
  out.set([...code].map((c) => c.charCodeAt(0)), 0x0c);
  w32(out, 0x48, fat);
  w32(out, 0x4c, Math.max(8, overlays.length * 8));
  w32(out, 0x50, table);
  w32(out, 0x54, Math.max(32, overlays.length * 32));
  placed.forEach((o, i) => {
    const entry = table + i * 32;
    w32(out, entry, o.id);
    w32(out, entry + 4, o.ram);
    w32(out, entry + 8, o.bytes.length);
    w32(out, entry + 0x18, i);
    w32(out, entry + 0x1c, o.compressed ? 0x01000000 : 0);
    w32(out, fat + i * 8, o.start);
    w32(out, fat + i * 8 + 4, o.end);
    out.set(o.data, o.start);
  });
  return out;
}

const b2w2Overlay = (at) => overlay(B2W2, at);
const fixtures = {
  // The bytes in one overlay, stored plain and packed: same answer both ways.
  'b2w2-plain.nds': rom({ code: 'IREO', overlays: [{ id: 167, ram: 0x021998c0, bytes: b2w2Overlay(0x40) }] }),
  'b2w2-blz.nds': rom({ code: 'IREO', overlays: [{ id: 167, ram: 0x021998c0, bytes: b2w2Overlay(0x40), compressed: true }] }),
  // Black/White: its own code (flag offset 0), overlay 93.
  'bw-plain.nds': rom({ code: 'IRBO', overlays: [{ id: 93, ram: 0x021b6100, bytes: overlay(BW, 0x10) }] }),
  // Boundless Black 2's own game code: read as Black 2 (`baseCodeOf`).
  'boundless-code.nds': rom({ code: 'IMWE', overlays: [{ id: 167, ram: 0x021998c0, bytes: b2w2Overlay(0x40) }] }),
  // The code in two overlays: no single answer.
  'two-places.nds': rom({
    code: 'IREO',
    overlays: [
      { id: 167, ram: 0x021998c0, bytes: b2w2Overlay(0x40) },
      { id: 168, ram: 0x021dda60, bytes: b2w2Overlay(0x10) },
    ],
  }),
  // A packed overlay whose footer is broken is skipped; the plain one still answers.
  'bad-blz.nds': rom({
    code: 'IREO',
    overlays: [
      { id: 166, ram: 0x0219ce80, bytes: (() => {
        const bad = packed(b2w2Overlay(0x40));
        bad.fill(0xff, bad.length - 8, bad.length - 5); // enc = 0xFFFFFF > the file: bad BLZ footer
        return bad;
      })(), compressed: false },
      { id: 167, ram: 0x021998c0, bytes: b2w2Overlay(0x40) },
    ],
  }),
  // Another game: no family, whatever the overlays hold.
  'other-game.nds': rom({ code: 'ABCD', overlays: [{ id: 1, ram: 0x021998c0, bytes: b2w2Overlay(0x40) }] }),
  // Not a ROM at all.
  'tiny.nds': new Uint8Array(100),
  // The bytes below main RAM: unreadable in a battle, so no flag.
  'out-of-ram.nds': rom({ code: 'IREO', overlays: [{ id: 167, ram: 0x01f00000, bytes: b2w2Overlay(0x40) }] }),
  // A valid ROM whose overlays don't hold the battle code.
  'no-answer.nds': rom({ code: 'IREO', overlays: [{ id: 167, ram: 0x021998c0, bytes: overlay([0xde, 0xad], 0x40) }] }),
  // A table that runs past the end of the file.
  'bad-header.nds': (() => {
    const out = rom({ code: 'IREO', overlays: [{ id: 167, ram: 0x021998c0, bytes: b2w2Overlay(0x40) }] });
    w32(out, 0x50, 0x7fff_fff0);
    return out;
  })(),
};

mkdirSync(new URL('./fixtures/', import.meta.url), { recursive: true });
for (const [name, bytes] of Object.entries(fixtures)) {
  writeFileSync(new URL(`./fixtures/${name}`, import.meta.url), bytes);
  console.log(`${name}: ${bytes.length} bytes`);
}
