// Plain-data adapter over souldew's Gen 5 party reading (`shared/live/parse.mjs:911–1160`) and its
// faint confirmation (`2906–2943`) for the rust-anything port.
//
// The original readers take a `read(addr, len)` closure, a mutable per-session `state` and a
// `LiveTables` instance. Here they take one RAM window (lowercase hex), plain JSON state and a plain
// tables object, and restate the Gen 5 path over the exported primitives it already uses
// (`decryptPK4` from shared/gen4save.mjs, `summaryPk45` from shared/monstats.mjs, `gen5Status` from
// parse.mjs). `gen5Status` is called rather than copied so the recording pins the real table.
import { decryptPK4 } from '../../shared/gen4save.mjs';
import { summaryPk45 } from '../../shared/monstats.mjs';
import { gen5Status as souldewGen5Status, keyClones as souldewKeyClones } from '../../shared/live/parse.mjs';
import * as guard from './party5.guard.ts';

/** `gen5Status` (parse.mjs:928): the Gen 5 status number → the Gen 3/4 bits the app reads. */
export function gen5Status(status: number): number {
  guard.gen5Status(status);
  return souldewGen5Status(status);
}

/** A Gen 5 hack's species table (`LiveTables.withSpecies` → `sp5`). */
export interface Sp5 {
  /** The game's number → National Dex, `null`/`0` for a slot with no name. */
  map?: Array<number | null> | null;
  /** Numbers past `max` that are the hack's own: `{ [number]: name }` (presence is what counts). */
  fake?: Record<string, number> | null;
  /** The highest species number the table has. */
  max?: number;
  /** Item number → the hack's own name (an array indexed by number, or an object keyed by number). */
  items?: Array<string | null> | Record<string, string> | null;
}

/** What `pkMon` reads from `LiveTables` for Gen 5. */
export interface Tables5 {
  /** `T.shinyOdds` (`undefined`/`null` → 8). */
  shinyOdds?: number | null;
  /** The highest ability number a hack's ability tag may hold (`undefined`/`null` → 298, souldew's cap). */
  maxAbility?: number | null;
  /** `T.sp5`; `null` for a retail game. */
  sp5?: Sp5 | null;
}

export interface Summary5 {
  nature?: number;
  ivs: number[];
  evs: number[];
  ability?: number;
}

/** The fields `pkMon` returns for one Gen 5 party Pokémon. */
export interface Mon5 {
  key: string;
  pid: number;
  species: number;
  nickname: string;
  isEgg: boolean;
  item: number;
  itemOwn?: boolean;
  itemName?: string;
  moves: number[];
  metLocation: number;
  eggLocation: number;
  metLevel: number;
  gender: string;
  shiny: boolean;
  status: number;
  level: number;
  hp: number;
  maxHp: number;
  form?: number;
  summary: Summary5;
}

export interface OwnedCopy5 {
  /** The party core reads back and the trainer data block behind it is one of its own. */
  owned: boolean;
  /** `"TID-SID"` when owned (the original stores it as `state.g5trainer`). */
  trainer: string | null;
}

export interface Demo5 {
  tutor: number[];
  wild: number[];
}

/** The parts of the reader state `playerParty5` reads. */
export interface PlayerOpts {
  /** `state.g5keys`: the team read last, or `null`. */
  lastKeys: string[] | null;
  /** `state.g5trainer`: the trainer found from their own save data, or `null`. */
  trainer: string | null;
  /** The catching demo of the running game (`DS_DEMOS`), or `null`. */
  demo: Demo5 | null;
}

/** The parts of the reader state `confirmFaints` keeps between polls. */
export interface FaintState {
  /** key → the HP reported last time. */
  hp: Record<string, number>;
  /** keys read at 0 last time. */
  zero: string[];
}

export interface FaintResult {
  party: Mon5[];
  hp: Record<string, number>;
  zero: string[];
}

/** What tells two readings of one clone apart once they play (`cloneFp`, parse.mjs:1535). */
export interface CloneFp {
  hp?: number;
  maxHp?: number;
  level?: number;
  status?: number;
  item?: number;
  /** `(m.moves || []).join()`. */
  moves?: string;
  nickname?: string;
}

/** One clone's last reading, as `keyClones` keeps it (parse.mjs:1597). */
export interface CloneReading {
  /** The key this reading was handed. */
  key: string;
  /** The party index it sat at. */
  at: number;
  /** What it looked like. */
  fp: CloneFp;
}

