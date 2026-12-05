// Gen 6 / 7 (Nintendo 3DS: X/Y, Omega Ruby/Alpha Sapphire, Sun/Moon, Ultra Sun/Ultra Moon) – the party in the running
// game's memory, read through Azahar's RPC server (server/lib/azahar.mjs).
//
// The party lies at a fixed address in the game's process (one per game and update version), six slots of 0x1E4 bytes:
// the encrypted 232-byte PK6/PK7 box data, and at +0x158 its encrypted party stats (status, level, HP, stats – the
// PK6 bytes 0xE8…). Addresses: Citra-Tracker (kcblack42) and Pokémon Stream Tool (Readek) agree on them, and XY's /
// ORAS's update moves the party and the badges by the same distance in both.
//
// PK6/PK7 crypto (PKHeX PokeCrypto): the encryption constant (bytes 0–3) seeds the LCG over 0x08–0xE7 and, started
// again, over the party stats; the four 56-byte blocks are shuffled by ((EC >> 13) & 31) % 24 like in Gen 4/5; the
// checksum (0x06) is the 16-bit sum of 0x08–0xE7.

import { summaryPk67 } from '../monstats.mjs';
import { formSpriteId, formKind } from '../forms.mjs';

const u16 = (b, o) => b[o] | (b[o + 1] << 8);
const u32 = (b, o) => (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) >>> 0;
const w16 = (b, o, v) => {
  b[o] = v & 0xff;
  b[o + 1] = (v >> 8) & 0xff;
};
const hex = (v) => (typeof v === 'string' ? parseInt(v, 16) : Number(v));

export const SLOT_STRIDE = 0x1e4;
export const BOX_SIZE = 0xe8; // 232
export const STATS_OFFSET = 0x158; // party stats inside a RAM slot
export const STATS_SIZE = 0x1c; // PK6 0xE8–0x103
export const PARTY_BYTES = 6 * SLOT_STRIDE;

const BLOCK = 56;
const BLOCK_POSITION = [
  [0, 1, 2, 3], [0, 1, 3, 2], [0, 2, 1, 3], [0, 3, 1, 2], [0, 2, 3, 1], [0, 3, 2, 1],
  [1, 0, 2, 3], [1, 0, 3, 2], [2, 0, 1, 3], [3, 0, 1, 2], [2, 0, 3, 1], [3, 0, 2, 1],
  [1, 2, 0, 3], [1, 3, 0, 2], [2, 1, 0, 3], [3, 1, 0, 2], [2, 3, 0, 1], [3, 2, 0, 1],
  [1, 2, 3, 0], [1, 3, 2, 0], [2, 1, 3, 0], [3, 1, 2, 0], [2, 3, 1, 0], [3, 2, 1, 0],
];
const BLOCK_POSITION_INVERT = [0, 1, 2, 4, 3, 5, 6, 7, 12, 18, 13, 19, 8, 10, 14, 20, 16, 22, 9, 11, 15, 21, 17, 23];

function cryptArray(u8, start, end, seed) {
  for (let i = start; i + 1 < end; i += 2) {
    seed = (Math.imul(0x41c64e6d, seed) + 0x6073) >>> 0;
    const v = (u8[i] | (u8[i + 1] << 8)) ^ (seed >>> 16);
    u8[i] = v & 0xff;
    u8[i + 1] = v >> 8;
  }
}

/** Decrypt a PK6/PK7 (232 bytes, or 260 with the party stats). */
export function decryptPK6(src) {
  const d = Uint8Array.from(src);
  const ec = u32(d, 0);
  cryptArray(d, 8, BOX_SIZE, ec);
  if (d.length > BOX_SIZE) cryptArray(d, BOX_SIZE, d.length, ec);
  const row = BLOCK_POSITION[((ec >>> 13) & 31) % 24];
  const out = d.slice();
  for (let i = 0; i < 4; i++) out.set(d.subarray(8 + row[i] * BLOCK, 8 + row[i] * BLOCK + BLOCK), 8 + i * BLOCK);
  let sum = 0;
  for (let i = 8; i < BOX_SIZE; i += 2) sum = (sum + u16(out, i)) & 0xffff;
  return { data: out, checksumOk: sum === u16(out, 6) };
}

/** Inverse of decryptPK6 – writes the checksum (tests, fixtures). */
export function encryptPK6(plain) {
  const d = Uint8Array.from(plain);
  const ec = u32(d, 0);
  let sum = 0;
  for (let i = 8; i < BOX_SIZE; i += 2) sum = (sum + u16(d, i)) & 0xffff;
  w16(d, 6, sum);
  const row = BLOCK_POSITION[BLOCK_POSITION_INVERT[((ec >>> 13) & 31) % 24]];
  const out = d.slice();
  for (let i = 0; i < 4; i++) out.set(d.subarray(8 + row[i] * BLOCK, 8 + row[i] * BLOCK + BLOCK), 8 + i * BLOCK);
  cryptArray(out, 8, BOX_SIZE, ec);
  if (out.length > BOX_SIZE) cryptArray(out, BOX_SIZE, out.length, ec);
  return out;
}

// Gen 6/7 text is UTF-16; the gender signs sit in the private use area.
const CHAR_FIX = { 0xe08e: '♂', 0xe08f: '♀', 0xe08d: '…' };
function text(d, off, maxChars) {
  let s = '';
  for (let i = 0; i < maxChars; i++) {
    const c = u16(d, off + i * 2);
    if (!c || c === 0xffff) break;
    s += CHAR_FIX[c] || String.fromCharCode(c);
  }
  return s;
}

