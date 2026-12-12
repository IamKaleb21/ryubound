// Loads the native module built by `rust-anything build`.
const native = require('./party5_rs.node')

// Structured values cross as JSON text. JSON has no `undefined`, NaN, -0, bigint, Date, Map, Set
// or bytes, and Rust strings no lone surrogates: those travel as one-key marker objects
// (`{"$undefined": true}`, `{"$num": "NaN"}`, `{"$map": [[k, v]]}`, `{"$bytes": [...]}`, a RegExp
// as `{"$regexp": {"source": "a+", "flags": "g"}}`, ...),
// the same markers recordings use. Plain marker-shaped objects are escaped under `$object`.
const MARKERS = ['$undefined', '$utf16', '$num', '$bigint', '$date', '$regexp', '$bytes', '$buffer', '$map', '$set', '$object']
const single = (v, key) => Object.keys(v).length === 1 && key in v
const looksLikeMarker = v => {
  const keys = Object.keys(v)
  return keys.length === 1 && MARKERS.includes(keys[0])
}
const enc = (v, key = '', skipToJson = false) => {
  if (v === undefined) return { $undefined: true }
  if (typeof v === 'bigint') return { $bigint: String(v) }
  if (typeof v === 'number') return Number.isFinite(v) && !Object.is(v, -0) ? v : { $num: Object.is(v, -0) ? '-0' : String(v) }
  if (typeof v === 'string' && !v.isWellFormed()) return { $utf16: Array.from({ length: v.length }, (_, i) => v.charCodeAt(i)) }
  if (v === null || typeof v !== 'object') return v
  if (Array.isArray(v)) return v.map((x, i) => enc(x, String(i)))
  if (v instanceof Date) return { $date: Number.isNaN(v.getTime()) ? 'Invalid' : v.toISOString() }
  if (v instanceof RegExp) return { $regexp: { source: v.source, flags: v.flags } }
  if (typeof Buffer !== 'undefined' && Buffer.isBuffer(v)) return { $buffer: Array.from(v) }
  if (v instanceof Uint8Array) return { $bytes: Array.from(v) }
  if (v instanceof Map) return { $map: [...v].map(([k, x]) => [enc(k), enc(x)]) }
  if (v instanceof Set) return { $set: [...v].map(x => enc(x)) }
  if (!skipToJson && typeof v.toJSON === 'function') return enc(v.toJSON(key), key, true)
  const plain = Object.fromEntries(
    Object.entries(v)
      .filter(([, x]) => typeof x !== 'function')
      .map(([k, x]) => [k, enc(x, k)])
  )
  return looksLikeMarker(plain) ? { $object: plain } : plain
}
const encode = v => JSON.stringify(enc(v))
const revive = v => Array.isArray(v) ? v.map(revive)
  : v !== null && typeof v === 'object'
    ? (single(v, '$object') && v.$object !== null && typeof v.$object === 'object' && !Array.isArray(v.$object)
        ? Object.fromEntries(Object.entries(v.$object).map(([k, x]) => [k, revive(x)]))
      : single(v, '$undefined') ? undefined
      : single(v, '$utf16') ? fromUnits(v.$utf16)
      : single(v, '$num') ? Number(v.$num)
      : single(v, '$bigint') ? BigInt(v.$bigint)
      : single(v, '$date') ? new Date(v.$date)
      : single(v, '$regexp') && v.$regexp !== null && typeof v.$regexp === 'object' ? new RegExp(v.$regexp.source, v.$regexp.flags)
      : single(v, '$bytes') ? Uint8Array.from(v.$bytes)
      : single(v, '$buffer') ? Buffer.from(v.$buffer)
      : single(v, '$map') ? new Map(v.$map.map(([k, x]) => [revive(k), revive(x)]))
      : single(v, '$set') ? new Set(v.$set.map(revive))
      : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, revive(x)])))
    : v
// Most results carry no marker: skip the walk unless the text has one.
const decode = text => {
  const value = JSON.parse(text)
  return text.includes('"$') ? revive(value) : value
}
const fromUnits = (units) => {
  let out = ''
  for (let i = 0; i < units.length; i += 8192)
    out += String.fromCharCode.apply(null, Array.prototype.slice.call(units, i, i + 8192))
  return out
}

module.exports = { ...native }
const specs = {
  parseMon5: [[0, 1], 'json', false],
  keyClones: [[1, 1], 'json', false],
  readParty5: [[0, 1], 'json', false],
  scanParty5: [[0, 1, 0], 'raw', false],
  ownedCopy5: [[0, 1], 'json', false],
  playerParty5: [[1, 1], 'raw', false],
  confirmFaints: [[1, 1, 0], 'json', false],
  settled: [[1, 1], 'json', false],
}
const classes = {

}
const convert = result => result === 'json' ? decode : result === 'units' ? fromUnits : x => x
// An omitted structured argument is `undefined`, not a missing value.
const prepare = (a, structured) => Array.from({ length: Math.max(a.length, structured.length) }, (_, i) => structured[i] ? encode(a[i]) : a[i])
// Functions: [structured arguments, result kind, async].
for (const [name, [structured, result, isAsync]] of Object.entries(specs)) {
  const call = native[name]
  const out = convert(result)
  module.exports[name] = isAsync
    ? async (...a) => out(await call(...prepare(a, structured)))
    : (...a) => out(call(...prepare(a, structured)))
}
// Classes: a JS class around the native one, converting arguments and results.
const INNER = Symbol('native')
for (const [name, [ctor, methods]] of Object.entries(classes)) {
  const Native = native[name]
  const Wrapped = { [name]: class { constructor(...a) { this[INNER] = new Native(...prepare(a, ctor)) } } }[name]
  for (const [method, [structured, result]] of Object.entries(methods)) {
    const out = convert(result)
    Wrapped.prototype[method] = function (...a) { return out(this[INNER][method](...prepare(a, structured))) }
  }
  module.exports[name] = Wrapped
}
const effects = {

}
const kindOf = v => Array.isArray(v) ? 'array' : v instanceof Map ? 'map' : v instanceof Set ? 'set'
  : v instanceof Date ? 'date' : ArrayBuffer.isView(v) ? 'typed'
  : v !== null && typeof v === 'object' ? 'object' : 'value'
