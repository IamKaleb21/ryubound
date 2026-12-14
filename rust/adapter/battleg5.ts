// Plain-data adapter over souldew's Gen 5 battle reading (`shared/live/parse.mjs`): the battle's own
// Pokémon structs (`gen5Sick`/`gen5Struct`/`gen5Structs`, ~2508–2552), the two battle orders
// (`gen5Orders`/`gen5Active`/`gen5Foe`, ~2588–2676), the opponent selection over the heap's party
// copies (battleDS ~2244–2286, 2358–2417) and the catching-demo filter (~2453–2472).
//
// The original readers take a `read(addr, len)` closure, a mutable per-session `state`, the save
// party (`readPartyCore` results) and `LiveTables`. Here they take one main-RAM window as lowercase
// hex plus the address it starts at (souldew hard-codes `0x02200000`, 0x200000 long: the battle
// heap), the already-decoded party copies (their decoding is the gated `party5-rs` port), plain JSON
// state and plain mon objects. The Gen 5 path is restated over the exported primitives it already
// uses (`gen5Status`, called so the recording pins the real table) – `pkMon`/`readPartyCore` are not
// restated: copies arrive decoded.
//
// Not ported: the Illusion disguise (`illusion5`), double battles (the Gen 5 path in souldew never
// fills `foes`/`actives`), the `battleActive` PID address (Gen 4 only), the copy hold-over between
// polls, and the battle flag (the gated `battle5-rs` port owns it). The port reads what souldew's
// Gen 5 path reads, one poll at a time.
import { gen5Status as souldewGen5Status } from '../../shared/live/parse.mjs';
import * as guard from './battleg5.guard.ts';

/** One Gen 5 party Pokémon as `party5-rs` decodes it (the fields the battle reader touches). */
export interface Mon5 {
  key: string;
  pid: number;
  species: number;
  nickname?: string;
  isEgg: boolean;
  item?: number;
  moves: number[];
  gender?: string;
  shiny: boolean;
  /** Gen 3/4 status bits (`gen5Status`), as `pkMon` returns them. */
  status: number;
  level: number;
  hp: number;
  maxHp: number;
  form?: number;
  summary?: { ability?: number };
}

/** A party core found in RAM and decoded with `party5-rs`' `readParty5`. */
export interface BattleCopy {
  addr: number;
  mons: Mon5[];
}

const G5MON = { maxHp: 2, hp: 4, level: 12, pp: -0x0c, sick: 0x10 };
const G5_PK = 220;
const STRUCT_LEN = 0x0c + G5MON.sick + 0x18;

const fromHex = (hex: string): Uint8Array => {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
};

const u16le = (b: Uint8Array, o: number): number => b[o] | (b[o + 1] << 8);
const u32le = (b: Uint8Array, o: number): number =>
  (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) >>> 0;

/** souldew's `read(window, 0x200000)`: bytes inside the window, `null` outside it. */
function windowReader(hex: string, base: number): (addr: number, len: number) => Uint8Array | null {
  const ram = fromHex(hex);
  return (addr, len) => {
    const off = addr - base;
    if (off < 0 || off + len > ram.length) return null;
    return ram.subarray(off, off + len);
  };
}

/**
 * `gen5Sick` (parse.mjs:2532): the status condition in a Gen 5 battle struct. `hex` starts at the
 * struct's `pp` word (the struct's address − 0x0C). → the Gen 3/4 bits, or `null` when more than one
 * condition is set (a struct not read cleanly; souldew's `undefined`).
 */
export function battle5Status(hex: string): number | null {
  guard.battle5Status(hex);
  const b = fromHex(hex);
  const o = -G5MON.pp;
  const set = [1, 2, 3, 4, 5].filter((k) => u32le(b, o + G5MON.sick + k * 4) !== 0);
  return set.length > 1 ? null : souldewGen5Status(set[0] || 0);
}

/** One found battle struct (`gen5Struct`'s result plus the addresses it was read at). */
export interface Struct5 {
  hp: number;
  maxHp: number;
  /** Gen 3/4 bits, or `null` when more than one condition is set (`gen5Sick`). */
  status: number | null;
  addrs: number[];
}

/** What `gen5Structs` keeps between polls: `state.g5mons` (pid → struct addresses). */
export interface StructsState {
  byPid?: Array<[number, number[]]> | null;
}