// Party status. The 3DS games keep a number, not Gen 3–5's flags: 1 paralysis, 2 sleep, 3 freeze, 4 burn, 5 poison
// (checked live in Ultra Sun: a paralysed Smeargle reads 1 – as flags that would be "asleep, 1 turn"). Handed on in
// Gen 3–5's form (the app's status code reads that): paralysis 0x40, sleep 1, freeze 0x20, burn 0x10, poison 0x08.
// A flag value as in Gen 3–5 is still accepted as such.
const STATUS_CODE = [0, 0x40, 1, 0x20, 0x10, 0x08];
const statusOk = (s) => s <= 7 || s === 8 || s === 16 || s === 32 || s === 64 || s === 128;
export const statusCode = (s) => (s < STATUS_CODE.length ? STATUS_CODE[s] : s <= 7 ? 0 : s & 0xff);

/**
 * One party Pokémon from a decrypted 260-byte PK6/PK7, or null when the bytes are no Pokémon of this generation
 * (an empty slot, a struct the game is rewriting, garbage).
 */
export function pk6Mon(raw, gen) {
  const { data: d, checksumOk } = decryptPK6(raw);
  if (!checksumOk) return null;
  const species = u16(d, 0x08);
  if (!species || species > (gen >= 7 ? 807 : 721)) return null;
  const iv32 = u32(d, 0x74);
  const isEgg = !!(iv32 & 0x40000000);
  const status = u32(d, 0xe8);
  const level = d[0xec];
  const hp = u16(d, 0xf0);
  const maxHp = u16(d, 0xf2);
  if (!statusOk(status)) return null;
  if (isEgg ? level > 100 || hp > maxHp : level < 1 || level > 100 || !maxHp || hp > maxHp) return null;
  // the five other stats – a struct being rewritten reads as words far above any real stat
  for (let o = 0xf2; o < 0xfe; o += 2) if (u16(d, o) > 999) return null;
  const pid = u32(d, 0x18);
  const tid = u16(d, 0x0c);
  const sid = u16(d, 0x0e);
  const formByte = d[0x1d];
  return {
    key: `${pid.toString(16).padStart(8, '0')}-${tid}-${sid}`,
    pid, ec: u32(d, 0), species, form: formByte >> 3, nickname: text(d, 0x40, 12), isEgg, item: u16(d, 0x0a),
    moves: [u16(d, 0x5a), u16(d, 0x5c), u16(d, 0x5e), u16(d, 0x60)].filter(Boolean),
    metLocation: u16(d, 0xda), eggLocation: u16(d, 0xd8), metLevel: d[0xdd] & 0x7f,
    gender: ['M', 'F', '-'][(formByte >> 1) & 3] || '-',
    shiny: ((tid ^ sid ^ (pid >>> 16) ^ (pid & 0xffff)) >>> 0) < 16,
    status: statusCode(status), level, hp, maxHp,
    // nature, ability, IVs, EVs (shared/monstats.mjs)
    summary: summaryPk67(d, gen),
  };
}

/**
 * Why pk6Mon turns a slot down – for the diagnostics only (Save diagnostics): which check failed and the numbers it
 * looked at (species, status, level, HP and stat words – nothing else of the player's). From community PR #78
 * (QuantumBoy-729): a slot turned down hides every Pokémon behind it, so this names catches the tracker never saw.
 */
export function pk6Why(raw, gen) {
  const { data: d, checksumOk } = decryptPK6(raw);
  const species = u16(d, 0x08);
  const info = { species, status: u32(d, 0xe8), level: d[0xec], hp: u16(d, 0xf0), maxHp: u16(d, 0xf2), stats: [0xf4, 0xf6, 0xf8, 0xfa, 0xfc].map((o) => u16(d, o)), egg: !!(u32(d, 0x74) & 0x40000000) };
  if (!checksumOk) return { why: 'checksum', ...info };
  if (!species || species > (gen >= 7 ? 807 : 721)) return { why: 'species', ...info };
  if (!statusOk(info.status)) return { why: 'status', ...info };
  if (info.egg ? info.level > 100 || info.hp > info.maxHp : info.level < 1 || info.level > 100 || !info.maxHp || info.hp > info.maxHp) return { why: 'level/hp', ...info };
  if ([info.maxHp, ...info.stats].some((v) => v > 999)) return { why: 'stat', ...info };
  return { why: 'other', ...info };
}

/** The 260-byte PK6/PK7 of RAM slot `i` in a 6-slot party region. */
export function slotBytes(region, i) {
  const at = i * SLOT_STRIDE;
  const out = new Uint8Array(BOX_SIZE + STATS_SIZE);
  out.set(region.subarray(at, at + BOX_SIZE), 0);
  out.set(region.subarray(at + STATS_OFFSET, at + STATS_OFFSET + STATS_SIZE), BOX_SIZE);
  return out;
}

/** Reads of the very same slot bytes failing their checksum before the slot counts as a Bad Egg (as in Gen 3). */
const BAD_EGG_READS = 3;

/**
 * The party in a 6-slot region: the slots from the first on, up to the first empty one. null when slot 0 isn't a
 * Pokémon (title screen, another update's address) or a slot after it is damaged (the game rewriting the party).
 * `bad` (one object per region, kept across polls): a slot whose very same bytes fail the checksum for several reads
 * is a Bad Egg, not a write in progress – it is skipped (no party member) instead of ending the party there (it hid
 * every Pokémon behind it – in slot 0 the whole team, for good).
 */
export function partyFromRegion(region, gen, bad = null, rejected = null) {
  if (!region || region.length < PARTY_BYTES) return null;
  const party = [];
  for (let i = 0; i < 6; i++) {
    const raw = slotBytes(region, i);
    if (raw.every((b) => b === 0)) break;
    const m = pk6Mon(raw, gen);
    if (!m) {
      // (diagnostics: a slot that holds data but isn't taken – #78)
      if (rejected && i > 0 && u32(raw, 0)) rejected.push({ slot: i, ...pk6Why(raw, gen) });
      if (bad && !decryptPK6(raw).checksumOk) {
        const sig = Array.prototype.join.call(raw.subarray(0, 64), ',');
        bad[i] = bad[i]?.sig === sig ? { sig, n: bad[i].n + 1 } : { sig, n: 1 };
        if (bad[i].n >= BAD_EGG_READS) continue;
      }
      // slot 0 must hold a Pokémon. After it, the first slot that doesn't ends the party: empty slots hold blank
      // data (encryption constant 0, species 0), zeros or what was there before (readGen67 confirms a shrink).
      if (i === 0) return null;
      break;
    }
    if (bad) delete bad[i]; // a good read: a Bad Egg there has to be seen several times anew
    // the same Pokémon twice: read while the party menu swaps two slots
    if (party.some((x) => x.pid === m.pid && x.ec === m.ec)) return null;
    party.push(m);
  }
  // (only Bad Eggs – another update's address reads as garbage that never changes: no party)
  return party.length ? party : null;
}