const merge = (old, fresh) => kindOf(old) !== 'value' && kindOf(old) === kindOf(fresh) && copyBack(old, fresh) ? old : fresh
const copyBack = (target, source) => {
  switch (kindOf(target)) {
    case 'array':
      target.length = source.length
      for (let i = 0; i < source.length; i++) target[i] = merge(target[i], source[i])
      return true
    case 'object': {
      const keys = Object.keys(source)
      const same = Object.keys(target).length === keys.length && Object.keys(target).every((k, i) => k === keys[i])
      const old = { ...target }
      if (!same) for (const k of Object.keys(target)) delete target[k]
      for (const k of keys) target[k] = merge(old[k], source[k])
      return true
    }
    case 'map': {
      const old = new Map(target)
      target.clear()
      for (const [k, v] of source) target.set(k, merge(old.get(k), v))
      return true
    }
    case 'set':
      target.clear()
      for (const v of source) target.add(v)
      return true
    case 'date':
      target.setTime(source.getTime())
      return true
    case 'typed':
      if (target.length !== source.length) return false
      for (let i = 0; i < source.length; i++) target[i] = source[i]
      return true
  }
  return false
}
for (const [name, [structured, changed, isAsync]] of Object.entries(effects)) {
  const call = native[name]
  const finish = (a, text) => {
    const r = decode(text)
    for (const i of changed) if (r.after[i] !== undefined || String(i) in r.after) copyBack(a[i], r.after[i])
    if (r.stdout) process.stdout.write(r.stdout)
    if (r.error !== null) throw new Error(r.error)
    return r.ret
  }
  module.exports[name] = isAsync
    ? async (...a) => finish(a, await call(...prepare(a, structured)))
    : (...a) => finish(a, call(...prepare(a, structured)))
}

// The binary wire (see rust-anything's `wire.rs`): arguments are written into `wIn`, results read
// from `wOut`; both are registered with the native module once.
let wIn = new Uint8Array(1 << 16), wOut = new Uint8Array(1 << 16)
// Its own ArrayBuffer: Bun (JavaScriptCore) may relocate a small typed array whose `.buffer`
// nobody read, and Rust then reads a length of 0 and reports `wire data ended early`.
const wLen = new Uint32Array(new ArrayBuffer(8))
let iv = new DataView(wIn.buffer), ov = new DataView(wOut.buffer), at = 0, p = 0
native.rustAnythingWireInit(wIn, wOut, wLen)
const regrow = () => native.rustAnythingWireInit(wIn, wOut, wLen)
// Runs a wire function; a result larger than `wOut` is fetched once `wOut` has grown.
const wireCall = fn => {
  if (wLen[1] !== 1) regrow()
  wLen[0] = at
  const n = fn()
  if (Number.isNaN(n)) return false
  if (n === Infinity) {
    p = 0
    throw new Error(rStr())
  }
  if (n < 0) {
    wOut = new Uint8Array(Math.max(wOut.length * 2, -n))
    ov = new DataView(wOut.buffer)
    native.rustAnythingWireInit(wIn, wOut, wLen)
    native.rustAnythingWireFlush()
  }
  p = 0
  return true
}

let busy = false
const need = n => {
  if (at + n <= wIn.length) return
  const grown = new Uint8Array(Math.max(wIn.length * 2, at + n))
  grown.set(wIn)
  wIn = grown
  iv = new DataView(wIn.buffer)
  regrow()
}
const wU8 = v => { need(1); iv.setUint8(at++, v) }
const wU32 = v => { need(4); iv.setUint32(at, v, true); at += 4 }
const wF64 = v => { need(8); iv.setFloat64(at, v, true); at += 8 }
const wUnits = s => {
  need(4 + 2 * s.length)
  iv.setUint32(at, s.length, true)
  at += 4
  for (let i = 0; i < s.length; i++) { iv.setUint16(at, s.charCodeAt(i), true); at += 2 }
}
const wStr = s => { wU8(4); wUnits(s) }
// A bigint, RegExp, Map, Set or bytes has no tag of its own: it goes as the JSON text the JSON path sends
// for it (tag 8), so the rest of the call stays binary.
const wJson = v => { wU8(8); wUnits(JSON.stringify(enc(v))); return true }
// A Date goes as its time value (tag 9), and Rust gives the port the marker `enc` makes of it,
// `toISOString()` or 'Invalid'. Only while `getTime` and `toISOString` are V8's own, as they were
// when this file loaded: a Date whose methods were replaced goes as JSON text, through `enc`.
const ownCode = f => typeof f === 'function' && /\{\s*\[native code\]\s*\}$/.test(Function.prototype.toString.call(f))
const DATE_TIME = ownCode(Date.prototype.getTime) ? Date.prototype.getTime : null
const DATE_ISO = ownCode(Date.prototype.toISOString) ? Date.prototype.toISOString : null
const wDyn = v => {
  switch (typeof v) {
    case 'undefined': wU8(0); return true
    case 'boolean': wU8(v ? 3 : 2); return true
    case 'number': wU8(4); wF64(v); return true
    case 'string': wU8(5); wUnits(v); return true
    case 'bigint': return wJson(v)
    case 'object':
      if (v === null) { wU8(1); return true }
      if (Array.isArray(v)) {
        wU8(6); wU32(v.length)
        for (let i = 0; i < v.length; i++) if (!wDyn(v[i])) return false
        return true
      }
      if (v instanceof Date && v.getTime === DATE_TIME && v.toISOString === DATE_ISO) { wU8(9); wF64(v.getTime()); return true }
      if (v instanceof Date || v instanceof RegExp || v instanceof Map || v instanceof Set || v instanceof Uint8Array) return wJson(v)
      if (Object.getPrototypeOf(v) !== Object.prototype && Object.getPrototypeOf(v) !== null) return false
      {
        const keys = Object.keys(v)
        // A plain object shaped like a marker goes through JSON, which escapes it.
        if (keys.length === 1 && MARKERS.includes(keys[0])) return false
        wU8(7); wU32(keys.length)
        for (const k of keys) { wUnits(k); if (!wDyn(v[k])) return false }
        return true
      }
  }
  return false
}
const rU8 = () => ov.getUint8(p++)
const rU32 = () => { const v = ov.getUint32(p, true); p += 4; return v }
const rF64 = () => { const v = ov.getFloat64(p, true); p += 8; return v }
// ignoreBOM: a leading U+FEFF is part of the string, not a byte-order mark.
const utf16 = new TextDecoder('utf-16le', { ignoreBOM: true })
const rUnits = (wellFormed) => {
  const n = rU32()
  let s
  if (n > 24 && wellFormed) s = utf16.decode(wOut.subarray(p, p + 2 * n))
  else {
    s = ''
    for (let i = 0; i < n; i++) s += String.fromCharCode(ov.getUint16(p + 2 * i, true))
  }
  p += 2 * n
  return s
}
// Tag 1: a string from Rust (well-formed); 4: raw code units, lone surrogates included.
const rStr = () => rUnits(rU8() === 1)
const rDyn = () => {
  switch (rU8()) {
    case 0: return undefined
    case 1: return null
    case 2: return false
    case 3: return true
    case 4: return rF64()
    case 5: return rUnits(false)
    case 6: { const n = rU32(); const a = new Array(n); for (let i = 0; i < n; i++) a[i] = rDyn(); return a }
    case 7: { const n = rU32(); const o = {}; for (let i = 0; i < n; i++) { const k = rUnits(false); put(o, k, rDyn()) } return o }
    // A bigint, Date, Map, Set, bytes or escaped object: JSON text with its markers.
    case 8: return revive(JSON.parse(rStr()))
    // A Date whose marker text was `toISOString()` of this time value, or 'Invalid' (NaN). Rust
    // sends no other text this way: `revive` would have made `new Date(text)` of it, the same Date.
    case 9: return new Date(rF64())
  }
}
const put = (o, k, v) => {
  if (k === '__proto__') Object.defineProperty(o, k, { value: v, writable: true, enumerable: true, configurable: true })
  else o[k] = v
}

