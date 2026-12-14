/* global process, Buffer */
// Inputs for the battle-g5-rs recording (rust-anything `domain.generator`): real Gen 5 battle scenes
// built in a synthetic main-RAM window — the battle's own structs with their `pp` pointers into the
// party copies, the two battle-order pointer arrays, the copies' PIDs — plus decoded party copies and
// party lists. Every address and stat is seeded, so held-out inputs differ from the recording's.
const BASE = 0x0220_0000;
const COPY = 0x0220_1800;
const STRUCT_AT = 0x0220_0100;
const ARRAYS_AT = 0x0220_0800;
const WIN = 0x2000;

const N = Number(process.env.RUST_ANYTHING_CASES ?? 120);
let seed = Number(process.env.RUST_ANYTHING_SEED ?? 1) >>> 0 || 1;
const rnd = () => {
  seed ^= seed << 13; seed >>>= 0;
  seed ^= seed >>> 17;
  seed ^= seed << 5; seed >>>= 0;
  return seed;
};
const pick = (list) => list[rnd() % list.length];
const emit = (fn, args) => process.stdout.write(`${JSON.stringify({ fn, args })}\n`);
const hex = (b) => Buffer.from(b).toString('hex');

const w16 = (b, o, v) => { b[o] = v & 0xff; b[o + 1] = (v >> 8) & 0xff; };
const w32 = (b, o, v) => {
  b[o] = v & 0xff; b[o + 1] = (v >>> 8) & 0xff; b[o + 2] = (v >>> 16) & 0xff; b[o + 3] = (v >>> 24) & 0xff;
};

let nextPid = 0x2a00_0001;
const pid = () => (nextPid += (rnd() & 0xffff) + 1);
const mon = (o = {}) => ({
  key: o.key ?? `${(o.pid ?? 1).toString(16).padStart(8, '0')}-12345-54321`,
  pid: o.pid ?? 1,
  species: o.species ?? 25,
  isEgg: !!o.isEgg,
  moves: o.moves ?? [85, 86, 0, 0],
  gender: o.gender ?? pick(['M', 'F', '-']),
  shiny: !!o.shiny,
  status: o.status ?? 0,
  level: o.level ?? 5 + (rnd() % 95),
  hp: o.hp ?? 10 + (rnd() % 90),
  maxHp: o.maxHp ?? 100,
  ...(o.form ? { form: o.form } : {}),
});

function heap() { return new Uint8Array(WIN); }

/** One battle struct at `a`, its `pp` pointer at `a - 0x0c` into copy slot `idx`. */
function putStruct(ram, a, m, copy, idx, o = {}) {
  const r = a - BASE;
  const pp = copy + 8 + 220 * idx;
  w16(ram, r, o.species ?? m.species);
  w16(ram, r + 2, o.maxHp ?? m.maxHp);
  w16(ram, r + 4, o.hp ?? m.hp);
  ram[r + 12] = o.level ?? m.level;
  w32(ram, r - 0x0c, o.pp ?? pp);
  for (const k of o.sick ?? []) w32(ram, r + 0x10 + k * 4, 1);
  w32(ram, (o.pp ?? pp) - BASE, o.pid ?? m.pid);
}

/** A pointer array (each struct's `pp` word, 0x0c before its species) at `at`. */
function putOrder(ram, at, ptrs) {
  ptrs.forEach((p, k) => w32(ram, at - BASE + k * 4, p));
}

const structPtr = (a) => a - 0x0c;

// ---------------------------------------------------------------- battle5Status
for (const sick of [[], [1], [2], [3], [4], [5], [1, 2], [3, 4, 5]]) {
  const b = new Uint8Array(0x34);
  for (const k of sick) w32(b, 0x10 + 0x0c + k * 4, 1);
  emit('battle5Status', [hex(b)]);
}
emit('battle5Status', [hex(new Uint8Array(0))]);
emit('battle5Status', [hex(new Uint8Array(8))]);