// ---- the party's order and count ----------------------------------------------------------------------------------
// The games keep the team as a party object { 6 pointers, u8 count } in front of six Pokémon objects { vtable, → box
// data, → party stats, … } (checked live in Y 1.0, Omega Ruby 1.0, Sun 1.0 and Ultra Moon 1.0, US cartridges): the
// party object 0x8C before the first slot's box data, each Pokémon object 0x40 before its own, the slots 0x1E4 apart
// – the known party address is the first object's box data. The objects never move; rearranging the party in the game
// (the party menu's "move", Sun 1.0) only swaps the pointers – and the empty slots' pointers too. Read in memory order,
// the team showed in its old order, and a catch went into an object behind an empty one: it was never read (#79, #81
// – and why "save, reset, load" helped in X and Omega Ruby, #37: a loaded save builds the objects in order again). So
// the slots are taken in the order the party object says, as many as its count – when its six pointers point at the six
// objects (one each) and each object at its own slot; anything else: memory order, as before.
export const PARTY_LEAD = 0x8c;
const MON_HEAD = 0x40;

/**
 * The six slots in the game's order (`whole`: PARTY_LEAD + PARTY_BYTES read at `addr` - PARTY_LEAD, `addr` the party
 * address): → { region (PARTY_BYTES, the slots after the count empty), count, order (memory slot of each) } – or null
 * when the party object in front of the slots isn't one.
 */
export function orderedSlots(whole, addr) {
  if (!whole || whole.length < PARTY_LEAD + PARTY_BYTES) return null;
  const count = whole[0x18];
  if (count > 6) return null;
  const order = [];
  for (let i = 0; i < 6; i++) {
    const off = u32(whole, i * 4) - (addr - MON_HEAD);
    const j = off / SLOT_STRIDE;
    if (off < 0 || !Number.isInteger(j) || j > 5 || order.includes(j)) return null;
    // (the object points at its own box data and party stats)
    const obj = PARTY_LEAD - MON_HEAD + j * SLOT_STRIDE;
    if (u32(whole, obj + 4) !== ((addr + j * SLOT_STRIDE) >>> 0) || u32(whole, obj + 8) !== ((addr + j * SLOT_STRIDE + STATS_OFFSET) >>> 0)) return null;
    order.push(j);
  }
  const region = new Uint8Array(PARTY_BYTES);
  for (let i = 0; i < count; i++) region.set(whole.subarray(PARTY_LEAD + order[i] * SLOT_STRIDE, PARTY_LEAD + (order[i] + 1) * SLOT_STRIDE), i * SLOT_STRIDE);
  return { region, count, order };
}

/** Memory regions of a 3DS address-table entry: the party at every known update's address, its party object in front. */
export function regions67(entry) {
  return (entry.partyAddrs || []).map((a) => ({ addr: hex(a.addr ?? a) - PARTY_LEAD, len: PARTY_LEAD + PARTY_BYTES }));
}

/**
 * The party's six slots at `addr` as the game orders them (orderedSlots), else in memory order – from the region with
 * the party object when it was read, else the slots alone. → { region, ordered } (region null: nothing read there)
 */
function slotsAt(read, addr) {
  const whole = read(addr - PARTY_LEAD, PARTY_LEAD + PARTY_BYTES);
  const ord = orderedSlots(whole, addr);
  if (ord) return { region: ord.region, ordered: ord };
  return { region: whole ? whole.subarray(PARTY_LEAD) : read(addr, PARTY_BYTES), ordered: null };
}

// ---- finding the party object (Gen 6) -------------------------------------------------------------------------------
// The game keeps its team in one party object: the six RAM slots, then u32 6 (how many it holds at most) and u32 the
// count (checked live in Omega Ruby 1.0: 0x08CF727C, `06 00 00 00 01 00 00 00` right behind the slots with Torchic; the
// party menu shows what is written there). Over the whole heap of Omega Ruby 1.0 (a new game, with a cold start and
// after a loaded state alike) exactly that one place has it – the save data's copy of the team (0x08C7D4CC) has the
// box layout (0x104 per Pokémon) and no such tail. Where no known address holds the team, souldew looks for that.
export const PARTY_TAIL = 8;

/** The team of a party object at `o` in `b` (slots, then u32 6, u32 count = the Pokémon read) – or null. */
export function partyObjectAt(b, o, gen) {
  if (!b || o < 0 || o + PARTY_BYTES + PARTY_TAIL > b.length) return null;
  if (u32(b, o + PARTY_BYTES) !== 6) return null;
  const count = u32(b, o + PARTY_BYTES + 4);
  if (count < 1 || count > 6) return null;
  const party = partyFromRegion(b.subarray(o, o + PARTY_BYTES), gen);
  return party && party.length === count ? party : null;
}

/** The party objects in one window of memory (`b` read at `addr`) → [{ addr, party }]. */
export function scanPartyObjects(addr, b, gen) {
  const out = [];
  if (!b) return out;
  for (let o = 0; o + PARTY_BYTES + PARTY_TAIL <= b.length; o += 4) {
    // (the tail first: two words, cheap – the slots are decrypted only behind one)
    if (b[o + PARTY_BYTES] !== 6 || b[o + PARTY_BYTES + 1] || b[o + PARTY_BYTES + 2] || b[o + PARTY_BYTES + 3]) continue;
    const party = partyObjectAt(b, o, gen);
    if (party) out.push({ addr: (addr + o) >>> 0, party });
  }
  return out;
}

