// Input generator for the party5-rs port (rust-anything `domain.generator`).
// Prints `{"fn","args"}` lines: real Gen 5 party structs built with the original encryptPK4
// (valid checksums, every block order, torn battle stats, eggs), PartyCore RAM windows, catching
// demo teams, faint sequences and random bytes. Deterministic per RUST_ANYTHING_SEED.
/* global process */
import { encryptPK4 } from '../../../shared/gen4save.mjs';

const N = Number(process.env.RUST_ANYTHING_CASES ?? 180);
let seed = Number(process.env.RUST_ANYTHING_SEED ?? 1) >>> 0 || 1;
const rnd = () => {
  seed ^= seed << 13; seed >>>= 0;
  seed ^= seed >>> 17;
  seed ^= seed << 5; seed >>>= 0;
  return seed;
};
const hex = (u8) => Array.from(u8, (b) => b.toString(16).padStart(2, '0')).join('');
const bytes = (n) => Uint8Array.from({ length: n }, () => rnd() & 0xff);
const emit = (fn, args) => process.stdout.write(`${JSON.stringify({ fn, args })}\n`);

const w16 = (b, o, v) => { b[o] = v & 0xff; b[o + 1] = (v >> 8) & 0xff; };
const w32 = (b, o, v) => {
  b[o] = v & 0xff; b[o + 1] = (v >>> 8) & 0xff; b[o + 2] = (v >>> 16) & 0xff; b[o + 3] = v >>> 24;
};

// A decrypted Gen 5 party struct.
function makePlain(o = {}) {
  const b = new Uint8Array(220);
  w32(b, 0, o.pid ?? rnd());
  w16(b, 8, o.num ?? 1 + (rnd() % 649));
  w16(b, 10, o.item ?? (rnd() % 4 ? 0 : 1 + (rnd() % 100)));
  w16(b, 12, o.tid ?? (rnd() & 0xffff));
  w16(b, 14, o.sid ?? (rnd() & 0xffff));
  b[0x15] = o.ability ?? 1 + (rnd() % 164);
  for (let i = 0; i < 6; i++) b[0x18 + i] = o.evs?.[i] ?? (rnd() & 0xff);
  const moves = o.moves ?? [1 + (rnd() % 700), 1 + (rnd() % 700), 1 + (rnd() % 700), rnd() % 2 ? 0 : 1 + (rnd() % 700)];
  for (let i = 0; i < 4; i++) w16(b, 0x28 + i * 2, moves[i]);
  const ivs = o.ivs ?? Array.from({ length: 6 }, () => rnd() % 32);
  let ivWord = 0;
  for (let i = 0; i < 6; i++) ivWord |= ivs[i] << (5 * i);
  if (o.isEgg) ivWord |= 0x40000000;
  w32(b, 0x38, ivWord >>> 0);
  b[0x40] = ((o.form ?? (rnd() % 4 === 0 ? 1 + (rnd() % 6) : 0)) << 3) | (((o.genderBits ?? rnd() % 3) & 3) << 1);
  b[0x41] = o.nature ?? (rnd() % 25);
  if (o.hackTag) {
    b[0x43] = o.abilityHigh ?? 1 + (rnd() % 4);
    b[0x44] = 0x42; b[0x45] = 0x32; b[0x46] = 0x41; b[0x47] = 0x01;
  }
  const nick = o.nickname ?? `MON${String.fromCharCode(65 + (rnd() % 26))}`;
  for (let i = 0; i < 11; i++) w16(b, 0x48 + i * 2, i < nick.length ? nick.charCodeAt(i) : 0xffff);
  w16(b, 0x7e, o.eggLocation ?? (rnd() % 200));
  w16(b, 0x80, o.metLocation ?? (rnd() % 300));
  b[0x84] = o.metLevel ?? (1 + (rnd() % 100));
  b[0x88] = o.status ?? (rnd() % 6);
  b[0x8c] = o.level ?? (1 + (rnd() % 100));
  const maxHp = o.maxHp ?? (1 + (rnd() % 998));
  w16(b, 0x8e, o.hp ?? (rnd() % (maxHp + 1)));
  w16(b, 0x90, maxHp);
  for (let off = 0x92; off < 0x9c; off += 2) w16(b, off, rnd() % 999);
  return b;
}