// ---------------------------------------------------------------- battle5Structs
{
  // Both sides' structs, one per mon, two copies of the first mon's struct.
  const ram = heap();
  const ours = mon({ pid: pid(), species: 500, hp: 60, maxHp: 60, level: 30 });
  const foe = mon({ pid: pid(), species: 504, hp: 12, maxHp: 30, level: 8 });
  putStruct(ram, STRUCT_AT, ours, COPY, 0);
  putStruct(ram, STRUCT_AT + 0x40, foe, COPY, 2);
  putStruct(ram, STRUCT_AT + 0x80, ours, COPY, 0);
  emit('battle5Structs', [
    hex(ram), BASE, [ours, foe], [[COPY, 3]], null, true,
  ]);
  // A cache hit: no scan, the cached address still reads.
  emit('battle5Structs', [
    hex(ram), BASE, [ours], [[COPY, 3]], { byPid: [[ours.pid, [STRUCT_AT]]] }, false,
  ]);
  // The cached struct is gone and the scan is not allowed: nothing.
  emit('battle5Structs', [
    hex(heap()), BASE, [ours], [[COPY, 3]], { byPid: [[ours.pid, [STRUCT_AT]]] }, false,
  ]);
  // ... with the scan allowed, the moved struct is found.
  const moved = heap();
  putStruct(moved, STRUCT_AT + 0x200, ours, COPY, 1);
  emit('battle5Structs', [
    hex(moved), BASE, [ours], [[COPY, 3]], { byPid: [[ours.pid, [STRUCT_AT]]] }, true,
  ]);
  // Status words: one condition, two conditions (no status), none.
  const statuses = heap();
  putStruct(statuses, STRUCT_AT, foe, COPY, 0, { sick: [2] });
  emit('battle5Structs', [hex(statuses), BASE, [foe], [[COPY, 1]], null, true]);
  const sick2 = heap();
  putStruct(sick2, STRUCT_AT, foe, COPY, 0, { sick: [1, 4] });
  emit('battle5Structs', [hex(sick2), BASE, [foe], [[COPY, 1]], null, true]);
  // A struct that disagrees with the mon: HP > max HP, level 0, max HP 0, wrong pid, species.
  for (const field of ['hp', 'level', 'maxHp', 'pid', 'species']) {
    const bad = heap();
    const o = { hp: 33 };
    if (field === 'level') o.level = 0;
    if (field === 'maxHp') o.maxHp = 0;
    if (field === 'pid') o.pid = foe.pid + 1;
    if (field === 'species') o.species = foe.species + 1;
    if (field === 'hp') o.hp = (o.maxHp ?? foe.maxHp) + 1;
    putStruct(bad, STRUCT_AT, foe, COPY, 0, o);
    emit('battle5Structs', [hex(bad), BASE, [foe], [[COPY, 1]], null, true]);
  }
  // The `pp` pointer does not lead into a copy (wrong count, unaligned, another region).
  const outside = heap();
  putStruct(outside, STRUCT_AT, foe, COPY, 0, { pp: COPY + 9 });
  emit('battle5Structs', [hex(outside), BASE, [foe], [[COPY, 1]], null, true]);
  emit('battle5Structs', [hex(outside), BASE, [foe], [[COPY + 0x100, 1]], null, true]);
  // No copies: no scan.
  const noCopies = heap();
  putStruct(noCopies, STRUCT_AT, foe, COPY, 0);
  emit('battle5Structs', [hex(noCopies), BASE, [foe], [], null, true]);
  // A bench mon has no struct.
  const bench = heap();
  putStruct(bench, STRUCT_AT, ours, COPY, 0);
  emit('battle5Structs', [hex(bench), BASE, [ours, foe], [[COPY, 3]], null, true]);
}