const PARTY_WINDOW = 0x10000;
const PARTY_STEP = PARTY_WINDOW - 0x1000; // (a party object is 0xB60 bytes: every one lies whole in some window)
const PARTY_PER_ROUND = 5; // windows per read (the player watches 16 regions at most: the game's own, the bag and the party found)
/** Gen 6's application heap, where the party lives (Omega Ruby 1.0 uses up to ~0x08E00000). */
const HEAP6 = [0x08000000, 0x09000000];

/** The windows to read for the search, the ones next to the known addresses first, in rounds. */
export function ctrPartyPlan(entry) {
  if (entry?.gen !== 6) return [];
  const known = (entry.partyAddrs || []).map((a) => hex(a.addr ?? a)).filter(Boolean);
  const wins = [];
  for (let w = HEAP6[0]; w < HEAP6[1]; w += PARTY_STEP) wins.push(w);
  const dist = (w) => (known.length ? Math.min(...known.map((k) => Math.abs(w + PARTY_WINDOW / 2 - k))) : 0);
  wins.sort((x, y) => dist(x) - dist(y) || x - y);
  const rounds = [];
  for (let i = 0; i < wins.length; i += PARTY_PER_ROUND) rounds.push(wins.slice(i, i + PARTY_PER_ROUND).map((addr) => ({ addr, len: PARTY_WINDOW, name: 'partySearch' })));
  return rounds;
}

const tidSid = (m) => String(m?.key || '').split('-').slice(1).join('-');

/**
 * Search a Gen 6 game's heap for its party object (when no known address holds the team, or to make sure the one read
 * is the game's own). `mem.watch(regions, key)` lets the 3DS player read more memory and resolves once it has; the found
 * party stays watched (key 'party'). Only party objects of the team's trainer count when a team is known (`team` – the
 * game builds other parties for battles), and only when exactly one of them lies away from the known addresses: kept as
 * state.g67Extra = [{ addr, version: null, found: true }] – readGen67 reads it next to the known addresses and moves to
 * it when it is the one that follows the game.
 * → { found: hex | null, why?, windows, candidates } for the diagnostics.
 */
export function locateCtrParty(entry, mem, state, { team = null } = {}) {
  if (entry?.gen !== 6 || typeof mem?.watch !== 'function' || !state) return Promise.resolve(null);
  if (state.g67Search) return state.g67Search;
  const run = async () => {
    const hits = new Map(); // addr → party
    let windows = 0;
    let why = null;
    for (const round of ctrPartyPlan(entry)) {
      if (!(await mem.watch(round, 'partySearch'))) {
        why = 'noMemory';
        break;
      }
      for (const w of round) {
        const b = mem.read(w.addr, w.len);
        if (!b) continue; // (not mapped)
        windows++;
        for (const h of scanPartyObjects(w.addr, b, entry.gen)) hits.set(h.addr, h.party);
      }
    }
    await mem.watch([], 'partySearch');
    const owner = new Set((team || []).map(tidSid).filter(Boolean));
    const knownAt = new Set((entry.partyAddrs || []).map((a) => hex(a.addr ?? a)));
    const mine = [...hits].filter(([, p]) => !owner.size || p.some((m) => owner.has(tidSid(m))));
    // one at a known address only: that is where souldew reads already. One elsewhere (with or without one at a known
    // address – a copy left there that may stand still): read next to them, readGen67 decides by what changes.
    const other = mine.filter(([a]) => !knownAt.has(a));
    const done = { windows, candidates: hits.size };
    const name = (a) => `0x${a.toString(16).toUpperCase()}`;
    if (!other.length && mine.length) return { found: name(mine[0][0]), known: true, ...done };
    if (other.length !== 1) return { found: null, why: why || (other.length ? 'ambiguous' : 'none'), ...done };
    const [addr] = other[0];
    state.g67Extra = [{ addr: name(addr), version: null, found: true }];
    await mem.watch([{ addr, len: PARTY_BYTES, name: 'party' }], 'party');
    return { found: name(addr), ...(mine.length > 1 ? { alongside: mine.length - 1 } : {}), ...done };
  };
  state.g67Search = run().finally(() => {
    state.g67Search = null;
  });
  return state.g67Search;
}

const popcount = (n) => n.toString(2).replace(/0/g, '').length;

/**
 * The update version a running game plays, as addresses.json names it ('1.0', '1.5' …), from what souldew's 3DS player
 * says it started the game with (web/lib/ctrplayer.mjs update() – server/lib/ctrupdate.mjs prepareUpdate): null – no
 * update: '1.0'; one that isn't used (randomized, encrypted, failed): '1.0'; one installed that souldew knows as the
 * latest: its game version. An older update, or a player that doesn't say (undefined): null – not known.
 */
export function runningVersion(update) {
  if (update === undefined) return null;
  if (!update || update.installed === false) return '1.0';
  return update.installed && update.gameVersion ? String(update.gameVersion) : null;
}

/** Polls in a row the locked address holds no party while another one does, before the lock moves there. */
const LOCK_MISSES = 3;
/** Changes seen at another address while the locked one stood still, before the lock moves there. */
const STALE_CHANGES = 2;

/** A 32-bit FNV-1a of a party region: did the bytes change since the last poll? */
function regionSig(b) {
  let h = 0x811c9dc5;
  for (let i = 0; i < b.length; i++) h = Math.imul(h ^ b[i], 0x01000193);
  return h >>> 0;
}