export interface StructsResult {
  /** `Map(pid → struct)` in first-seen order, as `[pid, struct]` pairs. */
  structs: Array<[number, Struct5]>;
  /** The cache to pass back as `prev` next poll. */
  byPid: Array<[number, number[]]>;
}

/** `gen5Struct` (parse.mjs:2536): one battle struct at `a`, told by its PID read through `pp`. */
function gen5Struct(
  read: (addr: number, len: number) => Uint8Array | null,
  a: number,
  m: Mon5,
  copies: Array<[number, number]>,
): Omit<Struct5, 'addrs'> | null {
  const b = read(a + G5MON.pp, STRUCT_LEN);
  if (!b) return null;
  const o = -G5MON.pp;
  const maxHp = u16le(b, o + G5MON.maxHp);
  const hp = u16le(b, o + G5MON.hp);
  const level = b[o + G5MON.level];
  if (u16le(b, o) !== m.species || !maxHp || maxHp > 999 || hp > maxHp || level < 1 || level > 100) return null;
  const pp = u32le(b, 0);
  let inCopy = false;
  for (const [c, n] of copies) {
    const off = pp - c - 8;
    if (off >= 0 && off % G5_PK === 0 && off / G5_PK < n) inCopy = true;
  }
  if (!inCopy) return null;
  const pid = read(pp, 4);
  if (!pid || u32le(pid, 0) !== m.pid) return null;
  return { hp, maxHp, status: gen5Sick5(b, o) };
}

/** `gen5Sick` on a struct window whose offset is already known. */
function gen5Sick5(b: Uint8Array, o: number): number | null {
  const set = [1, 2, 3, 4, 5].filter((k) => u32le(b, o + G5MON.sick + k * 4) !== 0);
  return set.length > 1 ? null : souldewGen5Status(set[0] || 0);
}

/**
 * `gen5Structs` (parse.mjs:2554): every mon's battle struct, by PID. A struct counts only when its
 * `pp` pointer leads into one of this battle's copies and the PID there is the mon's, so a leftover
 * struct of an earlier battle (its pointer leads into a copy that is gone) is not taken. `scan`
 * stands for souldew's "at most every 2 s": the caller decides whether the heap scan may run this
 * poll (`true` on a cold reader).
 */
export function battle5Structs(
  heapHex: string,
  base: number,
  mons: Mon5[],
  copies: Array<[number, number]>,
  prev: StructsState | null,
  scan: boolean,
): StructsResult {
  guard.battle5Structs(heapHex, base, mons, copies, prev, scan);
  const read = windowReader(heapHex, base);
  const cache = new Map<number, number[]>(prev?.byPid ?? []);
  const want = mons.filter(Boolean);
  const out = new Map<number, Struct5>();
  const check = (m: Mon5): boolean => {
    const ok: Array<[number, Omit<Struct5, 'addrs'>]> = [];
    for (const a of cache.get(m.pid) ?? []) {
      const x = gen5Struct(read, a, m, copies);
      if (x) ok.push([a, x]);
    }
    if (ok.length) out.set(m.pid, { ...ok[0][1], addrs: ok.map(([a]) => a) });
    return ok.length > 0;
  };
  const missing = want.filter((m) => !check(m));
  if (missing.length && copies.length && scan) {
    const bySpecies = new Map<number, Mon5[]>();
    for (const m of missing) bySpecies.set(m.species, [...(bySpecies.get(m.species) ?? []), m]);
    const found = new Map<number, number[]>(missing.map((m) => [m.pid, []]));
    const ram = fromHex(heapHex);
    for (let o = 0x0c; o + 14 <= ram.length; o += 2) {
      const ms = bySpecies.get(ram[o] | (ram[o + 1] << 8));
      if (!ms || u16le(ram, o + G5MON.hp) > u16le(ram, o + G5MON.maxHp) || u16le(ram, o + G5MON.maxHp) > 999) continue;
      for (const m of ms) if (gen5Struct(read, base + o, m, copies)) found.get(m.pid)!.push(base + o);
    }
    for (const m of missing) {
      cache.set(m.pid, found.get(m.pid)!.slice(0, 4));
      check(m);
    }
    while (cache.size > 32) cache.delete(cache.keys().next().value as number);
  }
  return { structs: [...out], byPid: [...cache] };
}

/** What the opponent selection keeps between polls (`state.staleCopies` / `state.seenCopies`). */
export interface EnemyState {
  seen?: Array<[number, string]> | null;
  stale?: string[] | null;
}

