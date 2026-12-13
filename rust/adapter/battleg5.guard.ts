// Input guard for rust/adapter/battleg5.ts: only the shapes the port handles reach it. It is also
// loaded by the generated `index.cjs` before Rust is called, so its errors are part of the recorded
// behavior and the port never repeats a check.
const HEX = /^(?:[0-9a-f]{2})*$/;

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function hexBytes(name: string, hex: unknown): void {
  if (typeof hex !== 'string') throw new TypeError(`${name}: hex must be a string`);
  if (!HEX.test(hex)) throw new TypeError(`${name}: hex must be lowercase byte pairs`);
}

function mons(name: string, value: unknown): void {
  if (!Array.isArray(value)) throw new TypeError(`${name}: mons must be an array`);
  for (const m of value) {
    if (!isObject(m)) throw new TypeError(`${name}: each mon must be an object`);
    if (typeof m.key !== 'string') throw new TypeError(`${name}: each mon needs a string key`);
    for (const field of ['pid', 'species', 'level', 'hp', 'maxHp', 'status']) {
      if (!Number.isInteger(m[field])) throw new TypeError(`${name}: each mon needs an integer ${field}`);
    }
    if (typeof m.shiny !== 'boolean') throw new TypeError(`${name}: each mon needs a boolean shiny`);
    if (typeof m.isEgg !== 'boolean') throw new TypeError(`${name}: each mon needs a boolean isEgg`);
    if (!Array.isArray(m.moves) || m.moves.some((x) => !Number.isInteger(x))) {
      throw new TypeError(`${name}: each mon needs integer move numbers`);
    }
    if (m.gender !== undefined && m.gender !== null && typeof m.gender !== 'string') {
      throw new TypeError(`${name}: each mon's gender must be a string or null`);
    }
    if (m.form !== undefined && m.form !== null && !Number.isInteger(m.form)) {
      throw new TypeError(`${name}: each mon's form must be an integer or null`);
    }
  }
}

function copies(name: string, value: unknown): void {
  if (!Array.isArray(value)) throw new TypeError(`${name}: copies must be an array`);
  for (const c of value) {
    if (!Array.isArray(c) || c.length !== 2 || !Number.isInteger(c[0]) || !Number.isInteger(c[1])) {
      throw new TypeError(`${name}: copies entries must be [address, count] integer pairs`);
    }
  }
}

function battleCopies(name: string, value: unknown): void {
  if (!Array.isArray(value)) throw new TypeError(`${name}: copies must be an array`);
  for (const c of value) {
    if (!isObject(c) || !Number.isInteger(c.addr)) {
      throw new TypeError(`${name}: copies entries must be { addr, mons } objects`);
    }
    mons(`${name}.copies`, c.mons);
  }
}

export function battle5Status(hex: unknown): void {
  hexBytes('battle5Status', hex);
}

export function battle5Structs(
  heapHex: unknown,
  base: unknown,
  list: unknown,
  cps: unknown,
  prev: unknown,
  scan: unknown,
): void {
  hexBytes('battle5Structs', heapHex);
  if (!Number.isInteger(base)) throw new TypeError('battle5Structs: base must be an integer address');
  mons('battle5Structs', list);
  copies('battle5Structs', cps);
  if (typeof scan !== 'boolean') throw new TypeError('battle5Structs: scan must be a boolean');
  if (prev === null || prev === undefined) return;
  if (!isObject(prev)) throw new TypeError('battle5Structs: state must be an object or null');
  if (prev.byPid !== null && prev.byPid !== undefined) {
    if (!Array.isArray(prev.byPid)) throw new TypeError('battle5Structs: state.byPid must be an array or null');
    for (const e of prev.byPid) {
      if (!Array.isArray(e) || !Number.isInteger(e[0]) || !Array.isArray(e[1]) || e[1].some((a) => !Number.isInteger(a))) {
        throw new TypeError('battle5Structs: state.byPid entries must be [pid, addresses] pairs');
      }
    }
  }
}

export function battle5Enemy(party: unknown, cps: unknown, prev: unknown, demo: unknown): void {
  mons('battle5Enemy', party);
  battleCopies('battle5Enemy', cps);
  if (typeof demo !== 'boolean') throw new TypeError('battle5Enemy: demo must be a boolean');
  if (prev === null || prev === undefined) return;
  if (!isObject(prev)) throw new TypeError('battle5Enemy: state must be an object or null');
  if (prev.seen !== null && prev.seen !== undefined) {
    if (!Array.isArray(prev.seen)) throw new TypeError('battle5Enemy: state.seen must be an array or null');
    for (const e of prev.seen) {
      if (!Array.isArray(e) || !Number.isInteger(e[0]) || typeof e[1] !== 'string') {
        throw new TypeError('battle5Enemy: state.seen entries must be [address, key] pairs');
      }
    }
  }
  if (prev.stale !== null && prev.stale !== undefined) {
    if (!Array.isArray(prev.stale) || prev.stale.some((s) => typeof s !== 'string')) {
      throw new TypeError('battle5Enemy: state.stale must be an array of strings or null');
    }
  }
}

function orderState(name: string, value: unknown): void {
  if (value === null || value === undefined) return;
  if (!isObject(value)) throw new TypeError(`${name}: order state must be an object or null`);
  if (typeof value.pids !== 'string') throw new TypeError(`${name}: order state.pids must be a string`);
  if (!Array.isArray(value.arrays) || value.arrays.some((a) => !Number.isInteger(a))) {
    throw new TypeError(`${name}: order state.arrays must be integer addresses`);
  }
  if (value.last !== null && value.last !== undefined && !Number.isInteger(value.last)) {
    throw new TypeError(`${name}: order state.last must be an integer or null`);
  }
  if (value.order !== null && value.order !== undefined) {
    if (!Array.isArray(value.order) || value.order.some((i) => !Number.isInteger(i))) {
      throw new TypeError(`${name}: order state.order must be an integer array or null`);
    }
  }
}

export function battle5Fight(
  heapHex: unknown,
  base: unknown,
  party: unknown,
  enemyMons: unknown,
  mineMons: unknown,
  cps: unknown,
  structs: unknown,
  prev: unknown,
  scan: unknown,
): void {
  hexBytes('battle5Fight', heapHex);
  if (!Number.isInteger(base)) throw new TypeError('battle5Fight: base must be an integer address');
  mons('battle5Fight', party);
  if ((party as unknown[]).length < 1) throw new TypeError('battle5Fight: party must not be empty');
  mons('battle5Fight', enemyMons);
  if (mineMons !== null && mineMons !== undefined) mons('battle5Fight', mineMons);
  copies('battle5Fight', cps);
  if (!Array.isArray(structs)) throw new TypeError('battle5Fight: structs must be an array');
  for (const s of structs) {
    if (!Array.isArray(s) || !Number.isInteger(s[0]) || !isObject(s[1])) {
      throw new TypeError('battle5Fight: structs entries must be [pid, struct] pairs');
    }
  }
  if (typeof scan !== 'boolean') throw new TypeError('battle5Fight: scan must be a boolean');
  if (prev === null || prev === undefined) return;
  if (!isObject(prev)) throw new TypeError('battle5Fight: state must be an object or null');
  orderState('battle5Fight.active', prev.active);
  orderState('battle5Fight.foe', prev.foe);
}