/**
 * Read the party of a running Gen 6/7 game: every known update's address is read on each poll, and the one that holds
 * a party is locked for the session.
 *  - `state.ctrVersion` (runningVersion): the update souldew knows the game runs – its address is taken first.
 *  - The lock is checked on every poll: when its party stands still while another address's party changes (twice), it
 *    was a leftover copy and the lock moves; when it holds no party for a few polls while another address does, too
 *    (ticket #35). Each move goes into `state.g67Log` ({ from, to, why: 'update' | 'stale' | 'invalid' | 'grew' }) for
 *    the diagnostics.
 *  - A place that holds the locked team and more, and just changed, wins at once ('grew': a catch the locked place
 *    doesn't show). `state.g67Extra`: party objects found in the heap (locateCtrParty), read like the known addresses.
 * @returns {{party, badges?, version}|null}
 */
export function readGen67(entry, read, state = {}) {
  // (a party object found by locateCtrParty is read next to the known addresses)
  const addrs = [...(entry.partyAddrs || []), ...(state.g67Extra || [])];
  if (!addrs.length) return null;
  const seen = (state.g67Seen ||= {});
  const cands = addrs.map((a, i) => {
    const at = hex(a.addr ?? a);
    const { region, ordered } = slotsAt(read, at);
    // (diagnostics: the party rearranged in the game – read in the game's order, not memory order; once per order)
    if (ordered && ordered.order.some((j, k) => j !== k) && state.g67Order !== ordered.order.join('')) {
      state.g67Order = ordered.order.join('');
      (state.g67Log ||= []).push({ from: a.version || null, to: a.version || null, why: 'order', order: state.g67Order, count: ordered.count });
    }
    // (Bad Egg counters per address: the update's addresses are tried in turn)
    const bad = ((state.g67Bad ||= {})[i] ||= {});
    const rejected = state.onDiag ? [] : null;
    const party = partyFromRegion(region, entry.gen, bad, rejected);
    // (diagnostics, only when it changes – #78: how many Pokémon were read at which place, and the slots that held data
    // but were turned down)
    if (state.onDiag && (party || rejected.length) && (i === state.g67 || rejected.length)) {
      const note = JSON.stringify([i, party?.map((m) => m.species) || [], rejected.map((x) => [x.slot, x.why, x.status, x.level])]);
      if (note !== (state.g67Notes ||= {})[i]) {
        state.g67Notes[i] = note;
        state.onDiag({ type: 'party3ds', version: a.version || (a.found ? 'found' : null), count: party?.length || 0, species: party?.map((m) => m.species) || [], rejected });
      }
    }
    const sig = party ? regionSig(region.subarray(0, PARTY_BYTES)) : null;
    // (`fresh`: the first read at this place – a party object the heap search just found; the place a search found
    // before it had other bytes, and that is no change)
    const fresh = seen[i]?.at !== at;
    const changed = !!party && !fresh && seen[i]?.sig != null && seen[i].sig !== sig;
    seen[i] = { sig, at };
    return { i, a, party, changed, fresh };
  });
  const lock0 = state.g67 != null ? cands[state.g67] : null;
  // (a party object the search found counts only while it is the player's – one of the locked team's trainer: a heap
  // block reused for another party later, an opponent's, is never read as the team)
  const owner = new Set((lock0?.party || []).map(tidSid));
  for (const c of cands) if (c.party && c.a.found && c !== lock0 && owner.size && !c.party.some((m) => owner.has(tidSid(m)))) c.party = null;
  const valid = cands.filter((c) => c.party);
  if (!valid.length) return null;
  const pref = state.ctrVersion ? cands.find((c) => c.a.version === state.ctrVersion && c.party) : null;
  const lock = lock0;
  let pick;
  let why = null;
  if (lock?.party) {
    state.g67Miss = 0;
    const moving = valid.find((c) => c !== lock && c.changed);
    if (lock.changed) state.g67Stale = 0;
    else if (moving) state.g67Stale = (state.g67Stale || 0) + 1;
    // another place holds the locked team and more (a catch the locked place doesn't show): that one is the game's
    const keys = new Set(lock.party.map((m) => m.key));
    // (every Pokémon the locked place has shown this session: a Pokémon new to it is a catch, one it showed before –
    // deposited in the PC since – is no reason to move to a place that still has it)
    const shown = state.g67Keys || {};
    const grew = valid.find((c) => c !== lock && c.party.length > lock.party.length && lock.party.every((m) => c.party.some((x) => x.key === m.key)) && !c.party.every((m) => keys.has(m.key)));
    // A party object the heap search just found that already holds the catch wins on its first read (3.2.2, ticket #98:
    // the search runs when a wild battle ends and before "not caught?" is asked – by then the catch is usually in the
    // game's party, and waiting for that place to change again kept the catch hidden until the next battle)
    const caught = !!grew && grew.fresh && !!grew.a.found && grew.party.every((m) => keys.has(m.key) || !shown[m.key]);
    if (moving && state.g67Stale >= STALE_CHANGES) [pick, why] = [moving, 'stale'];
    else if (grew && (grew.changed || caught)) [pick, why] = [grew, 'grew'];
    // (locked before the update was known – never back once a stale copy was left)
    else if (pref && pref !== lock && !state.g67Moved) [pick, why] = [pref, 'update'];
    else pick = lock;
  } else if (lock) {
    state.g67Miss = (state.g67Miss || 0) + 1;
    if (state.g67Miss < LOCK_MISSES) return null;
    [pick, why] = [pref || valid[0], 'invalid'];
  } else pick = pref || valid[0];
  if (lock && pick !== lock) {
    (state.g67Log ||= []).push({ from: lock.a.version || (lock.a.found ? 'found' : null), to: pick.a.version || (pick.a.found ? 'found' : null), why });
    if (why === 'stale' || why === 'grew') state.g67Moved = true;
    state.g67Stale = 0;
    state.g67Miss = 0;
    state.g67Len = 0;
    state.g67Shrink = null;
  }
  state.g67 = pick.i;
  const { party, a } = pick;
  for (const m of party) (state.g67Keys ||= {})[m.key] = 1;
  // fewer Pokémon than last time: only once a second read agrees (a slot the game is rewriting ends the party early)
  const sig = party.map((m) => m.key).join();
  if (state.g67Len && party.length < state.g67Len && state.g67Shrink !== sig) {
    state.g67Shrink = sig;
    return null;
  }
  state.g67Shrink = null;
  state.g67Len = party.length;
  const res = { party, version: a.version || null };
  if (a.badges) {
    const b = read(hex(a.badges), 1);
    if (b) res.badges = popcount(b[0]);
  }
  return res;
}