/** The player's live battle copy (`mine` in battleDS). */
export interface MinePick {
  addr: number;
  mons: Mon5[];
  diff: boolean;
  rank: number;
}

/** The opponent's party copy (`enemy` in battleDS). */
export interface EnemyPick {
  addr: number;
  mons: Mon5[];
  hp: number;
  sig: string;
  lone: boolean;
}

/** A catching demo's wild Pokémon (`catchingDemo`'s result, minus the tutorial flag). */
export interface DemoPick {
  species: number;
  level: number;
  hp: number;
  maxHp: number;
  shiny: boolean;
  moves: number[];
}

export interface EnemyResult {
  mine: MinePick | null;
  enemy: EnemyPick | null;
  /** This battle's copies: `[address, Pokémon count]`. */
  copies: Array<[number, number]>;
  /** The seen map to pass back as `prev` next poll. */
  seen: Array<[number, string]>;
  stale: string[];
  demo: DemoPick | null;
}

const copyKey = (addr: number, mons: Mon5[]): string => `${addr}#${mons.map((m) => `${m.pid}:${m.hp}`).join()}`;

/** The Gen 5 catching demos (DS_DEMOS): Bianca's Lillipup and the Purrloin/Patrat it catches. */
const DEMO_TUTOR = [572, 506];
const DEMO_WILD = [504, 506, 509];

/** `catchingDemo` (parse.mjs:2460) for the Gen 5 row. */
function catchingDemo(foreign: Mon5[][], demo: boolean): DemoPick | null {
  if (!demo) return null;
  const ones = foreign.filter((mons) => mons.length === 1).map((mons) => mons[0]);
  if (ones.length < 2) return null;
  const wild = ones.find((m) => m.level === 2 && DEMO_WILD.includes(m.species));
  const tutor = ones.find((m) => m !== wild && m.level >= 5 && DEMO_TUTOR.includes(m.species));
  if (!wild || !tutor) return null;
  if (!foreign.every((mons) => mons.length === 1 && (mons[0].pid === wild.pid || mons[0].pid === tutor.pid))) return null;
  return { species: wild.species, level: wild.level, hp: wild.hp, maxHp: wild.maxHp, shiny: wild.shiny, moves: wild.moves };
}

/**
 * The opponent selection of `battleDS` (parse.mjs:2244–2286, 2292–2296) with the decoded copies
 * passed in: which copy is ours, which is the opponent's, and whether the battle is a catching demo.
 * `demo` says whether this game has the Gen 5 demo parties (Black/White, Black 2/White 2 and hacks
 * built on them). Without a battle flag: the caller only asks while a battle runs.
 */
export function battle5Enemy(
  party: Mon5[],
  copies: BattleCopy[],
  prev: EnemyState | null,
  demo: boolean,
): EnemyResult {
  guard.battle5Enemy(party, copies, prev, demo);
  const own = new Map(party.map((m) => [m.pid, m.species]));
  const ours = (m: Mon5): boolean => own.get(m.pid) === m.species;
  const stale = new Set<string>(prev?.stale ?? []);
  const seen = new Map<number, string>(prev?.seen ?? []);
  let mine: MinePick | null = null;
  let enemy: EnemyPick | null = null;
  const kept = new Map<number, number>();
  const foreign: Mon5[][] = [];
  for (const { addr, mons } of copies) {
    const ck = copyKey(addr, mons);
    if (stale.has(ck)) continue;
    kept.set(addr, mons.length);
    if (!seen.has(addr)) seen.set(addr, ck);
    const changed = seen.get(addr) !== ck;
    if (mons.every(ours)) {
      const diff = mons.some((m) => party.find((p) => p.pid === m.pid)?.hp !== m.hp);
      const rank = (changed ? 2 : 0) + (diff ? 1 : 0);
      if (!mine || rank >= mine.rank) mine = { addr, mons, diff, rank };
    } else if (!mons.some(ours)) {
      foreign.push(mons);
      const hp = mons.reduce((n, m) => n + m.hp, 0);
      const lone = mons.length === 1 && /-0-0$/.test(mons[0].key || '');
      const sig = mons.map((m) => m.pid).join();
      if (!enemy || (enemy.lone && !lone) || (enemy.lone === lone && enemy.sig === sig && hp < enemy.hp)) {
        enemy = { addr, mons, hp, sig, lone };
      }
    }
  }
  const found = (!mine || !mine.rank) && demo ? catchingDemo(foreign, demo) : null;
  return { mine, enemy, copies: [...kept], seen: [...seen], stale: [...stale], demo: found };
}

