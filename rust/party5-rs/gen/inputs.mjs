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

// A decrypted Gen 5 party struct (`size` 136 for a stored/boxed one, 220 for a party one).
function makePlain(o = {}) {
  const b = new Uint8Array(o.size ?? 220);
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

// parseMon5: a real boxed (136-byte) and a full (236-byte) party struct: the battle-stats fields
// past a boxed struct's end read as JS `undefined`/0 (level `undefined`, hp/maxHp 0, status 0).
for (const size of [136, 236]) {
  for (let i = 0; i < 4; i++) {
    const plain = makePlain({ size, pid: 0x2a000000 + i * 13 + size, num: [25, 1, 650, 26][i], item: i, tid: 7, sid: 9 });
    emit('parseMon5', [hex(encryptPK4(plain)), i === 2 ? HACK : null]);
  }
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

// keyClones: a cloning glitch is two Pokémon for good; a swap in the party menu looks the same for a
// poll. Each call gets the state the poll before it leaves behind.
const cloneBase = {
  key: '0000002a-1-2', pid: 42, species: 25, metLocation: 10, metLevel: 5, eggLocation: 0,
  isEgg: false, gender: 'M', shiny: false, ivs: [11, 12, 13, 14, 15, 16], nature: 3,
  hp: 10, maxHp: 20, level: 8, status: 0, item: 0, moves: [1, 2, 3], nickname: 'A',
};
const cloneOf = (o = {}) => monObj({
  key: cloneBase.key, pid: cloneBase.pid, species: o.species ?? cloneBase.species,
  metLocation: cloneBase.metLocation, metLevel: cloneBase.metLevel, eggLocation: cloneBase.eggLocation,
  isEgg: cloneBase.isEgg, gender: cloneBase.gender, shiny: cloneBase.shiny,
  ivs: cloneBase.ivs, nature: cloneBase.nature, hp: o.hp ?? cloneBase.hp,
  maxHp: o.maxHp ?? cloneBase.maxHp, level: o.level ?? cloneBase.level, status: o.status ?? cloneBase.status,
  item: o.item ?? cloneBase.item, moves: o.moves ?? cloneBase.moves, nickname: o.nickname ?? cloneBase.nickname,
});
const fpOf = (m) => ({ hp: m.hp, maxHp: m.maxHp, level: m.level, status: m.status, item: m.item, moves: m.moves.join(','), nickname: m.nickname });
const reading = (m, key, at) => ({ key, at, fp: fpOf(m) });
const noClones = () => ({ clones: {}, clonesPending: {} });

{
  const k = cloneBase.key;
  const one = cloneOf({ hp: 10 });
  const two = cloneOf({ hp: 10 });
  const dead = cloneOf({ hp: 0 });
  const alive = { clones: { [k]: [reading(two, k, 0), reading(two, `${k}~2`, 1)] }, clonesPending: {} };
  // A cloning glitch: the team read once, then the clone appears (a poll is held), then it is two.
  emit('keyClones', [[one], noClones()]);
  emit('keyClones', [[one, two], noClones()]);
  emit('keyClones', [[one, two], { clones: {}, clonesPending: { [k]: 2 } }]);
  // One clone faints: its own key keeps the 0 HP, the other stays alive.
  emit('keyClones', [[dead, two], alive]);
  emit('keyClones', [[two, dead], alive]);
}
{
  const k = cloneBase.key;
  const low = cloneOf({ hp: 5 });
  const high = cloneOf({ hp: 10 });
  const prior = { clones: { [k]: [reading(low, k, 0), reading(high, `${k}~2`, 1)] }, clonesPending: {} };
  // The team is reordered: the keys follow the readings they match, not the slots.
  emit('keyClones', [[high, low], prior]);
  emit('keyClones', [[low, high], prior]);
  // Three of them: the new one waits one poll, then gets `~3`.
  const third = cloneOf({ hp: 10 });
  const two = { clones: { [k]: [reading(low, k, 0), reading(high, `${k}~2`, 1)] }, clonesPending: {} };
  emit('keyClones', [[low, high, third], two]);
  emit('keyClones', [[low, high, third], { clones: two.clones, clonesPending: { [k]: 3 } }]);
  // One of three left, and a prior reading with more keys than the party has now.
  emit('keyClones', [[high], two]);
  const three = { clones: { [k]: [reading(low, k, 0), reading(high, `${k}~2`, 1), reading(third, `${k}~3`, 2)] }, clonesPending: {} };
  emit('keyClones', [[third, low], three]);
  // Four at once (past the pending bound): keyed apart now.
  const four = [0, 1, 2, 3].map(() => cloneOf({ hp: 10 }));
  emit('keyClones', [four, { clones: {}, clonesPending: { [k]: 4 } }]);
  // Clones that play differently: each keeps the key whose last reading it matches.
  const a = cloneOf({ hp: 10, moves: [1, 2, 3], nickname: 'A' });
  const b = cloneOf({ hp: 10, moves: [4, 5, 6], nickname: 'B' });
  const played = { clones: { [k]: [reading(b, k, 0), reading(a, `${k}~2`, 1)] }, clonesPending: {} };
  emit('keyClones', [[a, b], played]);
  // A duplicate PID whose lasting fields differ is no clone: two keys of their own, nothing renamed.
  const sibling = cloneOf({ hp: 10, species: 26 });
  emit('keyClones', [[cloneOf({ hp: 10 }), sibling], noClones()]);
  // Empty team, and the first poll (`null` state).
  emit('keyClones', [[], null]);
  emit('keyClones', [[cloneOf({})], null]);
}

// T8 probes: a falsy key, a falsy trainer, a non-object party member, fractional species.
emit('confirmFaints', [[{ key: '', hp: 0, maxHp: 20 }], { hp: {}, zero: [] }, false]);
emit('playerParty5', [[{ key: 'a', species: 25, level: 8 }], { lastKeys: null, trainer: '', demo: null }]);
emit('playerParty5', [[null], { lastKeys: [], trainer: null, demo: null }]);
const fractional = Array(27).fill(null);
fractional[25] = 25.5;
fractional[26] = 26.5;
emit('readParty5', [hex(partyWindow([makeMon({ pid: 1, num: 25 }), makeMon({ pid: 1, num: 26 })])), { sp5: { max: 26, map: fractional } }]);

// settled: a known mon's level/maxHp change waits for a second read; HP and new mons show at once.
const stat = (key, level, maxHp, hp = maxHp) => monObj({ key, species: 25, level, maxHp, hp });
const settledCases = [
  // first read: nothing is known yet
  [[stat('a', 11, 33)], { stats: null, pending: null }],
  // unchanged
  [[stat('a', 11, 33)], { stats: [['a', '11:33']], pending: null }],
  // a level-up waits for the next read, then counts
  [[stat('a', 12, 33)], { stats: [['a', '11:33']], pending: null }],
  [[stat('a', 12, 33)], { stats: [['a', '11:33']], pending: 'a,12:33' }],
  // a pending signature that doesn't match is a new change: wait again
  [[stat('a', 12, 33)], { stats: [['a', '11:33']], pending: 'a,12:34' }],
  // HP is not part of the signature: at once, and no signature is touched
  [[stat('a', 11, 33, 10)], { stats: [['a', '11:33']], pending: null }],
  // maxHp alone waits too
  [[stat('a', 11, 34)], { stats: [['a', '11:33']], pending: null }],
  // the signature follows the party order
  [[stat('a', 11, 33), stat('b', 7, 22)], { stats: [['a', '11:33'], ['b', '7:22']], pending: null }],
  [[stat('b', 7, 22), stat('a', 11, 33)], { stats: [['a', '11:33'], ['b', '7:22']], pending: null }],
  [[stat('b', 8, 22), stat('a', 11, 33)], { stats: [['a', '11:33'], ['b', '7:22']], pending: null }],
  // an empty stored map, and a team that lost a mon (only a known key can wait)
  [[stat('a', 11, 33)], { stats: [], pending: null }],
  [[], { stats: [['a', '11:33']], pending: null }],
  [[], { stats: null, pending: null }],
  // the same key twice: the last reading is the one that counts
  [[stat('a', 11, 33), stat('a', 12, 33)], { stats: [['a', '11:33']], pending: null }],
];
for (const [party, prev] of settledCases) emit('settled', [party, prev]);

// S2: the hack's item names come as an array indexed by item number (names::species_table), as well
// as an object; the lookup is `S.items?.[item]` with JS truthiness (holes, empty strings and past
// the end name nothing).
const arrayItems = ['None', 'Master Ball', 'Ultra Ball', 'Great Ball', 'Poké Ball', '', null, 'Silph Scope'];
const ARRAY_ITEMS = { shinyOdds: 8, sp5: { map: hackMap, fake: { 651: 1 }, max: 700, items: arrayItems } };
const sparseItems = [];
sparseItems[5] = 'Sparse Potion';
const SPARSE_ITEMS = { shinyOdds: 8, sp5: { map: hackMap, fake: { 651: 1 }, max: 700, items: sparseItems } };
for (const [item, tables] of [
  [1, HACK], [1, ARRAY_ITEMS], [4, ARRAY_ITEMS], [5, ARRAY_ITEMS], [6, ARRAY_ITEMS],
  [7, ARRAY_ITEMS], [8, ARRAY_ITEMS], [0, ARRAY_ITEMS], [4, SPARSE_ITEMS], [5, SPARSE_ITEMS],
]) {
  emit('parseMon5', [hex(makeMon({ pid: 0x2b000000 + item, num: 1, item, ability: 1 })), tables]);
}
// The guard refuses shapes the port does not take: an items list that is neither object nor array,
// and a maxAbility that is no number.
emit('parseMon5', [hex(makeMon({ pid: 0x2b000010, num: 1, item: 1 })), { sp5: { map: hackMap, max: 700, items: 5 } }]);
emit('parseMon5', [hex(makeMon({ pid: 0x2b000011, num: 1, item: 1 })), { maxAbility: '413', sp5: { map: hackMap, max: 700 } }]);

// S3: the ability cap is the table input `maxAbility` (default 298, souldew's value); a hack
// ability past 298 has its high byte at +0x43 and the "B2A"+version 1 tag at +0x44..+0x47.
const HACK_MAX = { shinyOdds: 8, maxAbility: 413, sp5: HACK.sp5 };
const abilityMon = (low, high, tag = true) => hex(makeMon({
  pid: 0x2c000000 + low + high * 256, num: 1, item: 0, ability: low, hackTag: tag, abilityHigh: high,
}));
for (const [tables, low, high, tag] of [
  [HACK, 0x2b, 1, true], // 299, default cap 298: dropped
  [{ shinyOdds: 8, maxAbility: 298, sp5: HACK.sp5 }, 0x2b, 1, true],
  [HACK_MAX, 0x2b, 1, true], // 299 <= 413: kept
  [HACK_MAX, 0x2b, 1, false], // no tag: only the low byte 43 counts
  [HACK_MAX, 0x9d, 1, true], // 413, the ROM's top ability
  [HACK_MAX, 0x2c, 1, true], // 300
  [{ shinyOdds: 8, maxAbility: 300, sp5: HACK.sp5 }, 0x2b, 1, true],
  [{ shinyOdds: 8, maxAbility: 300, sp5: HACK.sp5 }, 0x9d, 1, true],
  [{ shinyOdds: 8, maxAbility: 500, sp5: HACK.sp5 }, 0x9d, 1, true],
  [{ shinyOdds: 8, maxAbility: 0, sp5: HACK.sp5 }, 0x2b, 1, true], // 0: the retail 164 branch
  [{ shinyOdds: 8, maxAbility: null, sp5: HACK.sp5 }, 0x2b, 1, true], // null: default 298
]) {
  emit('parseMon5', [abilityMon(low, high, tag), tables]);
}