/** The clone memory `keyClones` keeps in the reader state (`state.clones` / `state.clonesPending`). */
export interface CloneState {
  /** The clones' last readings, by the base key (`null`/missing on the first poll). */
  clones?: Record<string, CloneReading[]>;
  /** A clone that appeared this poll, remembered until the next one shows it too. */
  clonesPending?: Record<string, number>;
}

export interface CloneResult {
  /** The party with each clone's own key, or `null` while a new clone waits for the next read. */
  party: Mon5[] | null;
  /** The state after this poll, to pass back as `prev` next time. */
  clones: Record<string, CloneReading[]>;
  clonesPending: Record<string, number>;
}

const FAKEMON = 20000;
const PK5 = 220;
const GEN5_TRAINER_TID = 0x600 + 0x14;
const SHINY_ODDS = 8;

const u16le = (b: Uint8Array, o: number): number => b[o] | (b[o + 1] << 8);
const u32le = (b: Uint8Array, o: number): number =>
  (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) >>> 0;

const fromHex = (hex: string): Uint8Array => {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
};

/** Gen 4/5 status word (parse.mjs:920). */
const statusOk = (s: number): boolean =>
  s === 0 || (s & ~7) === 0 || s === 8 || s === 16 || s === 32 || s === 64 || ((s & ~0xf80) === 0 && !!(s & 0x80));

/** A torn battle-stats block (parse.mjs:939): decrypted in place, not covered by the checksum. */
function battleStatsOk(d: Uint8Array, isEgg: boolean): boolean {
  if (!statusOk(u32le(d, 0x88))) return false;
  const level = d[0x8c];
  const hp = u16le(d, 0x8e);
  const maxHp = u16le(d, 0x90);
  for (let o = 0x90; o < 0x9c; o += 2) {
    if (u16le(d, o) > 999) return false;
  }
  if (isEgg) return level <= 100 && hp <= maxHp;
  return level >= 1 && level <= 100 && maxHp > 0 && hp <= maxHp;
}

/** Gen 3–5 shininess (parse.mjs:214), with the run's own threshold when given. */
const isShiny = (pid: number, otId: number, odds: number): boolean =>
  (((pid >>> 16) ^ (pid & 0xffff) ^ (otId >>> 16) ^ (otId & 0xffff)) >>> 0) < odds;

/** `cloneId` (parse.mjs:1525): what two readings of the same Pokémon have alike for good. */
const cloneId = (m: Mon5): string =>
  JSON.stringify([
    m.key, m.species, m.form || 0, m.metLocation ?? null, m.metLevel ?? null, m.eggLocation ?? null,
    !!m.isEgg, m.gender ?? null, !!m.shiny, m.summary?.ivs ?? null, m.summary?.nature ?? null,
  ]);

/** `sameClone` (parse.mjs:1528). */
const sameClone = (a: Mon5, b: Mon5): boolean => !!a && !!b && a.pid === b.pid && cloneId(a) === cloneId(b);

/** `pkMon` (parse.mjs:955) on one decrypted Gen 5 party struct. */
function pkMon5(raw: Uint8Array, tables: Tables5 | null): Mon5 | null {
  const { data: d, checksumOk } = decryptPK4(raw);
  if (!checksumOk) return null;
  const S = tables?.sp5 ?? null;
  const num = u16le(d, 0x08);
  if (!num || num > (S ? (S.max as number) : 649)) return null;
  const species = S ? S.map?.[num] || (S.fake?.[num] ? FAKEMON + num : 0) : num;
  if (!species) return null;
  const iv32 = u32le(d, 0x38);
  if (raw.length > 136 && !battleStatsOk(d, !!(iv32 & 0x40000000))) return null;
  const pid = u32le(d, 0);
  const tid = u16le(d, 0x0c);
  const sid = u16le(d, 0x0e);
  let nickname = '';
  for (let i = 0; i < 11; i++) {
    const c = u16le(d, 0x48 + i * 2);
    if (c === 0xffff || c === 0) break;
    nickname += String.fromCharCode(c);
  }
  const item = u16le(d, 0x0a);
  const odds = tables?.shinyOdds ?? SHINY_ODDS;
  const itemName = S?.items ? (Array.isArray(S.items) ? S.items[item] : S.items[String(item)]) : undefined;
  return {
    key: `${pid.toString(16).padStart(8, '0')}-${tid}-${sid}`,
    pid, species, nickname, isEgg: !!(iv32 & 0x40000000), item,
    ...(S ? { itemOwn: true, ...(item && itemName ? { itemName } : {}) } : {}),
    moves: [u16le(d, 0x28), u16le(d, 0x2a), u16le(d, 0x2c), u16le(d, 0x2e)].filter((m) => m && (!S || m <= 919)),
    metLocation: u16le(d, 0x80), eggLocation: u16le(d, 0x7e), metLevel: d[0x84] & 0x7f,
    gender: ['M', 'F', '-'][(d[0x40] >> 1) & 3], shiny: isShiny(pid, ((sid << 16) | tid) >>> 0, odds),
    status: souldewGen5Status(d[0x88]), level: d[0x8c], hp: u16le(d, 0x8e), maxHp: u16le(d, 0x90),
    ...(d[0x40] >> 3 ? { form: d[0x40] >> 3 } : {}),
    summary: summaryPk45(d, 5, S ? { maxAbility: tables?.maxAbility ?? 298 } : {}) as Summary5,
  };
}