// ---- battles ------------------------------------------------------------------------------------------------------
// The battle keeps its Pokémon unencrypted (Pokémon Stream Tool, Readek: Raw Pokemon Battle.mjs / Battle Pokemon.mjs –
// checked live in Omega Ruby: Torchic 17/20 and the wild Poochyena 10/15 at 0x08204200 / 0x08204444): blocks of 580
// bytes (Gen 6) / 816 (Gen 7) from the battle's base address, in each { u32 exp, u16 species +4, u16 max HP +6,
// u16 HP +8, u8 level +0x10, u8 battle slot +0x11 (0–5 the player's side, 12–17 the opponent's) }. Gen 6 has one base
// per battle kind (wild / trainer) and clears it after the battle; Gen 7 uses one base for both and leaves the last
// battle in memory, so two flags say whether a battle runs and whether it is a trainer's.
const BATTLE_BLOCKS = 12;
// Gen 6 keeps the battlers twice: the player's team and the opponents' (blocks 0…n-1), then the same again (n…2n-1) –
// the battle's own copy, which changes ~4 s before the first one (the HP bar on screen follows the first). Read with
// room for both of a 6-on-6 battle (checked live in Pokémon Y 1.0: 3 of the player's + Shauna's Chespin at 0–3, the
// copy at 4–7; ticket #90's Omega Ruby wild battle: 6 + 1, the copy from block 7).
const BATTLE_BLOCKS_6 = 24;
// The battler's form right now (a Mega Evolution, Primal Reversion, a form the battle changes – Pokémon Stream Tool,
// Readek: Raw Pokemon Battle.mjs formIndex, 1/2 for Mega X/Y): one byte at +0x14B (Gen 6) / +0x231 (Gen 7). Taken only
// when it names a form shared/forms.mjs knows of that species – shown, never counted.
const BATTLE_FORM = { 6: 0x14b, 7: 0x231 };
// Who is out (Gen 6, found by souldew in Pokémon Y 1.0 with scripted switches – ticket #90): u16 at +0x152 is the turn
// the battler was last sent out on – 0 for the lead, 10000 while it hasn't been out in this battle. Sending it in again
// sets it anew, the one sent after a knockout too, so the one sent out last is the one out. (The block order and the
// slot byte at +0x11 never change in a battle.) Gen 7 keeps it elsewhere – not known; there the battle's party table
// tells (outByTable), else the HP changes.
const SENT_OUT = { 6: 0x152 };
const NEVER_OUT = 10000;
// The four moves' PP (Gen 6: 14 bytes a move from +0x10E, { u16 move, u8 PP, u8 max PP, … } twice): only the one out
// uses them up (Pokémon Y 1.0: Scratch 35 → 34 in Fennekin's block alone).
const MOVE_PP = { 6: { at: 0x110, step: 14 } };

const blocksOf = (entry) => entry.battle.blocks || (entry.gen === 6 ? BATTLE_BLOCKS_6 : BATTLE_BLOCKS);

export function battleRegions(entry) {
  const b = entry?.battle;
  if (!b) return [];
  const len = (b.stride || 580) * blocksOf(entry);
  const bases = [b.wild, b.trainer].filter(Boolean).map(hex).filter((v, i, a) => a.indexOf(v) === i);
  return [
    ...bases.map((addr) => ({ addr, len, name: 'battle' })),
    ...[b.inBattle, b.isTrainer].filter(Boolean).map((a) => ({ addr: hex(a), len: 1, name: 'battleFlag' })),
    ...(b.partyTable ? [{ addr: hex(b.partyTable), len: 4 * 6, name: 'battleTable' }] : []),
  ];
}

function battleMons(bytes, stride, gen, blocks = BATTLE_BLOCKS) {
  const out = [];
  if (!bytes) return out;
  for (let i = 0; i < blocks && (i + 1) * stride <= bytes.length; i++) {
    const o = i * stride;
    const species = u16(bytes, o + 4);
    const maxHp = u16(bytes, o + 6);
    const hp = u16(bytes, o + 8);
    const level = bytes[o + 0x10];
    const slot = bytes[o + 0x11];
    if (!species || species > (gen >= 7 ? 807 : 721) || !maxHp || maxHp > 999 || hp > maxHp || level < 1 || level > 100) continue;
    const f = BATTLE_FORM[gen] && BATTLE_FORM[gen] < stride ? bytes[o + BATTLE_FORM[gen]] : 0;
    const form = f > 0 && f < 32 && (formSpriteId(species, f) !== species || formKind(species, f, gen)) ? f : 0;
    const sent = SENT_OUT[gen] ? u16(bytes, o + SENT_OUT[gen]) : null;
    const pp = MOVE_PP[gen] ? [0, 1, 2, 3].reduce((s, k) => s + bytes[o + MOVE_PP[gen].at + k * MOVE_PP[gen].step], 0) : null;
    out.push({ species, maxHp, hp, level, slot, block: i, exp: u32(bytes, o), sent, pp, ...(form ? { form } : {}) });
  }
  return out;
}

const sameBattler = (a, b) => a.species === b.species && a.level === b.level && a.maxHp === b.maxHp && a.slot === b.slot;

/**
 * Gen 6: the first copy of the battlers, each with `sent` from whichever copy has it newest (the battle's own copy runs
 * ahead). The copy starts at the first block that repeats block 0; a block counts as part of it only where it repeats
 * its twin of the first copy (whatever lies behind the copy is no battler). No copy found: the first 12 blocks.
 */