// `gen5Status`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.gen5Status
const call = native.gen5StatusWire
const encode = (a0) => {
at = 0
if (typeof a0 !== 'number') return false
wF64(a0)
return true
}
const decode = () => {
let t
t = rF64()
return t
}
module.exports.gen5Status = { ["gen5Status"]: function (a0) {
  try {
    if (arguments.length <= 1 && !busy) {
      busy = true
      try {
        if (encode(a0) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["gen5Status"]
}

// `parseMon5`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.parseMon5
const call = native.parseMon5Wire
const encode = (a0, a1) => {
at = 0
if (typeof a0 !== 'string') return false
wStr(a0)
if (!wDyn(a1)) return false
return true
}
const decode = () => {
let t
{
const g0 = rU8()
if (g0 === 0) t = undefined
else if (g0 === 2) t = null
else {
{
const o1 = {}
const n1 = rU8()
for (let j1 = 0; j1 < n1; j1++) {
switch (rU8()) {
case 0: {
let v1
v1 = rStr()
o1["key"] = v1
break
}
case 1: {
let v1
v1 = rF64()
o1["pid"] = v1
break
}
case 2: {
let v1
v1 = rF64()
o1["species"] = v1
break
}
case 3: {
let v1
v1 = rStr()
o1["nickname"] = v1
break
}
case 4: {
let v1
v1 = rU8() === 1
o1["isEgg"] = v1
break
}
case 5: {
let v1
v1 = rF64()
o1["item"] = v1
break
}
case 6: {
let v1
{
const g2 = rU8()
if (g2 === 0) v1 = undefined
else if (g2 === 2) v1 = null
else {
v1 = rU8() === 1
}
}
o1["itemOwn"] = v1
break
}
case 7: {
let v1
{
const g2 = rU8()
if (g2 === 0) v1 = undefined
else if (g2 === 2) v1 = null
else {
v1 = rStr()
}
}
o1["itemName"] = v1
break
}
case 8: {
let v1
if (rU8() === 0) v1 = null
else {
const n2 = rU32()
const a2 = new Array(n2)
for (let i2 = 0; i2 < n2; i2++) {
let v2
v2 = rF64()
a2[i2] = v2
}
v1 = a2
}
o1["moves"] = v1
break
}
case 9: {
let v1
v1 = rF64()
o1["metLocation"] = v1
break
}
case 10: {
let v1
v1 = rF64()
o1["eggLocation"] = v1
break
}
case 11: {
let v1
v1 = rF64()
o1["metLevel"] = v1
break
}
case 12: {
let v1
v1 = rStr()
o1["gender"] = v1
break
}
case 13: {
let v1
v1 = rU8() === 1
o1["shiny"] = v1
break
}
case 14: {
let v1
v1 = rF64()
o1["status"] = v1
break
}
case 15: {
let v1
v1 = rF64()
o1["level"] = v1
break
}
case 16: {
let v1
v1 = rF64()
o1["hp"] = v1
break
}
case 17: {
let v1
v1 = rF64()
o1["maxHp"] = v1
break
}
case 18: {
let v1
{
const g2 = rU8()
if (g2 === 0) v1 = undefined
else if (g2 === 2) v1 = null
else {
v1 = rF64()
}
}
o1["form"] = v1
break
}
case 19: {
let v1
{
const o2 = {}
const n2 = rU8()
for (let j2 = 0; j2 < n2; j2++) {
switch (rU8()) {
case 0: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rF64()
}
}
o2["nature"] = v2
break
}
case 1: {
let v2
if (rU8() === 0) v2 = null
else {
const n3 = rU32()
const a3 = new Array(n3)
for (let i3 = 0; i3 < n3; i3++) {
let v3
v3 = rF64()
a3[i3] = v3
}
v2 = a3
}
o2["ivs"] = v2
break
}
case 2: {
let v2
if (rU8() === 0) v2 = null
else {
const n3 = rU32()
const a3 = new Array(n3)
for (let i3 = 0; i3 < n3; i3++) {
let v3
v3 = rF64()
a3[i3] = v3
}
v2 = a3
}
o2["evs"] = v2
break
}
case 3: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rF64()
}
}
o2["ability"] = v2
break
}
default: {
const k2 = rStr()
put(o2, k2, rDyn())
}
}
}
v1 = o2
}
o1["summary"] = v1
break
}
default: {
const k1 = rStr()
put(o1, k1, rDyn())
}
}
}
t = o1
}
}
}
return t
}
module.exports.parseMon5 = { ["parseMon5"]: function (a0, a1) {
  if (illFormed(a0)) throw new TypeError('argument 1 of parseMon5 has a lone surrogate, which a Rust String cannot hold')
  try {
    if (arguments.length <= 2 && !busy) {
      busy = true
      try {
        if (encode(a0, a1) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["parseMon5"]
}

// `keyClones`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.keyClones
const call = native.keyClonesWire
const encode = (a0, a1) => {
at = 0
if (!Array.isArray(a0)) return false
wU8(1)
wU32(a0.length)
for (let i0 = 0; i0 < a0.length; i0++) {
const v0 = a0[i0]
if (v0 === null || typeof v0 !== 'object' || Array.isArray(v0) || (Object.getPrototypeOf(v0) !== Object.prototype && Object.getPrototypeOf(v0) !== null)) return false
{
const at1 = at
wU8(0)
let n1 = 0, r1 = 0
for (const k1 in v0) {
switch (k1) {
case "key": {
wU8(0)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "pid": {
wU8(1)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "species": {
wU8(2)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "nickname": {
wU8(3)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "isEgg": {
wU8(4)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
break
}
case "item": {
wU8(5)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "itemOwn": {
wU8(6)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
}
break
}
case "itemName": {
wU8(7)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'string') return false
wStr(f1)
}
break
}
case "moves": {
wU8(8)
r1++
const f1 = v0[k1]
if (!Array.isArray(f1)) return false
wU8(1)
wU32(f1.length)
for (let i2 = 0; i2 < f1.length; i2++) {
const v2 = f1[i2]
if (typeof v2 !== 'number') return false
wF64(v2)
}
break
}
case "metLocation": {
wU8(9)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "eggLocation": {
wU8(10)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "metLevel": {
wU8(11)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "gender": {
wU8(12)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "shiny": {
wU8(13)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
break
}
case "status": {
wU8(14)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "level": {
wU8(15)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "hp": {
wU8(16)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "maxHp": {
wU8(17)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "form": {
wU8(18)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'number') return false
wF64(f1)
}
break
}
case "summary": {
wU8(19)
r1++
const f1 = v0[k1]
if (f1 === null || typeof f1 !== 'object' || Array.isArray(f1) || (Object.getPrototypeOf(f1) !== Object.prototype && Object.getPrototypeOf(f1) !== null)) return false
{
const at2 = at
wU8(0)
let n2 = 0, r2 = 0
for (const k2 in f1) {
switch (k2) {
case "nature": {
wU8(0)
const f2 = f1[k2]
if (f2 === undefined) {
wU8(0)
} else if (f2 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f2 !== 'number') return false
wF64(f2)
}
break
}
case "ivs": {
wU8(1)
r2++
const f2 = f1[k2]
if (!Array.isArray(f2)) return false
wU8(1)
wU32(f2.length)
for (let i3 = 0; i3 < f2.length; i3++) {
const v3 = f2[i3]
if (typeof v3 !== 'number') return false
wF64(v3)
}
break
}
case "evs": {
wU8(2)
r2++
const f2 = f1[k2]
if (!Array.isArray(f2)) return false
wU8(1)
wU32(f2.length)
for (let i3 = 0; i3 < f2.length; i3++) {
const v3 = f2[i3]
if (typeof v3 !== 'number') return false
wF64(v3)
}
break
}
case "ability": {
wU8(3)
const f2 = f1[k2]
if (f2 === undefined) {
wU8(0)
} else if (f2 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f2 !== 'number') return false
wF64(f2)
}
break
}
default: return false
}
if (++n2 > 255) return false
}
if (r2 !== 2) return false
iv.setUint8(at2, n2)
}
break
}
default: return false
}
if (++n1 > 255) return false
}
if (r1 !== 17) return false
iv.setUint8(at1, n1)
}
}
if (!wDyn(a1)) return false
return true
}
const decode = () => {
let t
{
const o0 = {}
const n0 = rU8()
for (let j0 = 0; j0 < n0; j0++) {
switch (rU8()) {
case 0: {
let v0
{
const g1 = rU8()
if (g1 === 0) v0 = undefined
else if (g1 === 2) v0 = null
else {
if (rU8() === 0) v0 = null
else {
const n2 = rU32()
const a2 = new Array(n2)
for (let i2 = 0; i2 < n2; i2++) {
let v2
{
const o3 = {}
const n3 = rU8()
for (let j3 = 0; j3 < n3; j3++) {
switch (rU8()) {
case 0: {
let v3
v3 = rStr()
o3["key"] = v3
break
}
case 1: {
let v3
v3 = rF64()
o3["pid"] = v3
break
}
case 2: {
let v3
v3 = rF64()
o3["species"] = v3
break
}
case 3: {
let v3
v3 = rStr()
o3["nickname"] = v3
break
}
case 4: {
let v3
v3 = rU8() === 1
o3["isEgg"] = v3
break
}
case 5: {
let v3
v3 = rF64()
o3["item"] = v3
break
}
case 6: {
let v3
{
const g4 = rU8()
if (g4 === 0) v3 = undefined
else if (g4 === 2) v3 = null
else {
v3 = rU8() === 1
}
}
o3["itemOwn"] = v3
break
}
case 7: {
let v3
{
const g4 = rU8()
if (g4 === 0) v3 = undefined
else if (g4 === 2) v3 = null
else {
v3 = rStr()
}
}
o3["itemName"] = v3
break
}
case 8: {
let v3
if (rU8() === 0) v3 = null
else {
const n4 = rU32()
const a4 = new Array(n4)
for (let i4 = 0; i4 < n4; i4++) {
let v4
v4 = rDyn()
a4[i4] = v4
}
v3 = a4
}
o3["moves"] = v3
break
}
case 9: {
let v3
v3 = rF64()
o3["metLocation"] = v3
break
}
case 10: {
let v3
v3 = rF64()
o3["eggLocation"] = v3
break
}
case 11: {
let v3
v3 = rF64()
o3["metLevel"] = v3
break
}
case 12: {
let v3
v3 = rStr()
o3["gender"] = v3
break
}
case 13: {
let v3
v3 = rU8() === 1
o3["shiny"] = v3
break
}
case 14: {
let v3
v3 = rF64()
o3["status"] = v3
break
}
case 15: {
let v3
v3 = rF64()
o3["level"] = v3
break
}
case 16: {
let v3
v3 = rF64()
o3["hp"] = v3
break
}
case 17: {
let v3
v3 = rF64()
o3["maxHp"] = v3
break
}
case 18: {
let v3
{
const g4 = rU8()
if (g4 === 0) v3 = undefined
else if (g4 === 2) v3 = null
else {
v3 = rF64()
}
}
o3["form"] = v3
break
}
case 19: {
let v3
v3 = rDyn()
o3["summary"] = v3
break
}
default: {
const k3 = rStr()
put(o3, k3, rDyn())
}
}
}
v2 = o3
}
a2[i2] = v2
}
v0 = a2
}
}
}
o0["party"] = v0
break
}
case 1: {
let v0
if (rU8() === 0) v0 = null
else {
const n1 = rU32()
const o1 = {}
for (let i1 = 0; i1 < n1; i1++) {
const k1 = rStr()
let v1
if (rU8() === 0) v1 = null
else {
const n2 = rU32()
const a2 = new Array(n2)
for (let i2 = 0; i2 < n2; i2++) {
let v2
{
const o3 = {}
const n3 = rU8()
for (let j3 = 0; j3 < n3; j3++) {
switch (rU8()) {
case 0: {
let v3
v3 = rDyn()
o3["key"] = v3
break
}
case 1: {
let v3
v3 = rDyn()
o3["at"] = v3
break
}
case 2: {
let v3
v3 = rDyn()
o3["fp"] = v3
break
}
default: {
const k3 = rStr()
put(o3, k3, rDyn())
}
}
}
v2 = o3
}
a2[i2] = v2
}
v1 = a2
}
put(o1, k1, v1)
}
v0 = o1
}
o0["clones"] = v0
break
}
case 2: {
let v0
if (rU8() === 0) v0 = null
else {
const n1 = rU32()
const o1 = {}
for (let i1 = 0; i1 < n1; i1++) {
const k1 = rStr()
let v1
v1 = rF64()
put(o1, k1, v1)
}
v0 = o1
}
o0["clonesPending"] = v0
break
}
default: {
const k0 = rStr()
put(o0, k0, rDyn())
}
}
}
t = o0
}
return t
}
module.exports.keyClones = { ["keyClones"]: function (a0, a1) {
  try {
    if (arguments.length <= 2 && !busy) {
      busy = true
      try {
        if (encode(a0, a1) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["keyClones"]
}

// `readParty5`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.readParty5
const call = native.readParty5Wire
const encode = (a0, a1) => {
at = 0
if (typeof a0 !== 'string') return false
wStr(a0)
if (!wDyn(a1)) return false
return true
}
const decode = () => {
let t
{
const g0 = rU8()
if (g0 === 0) t = undefined
else if (g0 === 2) t = null
else {
if (rU8() === 0) t = null
else {
const n1 = rU32()
const a1 = new Array(n1)
for (let i1 = 0; i1 < n1; i1++) {
let v1
{
const o2 = {}
const n2 = rU8()
for (let j2 = 0; j2 < n2; j2++) {
switch (rU8()) {
case 0: {
let v2
v2 = rStr()
o2["key"] = v2
break
}
case 1: {
let v2
v2 = rF64()
o2["pid"] = v2
break
}
case 2: {
let v2
v2 = rF64()
o2["species"] = v2
break
}
case 3: {
let v2
v2 = rStr()
o2["nickname"] = v2
break
}
case 4: {
let v2
v2 = rU8() === 1
o2["isEgg"] = v2
break
}
case 5: {
let v2
v2 = rF64()
o2["item"] = v2
break
}
case 6: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rU8() === 1
}
}
o2["itemOwn"] = v2
break
}
case 7: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rStr()
}
}
o2["itemName"] = v2
break
}
case 8: {
let v2
if (rU8() === 0) v2 = null
else {
const n3 = rU32()
const a3 = new Array(n3)
for (let i3 = 0; i3 < n3; i3++) {
let v3
v3 = rF64()
a3[i3] = v3
}
v2 = a3
}
o2["moves"] = v2
break
}
case 9: {
let v2
v2 = rF64()
o2["metLocation"] = v2
break
}
case 10: {
let v2
v2 = rF64()
o2["eggLocation"] = v2
break
}
case 11: {
let v2
v2 = rF64()
o2["metLevel"] = v2
break
}
case 12: {
let v2
v2 = rStr()
o2["gender"] = v2
break
}
case 13: {
let v2
v2 = rU8() === 1
o2["shiny"] = v2
break
}
case 14: {
let v2
v2 = rF64()
o2["status"] = v2
break
}
case 15: {
let v2
v2 = rF64()
o2["level"] = v2
break
}
case 16: {
let v2
v2 = rF64()
o2["hp"] = v2
break
}
case 17: {
let v2
v2 = rF64()
o2["maxHp"] = v2
break
}
case 18: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rF64()
}
}
o2["form"] = v2
break
}
case 19: {
let v2
{
const o3 = {}
const n3 = rU8()
for (let j3 = 0; j3 < n3; j3++) {
switch (rU8()) {
case 0: {
let v3
{
const g4 = rU8()
if (g4 === 0) v3 = undefined
else if (g4 === 2) v3 = null
else {
v3 = rF64()
}
}
o3["nature"] = v3
break
}
case 1: {
let v3
if (rU8() === 0) v3 = null
else {
const n4 = rU32()
const a4 = new Array(n4)
for (let i4 = 0; i4 < n4; i4++) {
let v4
v4 = rDyn()
a4[i4] = v4
}
v3 = a4
}
o3["ivs"] = v3
break
}
case 2: {
let v3
if (rU8() === 0) v3 = null
else {
const n4 = rU32()
const a4 = new Array(n4)
for (let i4 = 0; i4 < n4; i4++) {
let v4
v4 = rDyn()
a4[i4] = v4
}
v3 = a4
}
o3["evs"] = v3
break
}
case 3: {
let v3
{
const g4 = rU8()
if (g4 === 0) v3 = undefined
else if (g4 === 2) v3 = null
else {
v3 = rF64()
}
}
o3["ability"] = v3
break
}
default: {
const k3 = rStr()
put(o3, k3, rDyn())
}
}
}
v2 = o3
}
o2["summary"] = v2
break
}
default: {
const k2 = rStr()
put(o2, k2, rDyn())
}
}
}
v1 = o2
}
a1[i1] = v1
}
t = a1
}
}
}
return t
}
module.exports.readParty5 = { ["readParty5"]: function (a0, a1) {
  if (illFormed(a0)) throw new TypeError('argument 1 of readParty5 has a lone surrogate, which a Rust String cannot hold')
  try {
    if (arguments.length <= 2 && !busy) {
      busy = true
      try {
        if (encode(a0, a1) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["readParty5"]
}

// `scanParty5`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.scanParty5
const call = native.scanParty5Wire
const encode = (a0, a1, a2) => {
at = 0
if (typeof a0 !== 'string') return false
wStr(a0)
if (!wDyn(a1)) return false
if (typeof a2 !== 'number') return false
wF64(a2)
return true
}
const decode = () => {
let t
if (rU8() === 0) t = null
else {
const n0 = rU32()
const a0 = new Array(n0)
for (let i0 = 0; i0 < n0; i0++) {
let v0
v0 = rF64()
a0[i0] = v0
}
t = a0
}
return t
}
module.exports.scanParty5 = { ["scanParty5"]: function (a0, a1, a2) {
  if (illFormed(a0)) throw new TypeError('argument 1 of scanParty5 has a lone surrogate, which a Rust String cannot hold')
  try {
    if (arguments.length <= 3 && !busy) {
      busy = true
      try {
        if (encode(a0, a1, a2) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["scanParty5"]
}

// `ownedCopy5`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.ownedCopy5
const call = native.ownedCopy5Wire
const encode = (a0, a1) => {
at = 0
if (typeof a0 !== 'string') return false
wStr(a0)
if (!wDyn(a1)) return false
return true
}
const decode = () => {
let t
{
const o0 = {}
const n0 = rU8()
for (let j0 = 0; j0 < n0; j0++) {
switch (rU8()) {
case 0: {
let v0
v0 = rU8() === 1
o0["owned"] = v0
break
}
case 1: {
let v0
{
const g1 = rU8()
if (g1 === 0) v0 = undefined
else if (g1 === 2) v0 = null
else {
v0 = rStr()
}
}
o0["trainer"] = v0
break
}
default: {
const k0 = rStr()
put(o0, k0, rDyn())
}
}
}
t = o0
}
return t
}
module.exports.ownedCopy5 = { ["ownedCopy5"]: function (a0, a1) {
  if (illFormed(a0)) throw new TypeError('argument 1 of ownedCopy5 has a lone surrogate, which a Rust String cannot hold')
  try {
    if (arguments.length <= 2 && !busy) {
      busy = true
      try {
        if (encode(a0, a1) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["ownedCopy5"]
}

// `playerParty5`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.playerParty5
const call = native.playerParty5Wire
const encode = (a0, a1) => {
at = 0
if (!Array.isArray(a0)) return false
wU8(1)
wU32(a0.length)
for (let i0 = 0; i0 < a0.length; i0++) {
const v0 = a0[i0]
if (v0 === null || typeof v0 !== 'object' || Array.isArray(v0) || (Object.getPrototypeOf(v0) !== Object.prototype && Object.getPrototypeOf(v0) !== null)) return false
{
const at1 = at
wU8(0)
let n1 = 0, r1 = 0
for (const k1 in v0) {
switch (k1) {
case "key": {
wU8(0)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "pid": {
wU8(1)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "species": {
wU8(2)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "nickname": {
wU8(3)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "isEgg": {
wU8(4)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
break
}
case "item": {
wU8(5)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "itemOwn": {
wU8(6)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
}
break
}
case "itemName": {
wU8(7)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'string') return false
wStr(f1)
}
break
}
case "moves": {
wU8(8)
r1++
const f1 = v0[k1]
if (!Array.isArray(f1)) return false
wU8(1)
wU32(f1.length)
for (let i2 = 0; i2 < f1.length; i2++) {
const v2 = f1[i2]
if (typeof v2 !== 'number') return false
wF64(v2)
}
break
}
case "metLocation": {
wU8(9)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "eggLocation": {
wU8(10)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "metLevel": {
wU8(11)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "gender": {
wU8(12)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "shiny": {
wU8(13)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
break
}
case "status": {
wU8(14)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "level": {
wU8(15)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "hp": {
wU8(16)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "maxHp": {
wU8(17)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "form": {
wU8(18)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'number') return false
wF64(f1)
}
break
}
case "summary": {
wU8(19)
r1++
const f1 = v0[k1]
if (f1 === null || typeof f1 !== 'object' || Array.isArray(f1) || (Object.getPrototypeOf(f1) !== Object.prototype && Object.getPrototypeOf(f1) !== null)) return false
{
const at2 = at
wU8(0)
let n2 = 0, r2 = 0
for (const k2 in f1) {
switch (k2) {
case "nature": {
wU8(0)
const f2 = f1[k2]
if (f2 === undefined) {
wU8(0)
} else if (f2 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f2 !== 'number') return false
wF64(f2)
}
break
}
case "ivs": {
wU8(1)
r2++
const f2 = f1[k2]
if (!Array.isArray(f2)) return false
wU8(1)
wU32(f2.length)
for (let i3 = 0; i3 < f2.length; i3++) {
const v3 = f2[i3]
if (typeof v3 !== 'number') return false
wF64(v3)
}
break
}
case "evs": {
wU8(2)
r2++
const f2 = f1[k2]
if (!Array.isArray(f2)) return false
wU8(1)
wU32(f2.length)
for (let i3 = 0; i3 < f2.length; i3++) {
const v3 = f2[i3]
if (typeof v3 !== 'number') return false
wF64(v3)
}
break
}
case "ability": {
wU8(3)
const f2 = f1[k2]
if (f2 === undefined) {
wU8(0)
} else if (f2 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f2 !== 'number') return false
wF64(f2)
}
break
}
default: return false
}
if (++n2 > 255) return false
}
if (r2 !== 2) return false
iv.setUint8(at2, n2)
}
break
}
default: return false
}
if (++n1 > 255) return false
}
if (r1 !== 17) return false
iv.setUint8(at1, n1)
}
}
if (!wDyn(a1)) return false
return true
}
const decode = () => {
let t
t = rU8() === 1
return t
}
module.exports.playerParty5 = { ["playerParty5"]: function (a0, a1) {
  try {
    if (arguments.length <= 2 && !busy) {
      busy = true
      try {
        if (encode(a0, a1) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["playerParty5"]
}

// `confirmFaints`: binary wire; the JSON version handles inputs of other shapes.
{
const json = module.exports.confirmFaints
const call = native.confirmFaintsWire
const encode = (a0, a1, a2) => {
at = 0
if (!Array.isArray(a0)) return false
wU8(1)
wU32(a0.length)
for (let i0 = 0; i0 < a0.length; i0++) {
const v0 = a0[i0]
if (v0 === null || typeof v0 !== 'object' || Array.isArray(v0) || (Object.getPrototypeOf(v0) !== Object.prototype && Object.getPrototypeOf(v0) !== null)) return false
{
const at1 = at
wU8(0)
let n1 = 0, r1 = 0
for (const k1 in v0) {
switch (k1) {
case "key": {
wU8(0)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "pid": {
wU8(1)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "species": {
wU8(2)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "nickname": {
wU8(3)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "isEgg": {
wU8(4)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
break
}
case "item": {
wU8(5)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "itemOwn": {
wU8(6)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
}
break
}
case "itemName": {
wU8(7)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'string') return false
wStr(f1)
}
break
}
case "moves": {
wU8(8)
r1++
const f1 = v0[k1]
if (!Array.isArray(f1)) return false
wU8(1)
wU32(f1.length)
for (let i2 = 0; i2 < f1.length; i2++) {
const v2 = f1[i2]
if (typeof v2 !== 'number') return false
wF64(v2)
}
break
}
case "metLocation": {
wU8(9)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "eggLocation": {
wU8(10)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "metLevel": {
wU8(11)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "gender": {
wU8(12)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'string') return false
wStr(f1)
break
}
case "shiny": {
wU8(13)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'boolean') return false
wU8(f1 ? 1 : 0)
break
}
case "status": {
wU8(14)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "level": {
wU8(15)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "hp": {
wU8(16)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "maxHp": {
wU8(17)
r1++
const f1 = v0[k1]
if (typeof f1 !== 'number') return false
wF64(f1)
break
}
case "form": {
wU8(18)
const f1 = v0[k1]
if (f1 === undefined) {
wU8(0)
} else if (f1 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f1 !== 'number') return false
wF64(f1)
}
break
}
case "summary": {
wU8(19)
r1++
const f1 = v0[k1]
if (f1 === null || typeof f1 !== 'object' || Array.isArray(f1) || (Object.getPrototypeOf(f1) !== Object.prototype && Object.getPrototypeOf(f1) !== null)) return false
{
const at2 = at
wU8(0)
let n2 = 0, r2 = 0
for (const k2 in f1) {
switch (k2) {
case "nature": {
wU8(0)
const f2 = f1[k2]
if (f2 === undefined) {
wU8(0)
} else if (f2 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f2 !== 'number') return false
wF64(f2)
}
break
}
case "ivs": {
wU8(1)
r2++
const f2 = f1[k2]
if (!Array.isArray(f2)) return false
wU8(1)
wU32(f2.length)
for (let i3 = 0; i3 < f2.length; i3++) {
const v3 = f2[i3]
if (typeof v3 !== 'number') return false
wF64(v3)
}
break
}
case "evs": {
wU8(2)
r2++
const f2 = f1[k2]
if (!Array.isArray(f2)) return false
wU8(1)
wU32(f2.length)
for (let i3 = 0; i3 < f2.length; i3++) {
const v3 = f2[i3]
if (typeof v3 !== 'number') return false
wF64(v3)
}
break
}
case "ability": {
wU8(3)
const f2 = f1[k2]
if (f2 === undefined) {
wU8(0)
} else if (f2 === null) {
return false
wU8(2)
} else {
wU8(1)
if (typeof f2 !== 'number') return false
wF64(f2)
}
break
}
default: return false
}
if (++n2 > 255) return false
}
if (r2 !== 2) return false
iv.setUint8(at2, n2)
}
break
}
default: return false
}
if (++n1 > 255) return false
}
if (r1 !== 17) return false
iv.setUint8(at1, n1)
}
}
if (!wDyn(a1)) return false
if (typeof a2 !== 'boolean') return false
wU8(a2 ? 1 : 0)
return true
}
const decode = () => {
let t
{
const o0 = {}
const n0 = rU8()
for (let j0 = 0; j0 < n0; j0++) {
switch (rU8()) {
case 0: {
let v0
if (rU8() === 0) v0 = null
else {
const n1 = rU32()
const a1 = new Array(n1)
for (let i1 = 0; i1 < n1; i1++) {
let v1
{
const o2 = {}
const n2 = rU8()
for (let j2 = 0; j2 < n2; j2++) {
switch (rU8()) {
case 0: {
let v2
v2 = rStr()
o2["key"] = v2
break
}
case 1: {
let v2
v2 = rF64()
o2["pid"] = v2
break
}
case 2: {
let v2
v2 = rF64()
o2["species"] = v2
break
}
case 3: {
let v2
v2 = rStr()
o2["nickname"] = v2
break
}
case 4: {
let v2
v2 = rU8() === 1
o2["isEgg"] = v2
break
}
case 5: {
let v2
v2 = rF64()
o2["item"] = v2
break
}
case 6: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rU8() === 1
}
}
o2["itemOwn"] = v2
break
}
case 7: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rStr()
}
}
o2["itemName"] = v2
break
}
case 8: {
let v2
if (rU8() === 0) v2 = null
else {
const n3 = rU32()
const a3 = new Array(n3)
for (let i3 = 0; i3 < n3; i3++) {
let v3
v3 = rF64()
a3[i3] = v3
}
v2 = a3
}
o2["moves"] = v2
break
}
case 9: {
let v2
v2 = rF64()
o2["metLocation"] = v2
break
}
case 10: {
let v2
v2 = rF64()
o2["eggLocation"] = v2
break
}
case 11: {
let v2
v2 = rF64()
o2["metLevel"] = v2
break
}
case 12: {
let v2
v2 = rStr()
o2["gender"] = v2
break
}
case 13: {
let v2
v2 = rU8() === 1
o2["shiny"] = v2
break
}
case 14: {
let v2
v2 = rF64()
o2["status"] = v2
break
}
case 15: {
let v2
v2 = rF64()
o2["level"] = v2
break
}
case 16: {
let v2
v2 = rF64()
o2["hp"] = v2
break
}
case 17: {
let v2
v2 = rF64()
o2["maxHp"] = v2
break
}
case 18: {
let v2
{
const g3 = rU8()
if (g3 === 0) v2 = undefined
else if (g3 === 2) v2 = null
else {
v2 = rF64()
}
}
o2["form"] = v2
break
}
case 19: {
let v2
{
const o3 = {}
const n3 = rU8()
for (let j3 = 0; j3 < n3; j3++) {
switch (rU8()) {
case 0: {
let v3
v3 = rDyn()
o3["nature"] = v3
break
}
case 1: {
let v3
v3 = rDyn()
o3["ivs"] = v3
break
}
case 2: {
let v3
v3 = rDyn()
o3["evs"] = v3
break
}
case 3: {
let v3
v3 = rDyn()
o3["ability"] = v3
break
}
default: {
const k3 = rStr()
put(o3, k3, rDyn())
}
}
}
v2 = o3
}
o2["summary"] = v2
break
}
default: {
const k2 = rStr()
put(o2, k2, rDyn())
}
}
}
v1 = o2
}
a1[i1] = v1
}
v0 = a1
}
o0["party"] = v0
break
}
case 1: {
let v0
if (rU8() === 0) v0 = null
else {
const n1 = rU32()
const o1 = {}
for (let i1 = 0; i1 < n1; i1++) {
const k1 = rStr()
let v1
v1 = rF64()
put(o1, k1, v1)
}
v0 = o1
}
o0["hp"] = v0
break
}
case 2: {
let v0
if (rU8() === 0) v0 = null
else {
const n1 = rU32()
const a1 = new Array(n1)
for (let i1 = 0; i1 < n1; i1++) {
let v1
v1 = rStr()
a1[i1] = v1
}
v0 = a1
}
o0["zero"] = v0
break
}
default: {
const k0 = rStr()
put(o0, k0, rDyn())
}
}
}
t = o0
}
return t
}
module.exports.confirmFaints = { ["confirmFaints"]: function (a0, a1, a2) {
  try {
    if (arguments.length <= 3 && !busy) {
      busy = true
      try {
        if (encode(a0, a1, a2) && wireCall(call)) return decode()
      } finally {
        busy = false
      }
    }
    return json(...arguments)
  } catch (e) {
    throw jsError(e)
  }
} }["confirmFaints"]
}
const guards = {
  settled: [false, []],
}
const guardedClasses = {

}
const JS_ERRORS = /^(Error|TypeError|RangeError|SyntaxError|ReferenceError|URIError|EvalError|AggregateError): ([\s\S]*)$/
const jsError = e => {
  const message = typeof e?.message === 'string' ? e.message : ''
  const typed = JS_ERRORS.exec(message)
  if (typed) return typed[1] === 'AggregateError' ? new AggregateError([], typed[2]) : new globalThis[typed[1]](typed[2])
  if (/Expected$/.test(e?.code)) return Object.assign(new TypeError(message), { code: e.code })
  if (message.startsWith('Rust panic:')) e.code = 'RUST_PANIC'
  return e
}
const illFormed = v => typeof v === 'string' ? !v.isWellFormed() : Array.isArray(v) && v.some(illFormed)
const checkLone = (label, strings, a) => {
  for (const i of strings) {
    if (illFormed(a[i])) throw new TypeError(`argument ${i + 1} of ${label} has a lone surrogate, which a Rust String cannot hold`)
  }
}
for (const [name, [isAsync, strings]] of Object.entries(guards)) {
  const f = module.exports[name]
  if (typeof f !== 'function') continue
  const check = a => checkLone(name, strings, a)
  module.exports[name] = isAsync
    ? { [name]: async function (...a) { check(a); try { return await f(...a) } catch (e) { throw jsError(e) } } }[name]
    : { [name]: function (...a) { check(a); try { return f(...a) } catch (e) { throw jsError(e) } } }[name]
}
// Classes: [constructor string arguments, { method: [async, string arguments] }]. The methods are
// guarded on the prototype and `new` through a proxy, so `instanceof` and subclasses still work.
for (const [name, [ctorStrings, methods]] of Object.entries(guardedClasses)) {
  const Native = module.exports[name]
  if (typeof Native !== 'function') continue
  for (const [method, [isAsync, strings]] of Object.entries(methods)) {
    const d = Object.getOwnPropertyDescriptor(Native.prototype, method)
    const f = d?.value
    if (typeof f !== 'function' || !(d.writable || d.configurable)) continue
    const label = `${name}.${method}`
    const value = isAsync
      ? { [method]: async function (...a) { checkLone(label, strings, a); try { return await f.apply(this, a) } catch (e) { throw jsError(e) } } }[method]
      : { [method]: function (...a) { checkLone(label, strings, a); try { return f.apply(this, a) } catch (e) { throw jsError(e) } } }[method]
    Object.defineProperty(Native.prototype, method, { ...d, value })
  }
  const guarded = new Proxy(Native, {
    construct(target, a, newTarget) {
      checkLone(`new ${name}`, ctorStrings, a)
      try { return Reflect.construct(target, a, newTarget === guarded ? target : newTarget) } catch (e) { throw jsError(e) }
    },
  })
  module.exports[name] = guarded
}
const adapterChecks = require(require('node:path').join(__dirname, "../..", "rust/adapter/party5.guard.ts"))
const checked = {
  "gen5Status": false,
  "parseMon5": false,
  "keyClones": false,
  "readParty5": false,
  "scanParty5": false,
  "ownedCopy5": false,
  "playerParty5": false,
  "confirmFaints": false,
  "settled": false,
}
for (const [name, isAsync] of Object.entries(checked)) {
  const check = adapterChecks[name]
  const f = module.exports[name]
  if (typeof check !== 'function' || typeof f !== 'function') continue
  module.exports[name] = isAsync
    ? { [name]: async function (...a) { check(...a); return f(...a) } }[name]
    : { [name]: function (...a) { check(...a); return f(...a) } }[name]
}