/** `parseMon5`: `pkMon`'s fields for one Gen 5 party Pokémon in lowercase hex (136, 220 or 236 bytes). */
export function parseMon5(hex: string, tables: Tables5 | null): Mon5 | null {
  guard.parseMon5(hex, tables);
  return pkMon5(fromHex(hex), tables);
}

/** `readPartyCore` (parse.mjs:998) over one window that starts at the PartyCore header. */
function readPartyCore(raw: Uint8Array, tables: Tables5 | null): Mon5[] | null {
  if (raw.length < 8) return null;
  const count = u32le(raw, 4);
  if (count < 1 || count > 6) return null;
  const end = 8 + PK5 * count;
  if (raw.length < end) return null;
  const party: Mon5[] = [];
  for (let i = 0; i < count; i++) {
    const m = pkMon5(raw.subarray(8 + i * PK5, 8 + (i + 1) * PK5), tables);
    if (!m || party.some((x) => x.pid === m.pid && !sameClone(x, m))) return null;
    party.push(m);
  }
  return party;
}

/** `readPartyCore(_, addr, 220, 5, T)`: the window starts at `addr` (the PartyCore header). */
export function readParty5(ramHex: string, tables: Tables5 | null): Mon5[] | null {
  guard.readParty5(ramHex, tables);
  return readPartyCore(fromHex(ramHex), tables);
}

/** `scanPartyCore` (parse.mjs:1018) for Gen 5: bus addresses of candidate PartyCores in main RAM. */
export function scanParty5(ramHex: string, tables: Tables5 | null, limit: number): number[] {
  guard.scanParty5(ramHex, tables, limit);
  const ram = fromHex(ramHex);
  const hits: number[] = [];
  for (let o = 0; o + 8 + PK5 <= ram.length && hits.length < limit; o += 4) {
    const cap = u32le(ram, o);
    const count = u32le(ram, o + 4);
    if (count < 1 || count > 6) continue;
    if (cap !== 6 && cap !== 0) continue;
    const m = pkMon5(ram.subarray(o + 8, o + 8 + PK5), tables);
    if (!m) continue;
    hits.push(0x02000000 + o);
  }
  return hits;
}

/** `ownedCopy5` (parse.mjs:1148): is the PartyCore at the start of the window the save's own? */
export function ownedCopy5(ramHex: string, tables: Tables5 | null): OwnedCopy5 {
  guard.ownedCopy5(ramHex, tables);
  const ram = fromHex(ramHex);
  const party = readPartyCore(ram, tables);
  const hasTrainer = ram.length >= GEN5_TRAINER_TID + 4;
  const t0 = hasTrainer ? u16le(ram, GEN5_TRAINER_TID) : 0;
  const t1 = hasTrainer ? u16le(ram, GEN5_TRAINER_TID + 2) : 0;
  if (!party || !hasTrainer || (!t0 && !t1)) return { owned: false, trainer: null };
  const ot = `${t0}-${t1}`;
  if (!party.some((m) => m.key?.endsWith(`-${ot}`))) return { owned: false, trainer: null };
  return { owned: true, trainer: ot };
}

/** `demoMon` (parse.mjs:2477) with the game's `DS_DEMOS` row passed in as plain data. */
function demoMon(demo: Demo5 | null, m: Mon5, trainer: string | null): boolean {
  if (!demo || !m) return false;
  if (m.level === 2 && demo.wild.includes(m.species)) return true;
  return m.level >= 5 && demo.tutor.includes(m.species) && !(trainer && m.key?.endsWith(`-${trainer}`));
}