// ---------------------------------------------------------------- battle5Enemy
const P = (o = {}) => mon({ pid: 0x1000 + (rnd() & 0xffff), ...o });
{
  const a = P({ species: 25, hp: 30, maxHp: 40, key: '11111111-12345-54321' });
  const b = P({ species: 26, hp: 40, maxHp: 40, key: '22222222-12345-54321' });
  const foe = mon({ pid: 0x9001, species: 504, level: 8, hp: 12, maxHp: 30, key: '00009001-12345-54321' });
  const liveA = { ...a, hp: 21 };
  // A wild battle: our live copy (HP changed) and the opponent's.
  emit('battle5Enemy', [[a, b], [{ addr: 0x3000, mons: [liveA, b] }, { addr: 0x4000, mons: [foe] }], null, true]);
  // A trainer: three opponents; two copies of the same team, the lower total HP wins.
  const t1 = mon({ pid: 0x9002, species: 504, level: 8, hp: 10, maxHp: 30 });
  const t2 = mon({ pid: 0x9003, species: 506, level: 9, hp: 20, maxHp: 30 });
  const t3 = mon({ pid: 0x9004, species: 509, level: 10, hp: 30, maxHp: 30 });
  emit('battle5Enemy', [[a, b], [
    { addr: 0x4000, mons: [t1, t2, t3] },
    { addr: 0x5000, mons: [{ ...t1, hp: 5 }, t2, t3] },
    { addr: 0x3000, mons: [liveA, b] },
  ], null, true]);
  // A lone demo copy (-0-0) next to a real opponent: the real one.
  const demoLone = mon({ pid: 0x9100, species: 504, level: 2, hp: 3, maxHp: 12, key: '00009100-0-0' });
  emit('battle5Enemy', [[a], [
    { addr: 0x4000, mons: [demoLone] },
    { addr: 0x5000, mons: [foe] },
  ], null, true]);
  // A stale copy is skipped; seen marks it changed (rank 2).
  const staleKey = `${0x4000}#${foe.pid}:${foe.hp}`;
  emit('battle5Enemy', [[a], [
    { addr: 0x3000, mons: [liveA] },
    { addr: 0x4000, mons: [foe] },
  ], { seen: [[0x3000, '0x3000#1']], stale: [staleKey] }, true]);
  // The catching demo: a tutor's Lv.5 starter and the Lv.2 wild Pokémon, no copy of ours.
  const tutor = mon({ pid: 0xa001, species: 572, level: 5, hp: 20, maxHp: 20, key: '0000a001-0-0' });
  const wild = mon({ pid: 0xa002, species: 504, level: 2, hp: 8, maxHp: 12, key: '0000a002-0-0' });
  emit('battle5Enemy', [[a], [{ addr: 0x4000, mons: [tutor] }, { addr: 0x5000, mons: [wild] }], null, true]);
  // ... with a live copy of ours, no demo.
  emit('battle5Enemy', [[a], [
    { addr: 0x3000, mons: [{ ...a, hp: 29 }] },
    { addr: 0x4000, mons: [tutor] },
    { addr: 0x5000, mons: [wild] },
  ], null, true]);
  // ... with a third foreign copy, no demo.
  const extra = mon({ pid: 0xa003, species: 506, level: 5, hp: 20, maxHp: 20 });
  emit('battle5Enemy', [[a], [
    { addr: 0x4000, mons: [tutor] },
    { addr: 0x5000, mons: [wild] },
    { addr: 0x6000, mons: [extra] },
  ], null, true]);
  // No opponent at all, and a copy with some of ours and some not (never the opponent).
  emit('battle5Enemy', [[a], [{ addr: 0x3000, mons: [a] }], null, true]);
  emit('battle5Enemy', [[a], [{ addr: 0x3000, mons: [a, foe] }], null, true]);
  // Two copies of ours: the changed one outranks the frozen one.
  emit('battle5Enemy', [[a, b], [
    { addr: 0x3000, mons: [a, b] },
    { addr: 0x4000, mons: [{ ...a, hp: 19 }, b] },
  ], { seen: [[0x3000, '0x3000#1']] }, true]);
}