function gen6Battlers(mons) {
  const first = mons[0];
  const n = first && first.block === 0 ? mons.find((m) => m.block > 0 && m.exp === first.exp && sameBattler(m, first))?.block : undefined;
  if (!n) return mons.filter((m) => m.block < BATTLE_BLOCKS);
  const byBlock = new Map(mons.filter((m) => m.block < n).map((m) => [m.block, { ...m }]));
  for (const m of mons) {
    const twin = m.block >= n && m.block < 2 * n ? byBlock.get(m.block - n) : null;
    if (!twin || !sameBattler(twin, m)) continue;
    const ok = (v) => v !== null && (v === NEVER_OUT || v < 1000);
    if (ok(m.sent) && (!ok(twin.sent) || twin.sent === NEVER_OUT || (m.sent !== NEVER_OUT && m.sent > twin.sent))) twin.sent = m.sent;
  }
  return [...byBlock.values()];
}

/**
 * Gen 6: the player's battler sent out last (+0x152) – or null when that doesn't single one out. Two can share the
 * newest turn: one sent in on the very first turn shares the lead's 0 (seen in Omega Ruby: Pikachu for Torchic before
 * either moved – the lead's block doesn't change at all), and a double battle's two leads do. The one whose turn was
 * seen to change last breaks the tie (`seen`, kept per battle: slot → turn, `last`); unseen, it stays open.
 */
function sentOutLast(mine, seen) {
  const ok = (m) => m.sent !== null && m.sent !== NEVER_OUT && m.sent < 1000;
  for (const m of mine) {
    if (m.sent === null) continue;
    if (seen.sent[m.slot] !== undefined && seen.sent[m.slot] !== m.sent && ok(m)) seen.last = m.slot;
    seen.sent[m.slot] = m.sent;
  }
  const out = mine.filter(ok);
  if (!out.length) return null;
  const top = Math.max(...out.map((m) => m.sent));
  const at = out.filter((m) => m.sent === top);
  return at.length === 1 ? at[0] : at.find((m) => m.slot === seen.last) || null;
}

/**
 * Who is out where the battle doesn't say (Gen 7, or a Gen 6 battle whose +0x152 doesn't single one out): the lead at the
 * start – the first of the party that can fight, as the game sends it – then the last one whose HP dropped or whose PP
 * went down (only the one out takes hits and uses moves; a Potion or an Ether on another raises them); once it is down,
 * the first one still standing. Kept in state.g67Out per battle (a new opponent line-up or a read without a battle
 * starts anew). → the battler, or null.
 */
function outByChanges(mine, sig, state, partyIndex) {
  let st = state.g67Out;
  const standing = (m) => m.hp > 0;
  const lead = () => [...mine].sort((a, b) => (partyIndex(a) < 0 ? 99 : partyIndex(a)) - (partyIndex(b) < 0 ? 99 : partyIndex(b)) || a.slot - b.slot).find(standing) || mine[0];
  if (!st || st.sig !== sig) st = state.g67Out = { sig, hp: {}, pp: {}, out: lead().slot };
  let pick = null;
  for (const m of mine) {
    const hpDrop = st.hp[m.slot] !== undefined && m.hp < st.hp[m.slot];
    const ppDrop = m.pp !== null && st.pp[m.slot] !== undefined && m.pp < st.pp[m.slot];
    if (ppDrop || (hpDrop && !pick)) pick = m;
    st.hp[m.slot] = m.hp;
    if (m.pp !== null) st.pp[m.slot] = m.pp;
  }
  if (pick) st.out = pick.slot;
  let me = mine.find((m) => m.slot === st.out) || lead();
  if (!standing(me) && mine.some(standing)) {
    me = lead();
    st.out = me.slot;
  }
  return me;
}

// Gen 7 (#90): the battle's party – six pointers to the player's battlers in the battle's own order (Multi-
// PokemonFramework, semaj14: Battle::offset 0x30000484 in Sun/Moon and Ultra Sun/Ultra Moon; the battler's block starts
// 8 bytes after where it points). The battle swaps its members when one is sent in, so the first is the one out in a
// single battle (the same as Brilliant Diamond's BTL_PARTY.SwapMembers). Not seen live by souldew (no 3DS game to test
// with), so it is taken strictly: every pointer must name one of the player's blocks, each once, all of them; and it is
// trusted only once its first member was seen to change within a battle (until then the HP guess stays, as before).
// A battler that can't be out (third or later in the order) taking a hit means the table doesn't say who is out in
// this game: it isn't used again until the game is started anew.
function tableOrder(entry, read, mons, mine) {
  const b = entry.battle;
  const raw = read(hex(b.partyTable), 4 * 6);
  if (!raw || raw.length < 4 * 6) return null;
  const base = hex(b.wild || b.trainer);
  const stride = b.stride || 580;
  const order = [];
  let end = false;
  for (let i = 0; i < 6; i++) {
    const p = u32(raw, i * 4);
    if (!p) {
      end = true;
      continue;
    }
    const off = p + 8 - base;
    if (end || off < 0 || off % stride || off / stride >= BATTLE_BLOCKS) return null;
    const m = mine.find((x) => x.block === off / stride);
    if (!m || order.includes(m)) return null;
    order.push(m);
  }
  return order.length && order.length === mine.length && mons.length ? order : null;
}

function outByTable(entry, read, mons, mine, sig, state) {
  if (!entry.battle.partyTable || state.g67TableBad) return null;
  const order = tableOrder(entry, read, mons, mine);
  let t = state.g67Table;
  if (!t || t.sig !== sig) t = state.g67Table = { sig, first: null, hp: {} };
  if (!order) return null;
  if (t.first !== null && order[0].block !== t.first) state.g67TableOk = true;
  t.first = order[0].block;
  if (state.g67TableOk) {
    for (const m of order.slice(2)) {
      if (t.hp[m.block] !== undefined && m.hp < t.hp[m.block]) {
        state.g67TableBad = true;
        return null;
      }
    }
  }
  for (const m of order) t.hp[m.block] = m.hp;
  return state.g67TableOk ? order[0] : null;
}