/** The same struct as the game stores it (valid checksum, shuffled, encrypted). */
const makeMon = (o = {}) => encryptPK4(makePlain(o));

const hackMap = Array.from({ length: 701 }, (_, i) => (i <= 649 ? i : null));
hackMap[650] = 25;
const HACK = { shinyOdds: 8, sp5: { map: hackMap, fake: { 651: 1 }, max: 700, items: { 10: 'HackPotion' } } };
const TABLES = [null, null, null, { shinyOdds: 1 }, { shinyOdds: 100000 }, HACK];

const monObj = (o) => ({
  key: o.key, pid: o.pid ?? 1, species: o.species ?? 25, nickname: o.nickname ?? 'MON',
  isEgg: !!o.isEgg, item: o.item ?? 0, moves: o.moves ?? [1], metLocation: o.metLocation ?? 10,
  eggLocation: o.eggLocation ?? 0, metLevel: o.metLevel ?? 5, gender: o.gender ?? 'M',
  shiny: !!o.shiny, status: o.status ?? 0, level: o.level ?? 50, hp: o.hp ?? 10, maxHp: o.maxHp ?? 10,
  summary: { ivs: o.ivs ?? [1, 2, 3, 4, 5, 6], evs: [0, 0, 0, 0, 0, 0], ...(o.nature === undefined ? {} : { nature: o.nature }) },
});

const partyWindow = (mons, cap = 0) => {
  const w = new Uint8Array(8 + 220 * mons.length);
  w32(w, 0, cap);
  w32(w, 4, mons.length);
  mons.forEach((m, i) => w.set(m, 8 + i * 220));
  return w;
};

// gen5Status: the 0-5 status numbers, every other byte, and values bitwise coercion sees.
for (const status of [0, 1, 2, 3, 4, 5, 6, 7, 8, 0x40, 0x20, 0x10, 0x08, 255, 256, -1, 1000, 3.9]) {
  emit('gen5Status', [status]);
}

// parseMon5: encrypted party mons (all block orders, eggs, hacks, shinies, torn stats) + noise.
for (let i = 0; i < N; i++) {
  const kind = i % 10;
  if (kind === 9) {
    const size = [136, 220, 236][i % 3];
    emit('parseMon5', [hex(bytes(size)), TABLES[i % TABLES.length]]);
    continue;
  }
  if (kind === 7) {
    // The shiny case: pid and OT ID halves whose XOR is 0.
    const m = makeMon({ pid: 0x12345678, tid: 0x5678, sid: 0x1234 });
    emit('parseMon5', [hex(m), null]);
    continue;
  }
  const tables = TABLES[i % TABLES.length];
  const hack = tables === HACK && i % 4 === 0;
  const mon = makeMon({
    pid: (rnd() & ~(31 << 13)) | ((i % 32) << 13),
    num: hack ? [650, 651, 700][i % 3] : undefined,
    isEgg: kind === 3,
    hackTag: hack,
    status: i % 6,
    genderBits: i % 4,
    form: i % 3 === 2 ? 1 + (i % 6) : 0,
  });
  emit('parseMon5', [hex(mon), tables]);
}

// readParty5: whole PartyCore windows, duplicates, truncation and bad counts.
for (let i = 0; i < 24; i++) {
  const count = 1 + (i % 6);
  const mons = Array.from({ length: count }, () => makeMon({ pid: rnd() }));
  const win = partyWindow(mons, i % 2 ? 6 : 0);
  if (i === 5) {
    // The same PID twice with different data: a misread.
    const a = makeMon({ pid: 7 });
    const b = makeMon({ pid: 7, num: 200 });
    emit('readParty5', [hex(partyWindow([a, b])), null]);
    continue;
  }
  if (i === 6) {
    // The same PID twice, byte for byte: a clone the reader keeps.
    const a = makeMon({ pid: 9 });
    emit('readParty5', [hex(partyWindow([a, a])), null]);
    continue;
  }
  if (i === 7) {
    emit('readParty5', [hex(win.subarray(0, win.length - 2)), null]);
    continue;
  }
  if (i === 8) {
    const bad = partyWindow(mons);
    w32(bad, 4, 7);
    emit('readParty5', [hex(bad), null]);
    continue;
  }
  emit('readParty5', [hex(win), TABLES[i % TABLES.length]]);
}