/** The battle's pointer arrays of one side's team (`gen5Orders`'s state, parse.mjs:2603–2640). */
export interface OrderState {
  pids: string;
  arrays: number[];
  last: number | null;
  order?: number[] | null;
}

export interface OrdersState {
  active?: OrderState | null;
  foe?: OrderState | null;
}

export interface Fight5 {
  kind: 'wild' | 'trainer';
  enemy: {
    species: number;
    shiny: boolean;
    moves: number[];
    form?: number;
    gender: string | null;
    level: number;
    hp: number;
    maxHp: number;
    status?: number;
  };
  active: { index: number; hp: number; maxHp: number; status?: number } | null;
  party: Array<{ pid: number; hp: number; maxHp: number; status?: number }>;
}

export interface Fight5Result {
  /** `null` when the opponent copy holds no Pokémon (the caller shows "no foe yet"). */
  fight: Fight5 | null;
  orders: OrdersState;
}

/**
 * The Gen 5 battle as `battleDS` assembles it (parse.mjs:2358–2417): the foe in front from the
 * battle order, the player's out Pokémon from its own order, live HP and status from the battle
 * structs, the battle copy's HP folded in. `mineMons` is `battle5Enemy`'s `mine.mons` (or `null`),
 * `structs` its `battle5Structs` result. `scan` gates the heap rescan of the orders (souldew: at
 * most every 2 s). Double battles are not read by the Gen 5 path (no `foes`/`actives`).
 */