// ---------------------------------------------------------------- battle5Fight
function scene(o = {}) {
  const ram = heap();
  const party = o.party ?? [mon({ pid: 0x7001, species: 500, hp: 60, maxHp: 60, level: 30 })];
  const enemy = o.enemy ?? [mon({ pid: 0x8001, species: 504, hp: 12, maxHp: 30, level: 8 })];
  const mine = o.mine ?? party;
  const copies = [[COPY, party.length + enemy.length]];
  const structs = [];
  const G5BITS = [0, 0x40, 1, 0x20, 0x10, 0x08];
  const addStruct = (m, idx, so = {}) => {
    const at = STRUCT_AT + structs.length * 0x40;
    const sick = so.sick ?? [];
    const status = so.status !== undefined
      ? so.status
      : sick.length > 1 ? null : (G5BITS[sick[0] || 0] ?? 0);
    putStruct(ram, at, m, COPY, idx, { hp: so.hp ?? m.hp, maxHp: so.maxHp ?? m.maxHp, sick });
    structs.push([m.pid, {
      hp: so.hp ?? m.hp, maxHp: so.maxHp ?? m.maxHp,
      status, addrs: so.addrs ?? [at],
    }]);
    return at;
  };
  party.forEach((m, i) => { if (!(o.noStructs ?? []).includes(i)) addStruct(m, i, o.partyStats?.[i] ?? {}); });
  enemy.forEach((m, i) => {
    if (!(o.noFoeStructs ?? []).includes(i)) addStruct(m, party.length + i, o.foeStats?.[i] ?? {});
  });
  if (o.orders?.party) {
    putOrder(ram, ARRAYS_AT, o.orders.party.map((i) => structPtr(STRUCT_AT + i * 0x40)));
  }
  if (o.orders?.foe) {
    putOrder(ram, ARRAYS_AT + 0x40, o.orders.foe.map((i) => structPtr(STRUCT_AT + (party.length + i) * 0x40)));
  }
  return {
    heap: hex(ram), party, enemy, mine, copies, structs,
    prev: o.prev ?? null, scan: o.scan ?? true,
  };
}

const runFight = (s) => emit('battle5Fight', [
  s.heap, BASE, s.party, s.enemy, s.mine, s.copies, s.structs, s.prev, s.scan,
]);