/** `playerParty5` (parse.mjs:1135): could this scanned party be the player's? */
export function playerParty5(party: Mon5[], opts: PlayerOpts): boolean {
  guard.playerParty5(party, opts);
  const last = opts.lastKeys;
  if (last && party.some((m) => last.includes(m.key))) return true;
  if (party.length === 1 && demoMon(opts.demo, party[0], opts.trainer)) return false;
  const tr = opts.trainer;
  return !tr || party.some((m) => m.key?.endsWith(`-${tr}`));
}

/**
 * `keyClones` (`parse.mjs:1545`) called as it is: a clone in the team is two Pokémon for the tracker,
 * each with its own key (`<key>`, `<key>~2` …), and `state.clones`/`state.clonesPending` cross as plain
 * data. `party` is `null` while a clone new in the team waits one read: a swap in the party menu looks
 * the same for a poll.
 */
export function keyClones(party: Mon5[], prev: CloneState | null): CloneResult {
  guard.keyClones(party, prev);
  const state = {
    clones: prev?.clones ?? {},
    clonesPending: prev?.clonesPending ?? {},
  };
  const out = souldewKeyClones(party, state) as Mon5[] | null;
  return { party: out, clones: state.clones, clonesPending: state.clonesPending };
}

/**
 * What `settled` keeps between polls, as plain data: the reader state's `dsStats` and `dsPending`.
 * `stats` is `[[key, "level:maxHp"], ...]` in the party order of the last settled read.
 */
export interface SettledState {
  /** The last settled readings, or `null`/`[]` before the first one. */
  stats?: Array<[string, string]> | null;
  /** The signature that is waiting for a second read (`state.dsPending`), or `null`. */
  pending?: string | null;
}

export interface SettledResult {
  /** `false` while a level/maxHp change waits for the next read to agree. */
  settled: boolean;
  /** The readings to pass back next poll. */
  stats: Array<[string, string]>;
  pending: string | null;
}

/**
 * `settled` (`parse.mjs:1617`, private) restated over plain data: a known mon's level or max HP changes
 * only on a level-up, an evolution or a loaded savestate, so a new value counts once two reads in a row
 * agree – a read torn in some way the checks miss is not stored as the mon's level. HP and new mons show
 * at once. The original mutates `state.dsStats`/`state.dsPending`; here they cross in and out as
 * `SettledState`.
 */
export function settled(party: Mon5[], prev: SettledState): SettledResult {
  guard.settled(party, prev);
  const known = new Map<string, string>(prev.stats ?? []);
  // (`new Map(party.map(..))`: one entry per key, the last reading's values, the first place kept)
  const next = new Map<string, string>();
  for (const m of party) next.set(m.key, `${m.level}:${m.maxHp}`);
  const changed = party.some((m) => known.has(m.key) && known.get(m.key) !== next.get(m.key));
  const sig = [...next].join();
  if (changed && prev.pending !== sig) return { settled: false, stats: prev.stats ?? [], pending: sig };
  return { settled: true, stats: [...next], pending: null };
}

/**
 * `confirmFaints` (parse.mjs:2906) with the reader state as plain in/out data. `held` is
 * `!!battle?.held`: the battle reader handed the same reading out again.
 */
export function confirmFaints(party: Mon5[], prev: FaintState, held: boolean): FaintResult {
  guard.confirmFaints(party, prev, held);
  const before = new Map<string, number>(Object.entries(prev.hp ?? {}));
  const zero = new Set<string>(prev.zero ?? []);
  const nextHp = new Map<string, number>();
  const nextZero = new Set<string>();
  const again = !!held;
  const out = party.map((m) => {
    const id = m?.key;
    if (!id) return m;
    const down = m.maxHp > 0 && m.hp === 0;
    if (!down) {
      nextHp.set(id, m.hp);
      return m;
    }
    const was = before.get(id);
    if (!(was !== undefined && was > 0)) {
      nextZero.add(id);
      nextHp.set(id, 0);
      return m;
    }
    if (again) {
      if (zero.has(id)) nextZero.add(id);
    } else if (zero.has(id)) {
      nextZero.add(id);
      nextHp.set(id, 0);
      return m;
    } else nextZero.add(id);
    nextHp.set(id, was);
    return { ...m, hp: Math.min(was, m.maxHp) };
  });
  return { party: out, hp: Object.fromEntries(nextHp), zero: Array.from(nextZero) };
}