export function battle5Fight(
  heapHex: string,
  base: number,
  party: Mon5[],
  enemyMons: Mon5[],
  mineMons: Mon5[] | null,
  copies: Array<[number, number]>,
  structs: Array<[number, Struct5]>,
  prev: OrdersState | null,
  scan: boolean,
): Fight5Result {
  guard.battle5Fight(heapHex, base, party, enemyMons, mineMons, copies, structs, prev, scan);
  const read = windowReader(heapHex, base);
  const ram = fromHex(heapHex);
  const structMap = new Map(structs);
  const hps = new Map(structs.map(([pid, x]) => [pid, x.hp]));

  const orders = (
    team: Mon5[],
    prevState: OrderState | null | undefined,
  ): { state: OrderState | null; list: Array<number[] | null> } => {
    const n = team.length;
    const ptrs = new Map<number, number>();
    team.forEach((m, i) => {
      // (the game's pointer arrays hold the struct's `pp` word, 0x0C before its species; souldew
      // `gen5Orders` maps `a - G5PTR` where `G5PTR = -G5MON.pp = 0x0C`)
      for (const a of structMap.get(m.pid)?.addrs ?? []) ptrs.set(a - 0x0c, i);
    });
    const pids = team.map((m) => m.pid).join();
    const orderAt = (addr: number): number[] | null => {
      const b = read(addr, n * 4);
      if (!b) return null;
      const order: number[] = [];
      for (let k = 0; k < n; k++) {
        const i = ptrs.get(u32le(b, k * 4));
        if (i === undefined || order.includes(i)) return null;
        order.push(i);
      }
      return order;
    };
    let o: OrderState | null = prevState
      ? { pids: prevState.pids, arrays: [...prevState.arrays], last: prevState.last ?? null }
      : null;
    let list: Array<number[] | null> = o && o.pids === pids ? o.arrays.map(orderAt) : [];
    if (!list.length || list.some((x) => !x)) {
      if (!scan && o) return { state: o, list: [] };
      o = { pids, arrays: [], last: o && o.pids === pids ? o.last ?? null : null };
      if (ptrs.size < n) return { state: o, list: [] };
      for (let x = 0; x + n * 4 <= ram.length && o.arrays.length < 8; x += 4) {
        if (!ptrs.has(u32le(ram, x))) continue;
        const seen = new Set<number | undefined>();
        for (let k = 0; k < n; k++) seen.add(ptrs.get(u32le(ram, x + k * 4)));
        if (seen.size === n && !seen.has(undefined)) o.arrays.push(base + x);
      }
      list = o.arrays.map(orderAt).filter(Boolean) as number[][];
    }
    return { state: o, list };
  };

  const hpOf = (m: Mon5): number => hps.get(m.pid) ?? m.hp;

  // gen5Foe: the opponent in front from its own battle order (only for a trainer's team).
  let fi: number | null = null;
  let foeState = prev?.foe ?? null;
  if (enemyMons.length >= 2) {
    const foeOrder = orders(enemyMons, prev?.foe);
    foeState = foeOrder.state;
    const o = foeOrder.state;
    if (!foeOrder.list.length) fi = o?.last ?? null;
    else {
      const moved = foeOrder.list.find((x) => x!.some((i, k) => i !== k));
      if (o) o.order = moved ?? (foeOrder.list[0] as number[]);
      let out = moved ? moved[0] : 0;
      if (hpOf(enemyMons[out]) === 0) {
        const up = enemyMons.map((_, i) => i).filter((i) => hpOf(enemyMons[i]) > 0);
        if (up.length === 1) out = up[0];
      }
      if (o) o.last = out;
      fi = out;
    }
  }
  const foe = (fi !== null && enemyMons[fi]) || enemyMons.find((m) => hpOf(m) > 0) || enemyMons[0];
  if (!foe) return { fight: null, orders: { active: prev?.active ?? null, foe: foeState } };

  // The player's out Pokémon: the battle order says who (gen5Active), else the first one standing.
  let g5: number | null = null;
  let activeState = prev?.active ?? null;
  if (party.length < 2) g5 = party.length === 1 ? 0 : null;
  else {
    const activeOrder = orders(party, prev?.active);
    activeState = activeOrder.state;
    if (!activeOrder.list.length) g5 = activeOrder.state?.last ?? null;
    else {
      const o = activeOrder.state;
      const moved = activeOrder.list.find((x) => x!.some((i, k) => i !== k));
      const lead = party.findIndex((m) => !m.isEgg && hpOf(m) > 0);
      if (o) o.last = moved ? moved[0] : party[0].isEgg || hpOf(party[0]) === 0 ? (lead >= 0 ? lead : 0) : 0;
      g5 = o?.last ?? null;
    }
  }
  const real = g5 !== null ? party[g5].pid : null;
  const byPid = new Map((mineMons ?? party).map((m) => [m.pid, m]));
  const standing = (m: Mon5): boolean => hpOf(byPid.get(m.pid) ?? m) > 0;
  const hit = party.findIndex((m) => m.pid === real && (real !== null || standing(m)));
  const index = mineMons || real !== null ? (hit >= 0 ? hit : Math.max(0, party.findIndex(standing))) : null;
  const cur = index !== null && index >= 0 ? byPid.get(party[index].pid) ?? party[index] : null;
  let active = cur ? { index: index as number, hp: cur.hp, maxHp: cur.maxHp, status: cur.status } : null;
  const foeHp = hps.get(foe.pid) ?? null;
  if (active) {
    const i = active.index;
    if (i >= 0 && hps.has(party[i].pid)) {
      active = {
        index: i,
        hp: Math.min(hps.get(party[i].pid) as number, party[i].maxHp),
        maxHp: party[i].maxHp,
        status: active.status ?? party[i].status,
      };
    }
  }
  const struct = structMap.get(foe.pid);
  const status = struct && struct.status !== null ? struct.status : null;
  const tid = party[0]?.key?.split('-')[1];
  const enemy: Fight5['enemy'] = {
    species: foe.species,
    shiny: foe.shiny,
    moves: foe.moves,
    ...(foe.form ? { form: foe.form } : {}),
    gender: foe.gender ?? null,
    level: foe.level,
    hp: foeHp ?? foe.hp,
    maxHp: foe.maxHp,
    ...(status !== null ? { status } : {}),
  };
  const target = mineMons ?? [...byPid.values()];
  let copied = target.map((m) => {
    const entry: { pid: number; hp: number; maxHp: number; status?: number } = { pid: m.pid, hp: m.hp, maxHp: m.maxHp };
    if (m.status !== undefined) entry.status = m.status;
    return entry;
  });
  if (hps.size) {
    copied = copied.map((m) => (hps.has(m.pid) ? { ...m, hp: hps.get(m.pid) as number } : m));
  }
  const fight: Fight5 = {
    kind: enemyMons.length > 1 || foe.key.split('-')[1] !== tid ? 'trainer' : 'wild',
    enemy,
    active,
    party: copied,
  };
  return { fight, orders: { active: activeState, foe: foeState } };
}
