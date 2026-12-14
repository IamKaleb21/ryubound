// Input guard for rust/adapter/party5.ts: only the shapes the port handles reach it.
// It is also loaded by the generated `index.cjs` before Rust is called, so its errors are part of
// the recorded behavior and the port never repeats a check.
const HEX = /^(?:[0-9a-f]{2})*$/;
const SIZES = [136, 220, 236];

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function bytes(name: string, hex: unknown): void {
  if (typeof hex !== 'string') throw new TypeError(`${name}: hex must be a string`);
  if (!HEX.test(hex)) throw new TypeError(`${name}: hex must be lowercase byte pairs`);
}

function tables(name: string, value: unknown): void {
  if (value === null || value === undefined) return;
  if (!isObject(value)) throw new TypeError(`${name}: tables must be an object or null`);
  const { shinyOdds, maxAbility, sp5 } = value;
  if (shinyOdds !== undefined && shinyOdds !== null && typeof shinyOdds !== 'number') {
    throw new TypeError(`${name}: tables.shinyOdds must be a number or null`);
  }
  if (maxAbility !== undefined && maxAbility !== null && typeof maxAbility !== 'number') {
    throw new TypeError(`${name}: tables.maxAbility must be a number or null`);
  }
  if (sp5 === undefined || sp5 === null) return;
  if (!isObject(sp5)) throw new TypeError(`${name}: tables.sp5 must be an object or null`);
  if (!Array.isArray(sp5.map)) throw new TypeError(`${name}: tables.sp5.map must be an array`);
  for (let i = 0; i < sp5.map.length; i++) {
    const v = sp5.map[i];
    if (v !== null && !Number.isInteger(v)) {
      throw new TypeError(`${name}: tables.sp5.map entries must be integers or null`);
    }
  }
  if (typeof sp5.max !== 'number') throw new TypeError(`${name}: tables.sp5.max must be a number`);
  if (sp5.fake !== undefined && sp5.fake !== null && !isObject(sp5.fake)) {
    throw new TypeError(`${name}: tables.sp5.fake must be an object or null`);
  }
  if (sp5.items !== undefined && sp5.items !== null && !isObject(sp5.items) && !Array.isArray(sp5.items)) {
    throw new TypeError(`${name}: tables.sp5.items must be an array, an object or null`);
  }
}

export function gen5Status(status: unknown): void {
  if (typeof status !== 'number') throw new TypeError('gen5Status: status must be a number');
}

export function parseMon5(hex: string, tbls: unknown): void {
  bytes('parseMon5', hex);
  if (!SIZES.includes(hex.length / 2)) throw new RangeError('parseMon5: expected 136, 220 or 236 bytes');
  tables('parseMon5', tbls);
}

export function readParty5(ramHex: string, tbls: unknown): void {
  bytes('readParty5', ramHex);
  tables('readParty5', tbls);
}

export function scanParty5(ramHex: string, tbls: unknown, limit: unknown): void {
  bytes('scanParty5', ramHex);
  tables('scanParty5', tbls);
  if (typeof limit !== 'number') throw new TypeError('scanParty5: limit must be a number');
}

export function ownedCopy5(ramHex: string, tbls: unknown): void {
  bytes('ownedCopy5', ramHex);
  tables('ownedCopy5', tbls);
}

export function playerParty5(party: unknown, opts: unknown): void {
  if (!Array.isArray(party)) throw new TypeError('playerParty5: party must be an array');
  for (const m of party) {
    if (!isObject(m)) throw new TypeError('playerParty5: party members must be objects');
  }
  if (!isObject(opts)) throw new TypeError('playerParty5: opts must be an object');
}

export function keyClones(party: unknown, prev: unknown): void {
  if (!Array.isArray(party)) throw new TypeError('keyClones: party must be an array');
  for (const m of party) {
    if (!isObject(m)) throw new TypeError('keyClones: party members must be objects');
  }
  if (prev === null || prev === undefined) return;
  if (!isObject(prev)) throw new TypeError('keyClones: state must be an object or null');
  if (prev.clones !== null && prev.clones !== undefined && !isObject(prev.clones)) {
    throw new TypeError('keyClones: state.clones must be an object or null');
  }
  if (prev.clonesPending !== null && prev.clonesPending !== undefined && !isObject(prev.clonesPending)) {
    throw new TypeError('keyClones: state.clonesPending must be an object or null');
  }
}

export function confirmFaints(party: unknown, prev: unknown, held: unknown): void {
  if (!Array.isArray(party)) throw new TypeError('confirmFaints: party must be an array');
  if (!isObject(prev)) throw new TypeError('confirmFaints: prev must be an object');
  if (!isObject(prev.hp)) throw new TypeError('confirmFaints: prev.hp must be an object');
  if (!Array.isArray(prev.zero)) throw new TypeError('confirmFaints: prev.zero must be an array');
  if (typeof held !== 'boolean') throw new TypeError('confirmFaints: held must be a boolean');
}

export function settled(party: unknown, prev: unknown): void {
  if (!Array.isArray(party)) throw new TypeError('settled: party must be an array');
  for (const m of party) {
    if (!isObject(m)) throw new TypeError('settled: party members must be objects');
    if (typeof m.key !== 'string' || !m.key) throw new TypeError('settled: party members need a key');
    if (!Number.isInteger(m.level)) throw new TypeError('settled: party members need an integer level');
    if (!Number.isInteger(m.maxHp)) throw new TypeError('settled: party members need an integer maxHp');
  }
  if (!isObject(prev)) throw new TypeError('settled: state must be an object');
  if (prev.stats !== null && prev.stats !== undefined) {
    if (!Array.isArray(prev.stats)) throw new TypeError('settled: state.stats must be an array or null');
    for (const e of prev.stats) {
      if (!Array.isArray(e) || typeof e[0] !== 'string' || typeof e[1] !== 'string') {
        throw new TypeError('settled: state.stats entries must be [key, "level:maxHp"] pairs');
      }
    }
  }
  if (prev.pending !== null && prev.pending !== undefined && typeof prev.pending !== 'string') {
    throw new TypeError('settled: state.pending must be a string or null');
  }
}