// scanParty5: a RAM window with PartyCores buried in noise.
for (let i = 0; i < 14; i++) {
  const ram = bytes(1024);
  const mons = Array.from({ length: 1 + (i % 4) }, () => makeMon({ pid: rnd() }));
  const at = i % 2 ? 8 : 24;
  w32(ram, at, i % 3 === 0 ? 0 : 6);
  w32(ram, at + 4, mons.length);
  mons.forEach((m, k) => ram.set(m, at + 8 + k * 220));
  emit('scanParty5', [hex(ram), i % 5 === 0 ? HACK : null, [1, 2, 8, 64][i % 4]]);
}

// ownedCopy5: the party core and the trainer block behind it.
for (let i = 0; i < 12; i++) {
  const win = new Uint8Array(0x618);
  const own = i % 3 !== 2;
  const tid = 1000 + i;
  const sid = 2000 + i;
  const mons = Array.from({ length: 1 + (i % 3) }, () => makeMon({ tid, sid, pid: rnd() }));
  w32(win, 0, 0);
  w32(win, 4, mons.length);
  mons.forEach((m, k) => win.set(m, 8 + k * 220));
  if (i === 3) {
    // A party with no key of the trainer behind it.
    w16(win, 0x614, tid + 1);
    w16(win, 0x616, sid);
  } else if (own) {
    w16(win, 0x614, tid);
    w16(win, 0x616, sid);
  }
  const cut = i === 4 ? win.subarray(0, 0x615) : win;
  emit('ownedCopy5', [hex(cut), null]);
}

// playerParty5: teams read last, the trainer found, and a catching demo.
const demo = { tutor: [572, 506], wild: [504, 506, 509] };
for (let i = 0; i < 12; i++) {
  const trainer = i % 4 === 0 ? null : '1000-2000';
  const lastKeys = i % 3 === 0 ? ['00000001-1000-2000'] : null;
  let party;
  if (i % 4 === 1) party = [monObj({ key: '00000002-1000-2000', species: 504, level: 2 })];
  else if (i % 4 === 2) party = [monObj({ key: '00000003-1-1', species: 572, level: 5 })];
  else party = [monObj({ key: '00000001-1000-2000', species: 25, level: 9 }), monObj({ key: '00000004-1000-2000', species: 26, level: 10 })];
  emit('playerParty5', [party, { lastKeys, trainer, demo }]);
}

// confirmFaints: first read at 0, second read, held battles, already-down and maxHp 0.
const faintCases = [
  [[monObj({ key: 'k1', hp: 0, maxHp: 20 }), monObj({ key: 'k2', hp: 10, maxHp: 30 })], { hp: { k1: 15, k2: 10 }, zero: [] }, false],
  [[monObj({ key: 'k1', hp: 0, maxHp: 20 })], { hp: { k1: 15 }, zero: ['k1'] }, false],
  [[monObj({ key: 'k1', hp: 0, maxHp: 20 })], { hp: { k1: 15 }, zero: ['k1'] }, true],
  [[monObj({ key: 'k1', hp: 0, maxHp: 20 })], { hp: { k1: 15 }, zero: [] }, true],
  [[monObj({ key: 'k1', hp: 0, maxHp: 20 })], { hp: { k1: 0 }, zero: [] }, false],
  [[monObj({ key: 'k1', hp: 0, maxHp: 0 })], { hp: { k1: 5 }, zero: [] }, false],
  [[monObj({ key: 'k1', hp: 0, maxHp: 20 }), monObj({ key: 'k2', hp: 0, maxHp: 20 })], { hp: { k1: 5, k2: 7 }, zero: ['k2'] }, false],
  [[monObj({ key: 'k1', hp: 0, maxHp: 10 })], { hp: { k1: 12 }, zero: [] }, false],
];
for (const [party, prev, held] of faintCases) emit('confirmFaints', [party, prev, held]);
for (let i = 0; i < 8; i++) {
  const key = `r${i}`;
  const party = [monObj({ key, hp: i % 2 ? 0 : 4, maxHp: 40 })];
  emit('confirmFaints', [party, { hp: { [key]: [0, 4, 40][i % 3] }, zero: i % 3 === 2 ? [key] : [] }, i % 2 === 0]);
}