/**
 * The battle running now: { kind: 'wild' | 'trainer', enemy: { species, level, hp, maxHp }, active: { index, hp,
 * maxHp, guess? } | null } (the shape of shared/live/parse.mjs readLiveBattle) – or null outside battle. `party` maps
 * the player's battler to its party slot (species, level and max HP – the battle copy has no PID). `guess`: who is out
 * is souldew's best guess (the battle doesn't say, and more than one could be out) – the battle helper lets the player
 * tap the right one. `state` (kept across polls of one game): what the guess follows.
 */
export function readGen67Battle(entry, read, party = null, state = {}) {
  const b = entry?.battle;
  if (!b) return null;
  const stride = b.stride || 580;
  // Gen 7 keeps the opponents' battlers after the player's 12 (Ultra Sun: a wild Yungoos at block 12, slot 12)
  const blocks = blocksOf(entry);
  // (a reader that has only the first 12 blocks: those)
  const readBlocks = (base) => read(hex(base), stride * blocks) || (blocks > BATTLE_BLOCKS ? read(hex(base), stride * BATTLE_BLOCKS) : null);
  let kind = null;
  let mons = [];
  if (b.inBattle) {
    // Gen 7: the flags decide, the one base holds wild and trainer battles alike
    const flag = read(hex(b.inBattle), 1);
    const trainer = flag && flag[0] && b.isTrainer ? read(hex(b.isTrainer), 1) : null;
    if (flag && flag[0]) {
      kind = trainer && trainer[0] ? 'trainer' : 'wild';
      mons = battleMons(readBlocks(b.wild || b.trainer), stride, entry.gen, blocks);
    }
  } else {
    for (const [k, base] of [['wild', b.wild], ['trainer', b.trainer]]) {
      if (!base) continue;
      let m = battleMons(readBlocks(base), stride, entry.gen, blocks);
      if (entry.gen === 6) m = gen6Battlers(m);
      // a battle needs both sides
      if (m.some((x) => x.slot < 6) && m.some((x) => x.slot >= 12)) {
        kind = k;
        mons = m;
        break;
      }
    }
  }
  // the player's battlers, one per slot (Gen 7 reads 24 blocks: the first of a slot)
  const mine = mons.filter((x, i) => x.slot < 6 && mons.findIndex((y) => y.slot === x.slot) === i);
  const foes = mons.filter((x) => x.slot >= 12);
  if (!kind || !mine.length || !foes.length) {
    state.g67Out = state.g67Sent = state.g67Table = null;
    return null;
  }
  const alike = (p, m) => p && p.species === m.species && p.level === m.level && p.maxHp === m.maxHp;
  // two alike (same species, level and max HP): taken in the battle's slot order
  const partyIndex = (m) => (party ? party.map((p, i) => (alike(p, m) ? i : -1)).filter((i) => i >= 0)[mine.filter((x) => alike(x, m) && x.slot < m.slot).length] ?? -1 : -1);
  const standing = mine.filter((m) => m.hp > 0);
  // (one battle: the same opponents – a trainer's whole team is there from the start)
  const sig = `${kind}:${foes.map((f) => `${f.species}/${f.level}/${f.maxHp}`).join()}`;
  if (state.g67Sent?.sig !== sig) state.g67Sent = { sig, sent: {}, last: null };
  let me = sentOutLast(mine, state.g67Sent) || outByTable(entry, read, mons, mine, sig, state);
  let guess = false;
  if (me && me.hp === 0 && standing.length) me = null; // down: the next one is still to be chosen
  if (!me) {
    me = outByChanges(mine, sig, state, partyIndex);
    guess = standing.length > 1;
  } else state.g67Out = null;
  const foe = foes.find((x) => x.hp > 0) || foes[0];
  const index = partyIndex(me);
  return {
    kind,
    enemy: { species: foe.species, level: foe.level, hp: foe.hp, maxHp: foe.maxHp, ...(foe.form ? { form: foe.form } : {}) },
    active: index >= 0 ? { index, hp: me.hp, maxHp: me.maxHp, ...(guess ? { guess: true } : {}) } : null,
  };
}


/**
 * Why no team is read (diagnostics – ticket #21: a team that wasn't found after reopening a game): per known update
 * address whether its memory arrived and what slot 0 holds there ('empty' – zeros, 'ok' – a Pokémon, 'checksum' – data
 * that fails its checksum – garbage, not a Pokémon; 'invalid' – passes it but isn't a party Pokémon, e.g. a blank slot
 * before the first Pokémon; 'unread' – no memory there), and the zone.
 * Nothing about the Pokémon itself.
 */
export function probeGen67(entry, read) {
  const addrs = (entry?.partyAddrs || []).map((a) => {
    const at = hex(a.addr ?? a);
    const region = read(at, PARTY_BYTES);
    if (!region || region.length < PARTY_BYTES) return { version: a.version || null, slot0: 'unread' };
    // (the party object in front, when it was read: the game's order of the memory slots and the count – '102/3' – or
    // 'none' when it isn't one)
    const whole = read(at - PARTY_LEAD, PARTY_LEAD + PARTY_BYTES);
    const ord = whole ? orderedSlots(whole, at) : null;
    const order = whole ? { order: ord ? `${ord.order.join('')}/${ord.count}` : 'none' } : {};
    const raw = slotBytes(region, 0);
    if (raw.every((b) => b === 0)) return { version: a.version || null, slot0: 'empty', ...order };
    if (!decryptPK6(raw).checksumOk) return { version: a.version || null, slot0: 'checksum', ...order };
    return { version: a.version || null, slot0: pk6Mon(raw, entry.gen) ? 'ok' : 'invalid', ...order };
  });
  const z = entry?.zoneAddr ? read(hex(entry.zoneAddr), 2) : null;
  return { addrs, zone: z && z.length >= 2 ? u16(z, 0) : null };
}