// A wild 1v1: foe HP from its struct, our lead out, HP folded.
{
  const h = P({ species: 500, hp: 60, maxHp: 60, level: 30 });
  const f = mon({ pid: 0x8002, species: 504, hp: 30, maxHp: 30, level: 8, key: '00008002-12345-54321' });
  runFight(scene({
    party: [h], enemy: [f], mine: [h],
    foeStats: [{ hp: 11 }],
    orders: { party: [0], foe: [0] },
  }));
}
// A trainer: the battle order puts the second opponent out; a switched-in lead for us.
{
  const p1 = P({ species: 500, hp: 60, maxHp: 60, level: 30 });
  const p2 = P({ species: 501, hp: 40, maxHp: 40, level: 28 });
  const e = [
    mon({ pid: 0x8011, species: 504, hp: 30, maxHp: 30, level: 8 }),
    mon({ pid: 0x8012, species: 506, hp: 25, maxHp: 25, level: 9 }),
    mon({ pid: 0x8013, species: 509, hp: 20, maxHp: 20, level: 10 }),
  ];
  runFight(scene({
    party: [p1, p2], enemy: e, mine: [p1, p2],
    partyStats: [{}, { hp: 18 }],
    foeStats: [{ hp: 0 }, { hp: 17 }, { hp: 20 }],
    orders: { party: [1, 0], foe: [1, 0, 2] },
  }));
}
// The lead fainted: the next one standing is out, its struct HP folded.
{
  const p1 = P({ species: 500, hp: 0, maxHp: 60, level: 30 });
  const p2 = P({ species: 501, hp: 40, maxHp: 40, level: 28 });
  const f = mon({ pid: 0x8021, species: 504, hp: 30, maxHp: 30, level: 8 });
  runFight(scene({
    party: [p1, p2], enemy: [f], mine: [p1, p2],
    partyStats: [{ hp: 0 }, {}],
    orders: { party: [0, 1], foe: [0] },
  }));
}
// Status from the struct: one condition, two conditions, none.
for (const sick of [[2], [1, 5], []]) {
  const f = mon({ pid: 0x8031 + sick.length, species: 504, hp: 30, maxHp: 30, level: 8 });
  const h = P({ species: 500, hp: 60, maxHp: 60, level: 30 });
  runFight(scene({
    party: [h], enemy: [f], mine: [h],
    foeStats: [{ sick }],
    orders: { party: [0], foe: [0] },
  }));
}
// No structs at all: HP from the copies, no active order to read.
{
  const h = P({ species: 500, hp: 60, maxHp: 60, level: 30 });
  const f = mon({ pid: 0x8041, species: 504, hp: 22, maxHp: 30, level: 8 });
  runFight(scene({
    party: [h], enemy: [f], mine: [h],
    noStructs: [0], noFoeStructs: [0],
    orders: { party: [0], foe: [0] },
  }));
}
// Orders unreadable with a previous reading: the last is kept.
{
  const p1 = P({ species: 500, hp: 60, maxHp: 60, level: 30 });
  const p2 = P({ species: 501, hp: 40, maxHp: 40, level: 28 });
  const f = mon({ pid: 0x8051, species: 504, hp: 30, maxHp: 30, level: 8 });
  runFight(scene({
    party: [p1, p2], enemy: [f], mine: [p1, p2],
    prev: {
      active: { pids: `${p1.pid},${p2.pid}`, arrays: [], last: 1 },
      foe: { pids: `${f.pid}`, arrays: [], last: 0 },
    },
  }));
}
// Our copy differs from the save party: its HP is what the panel shows.
{
  const h = P({ species: 500, hp: 60, maxHp: 60, level: 30 });
  const f = mon({ pid: 0x8061, species: 504, hp: 30, maxHp: 30, level: 8 });
  runFight(scene({
    party: [h], enemy: [f], mine: [{ ...h, hp: 44 }],
    orders: { party: [0], foe: [0] },
  }));
}
// A form and a gender on the foe, and a level that differs from the save party's.
{
  const h = P({ species: 500, hp: 60, maxHp: 60, level: 30 });
  const f = mon({ pid: 0x8071, species: 550, hp: 30, maxHp: 30, level: 12, form: 1, gender: 'F' });
  runFight(scene({
    party: [h], enemy: [f], mine: [h],
    orders: { party: [0], foe: [0] },
  }));
}
// Seeded variety: random parties and foe teams, some with an unreadable order.
for (let i = 0; i < Math.max(8, N / 6); i++) {
  const n = 1 + (i % 3);
  const m = 1 + (i % 4);
  const party = Array.from({ length: n }, () => P({ species: 500 + (rnd() % 40), hp: 1 + (rnd() % 60) }));
  party.forEach((p) => { p.maxHp = p.hp + (rnd() % 20); });
  const enemy = Array.from({ length: m }, () => mon({
    pid: pid(), species: 504 + (rnd() % 20), level: 2 + (rnd() % 60), hp: 1 + (rnd() % 40), maxHp: 30 + (rnd() % 40),
  }));
  const orders = { party: party.map((_, k) => k), foe: enemy.map((_, k) => k) };
  const shuffle = (a) => { if (a.length > 1 && i % 2) { const x = a.pop(); a.unshift(x); } return a; };
  runFight(scene({
    party, enemy, mine: party,
    foeStats: enemy.map((e) => ({ hp: rnd() % (e.maxHp + 1) })),
    orders: { party: shuffle(orders.party), foe: shuffle(orders.foe) },
    prev: i % 3 === 0 ? { active: null, foe: null } : null,
  }));
}
