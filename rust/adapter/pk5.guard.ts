// Input guard for rust/adapter/pk5.ts: only whole Pokémon structures in lowercase hex reach the port.
const SIZES = [136, 220, 236];

function check(name: string, hex: string): void {
  if (typeof hex !== 'string') throw new TypeError(`${name}: hex must be a string`);
  if (!/^(?:[0-9a-f]{2})*$/.test(hex)) throw new TypeError(`${name}: hex must be lowercase byte pairs`);
  if (!SIZES.includes(hex.length / 2)) throw new RangeError(`${name}: expected 136, 220 or 236 bytes`);
}

export function decryptPk(hex: string): void {
  check('decryptPk', hex);
}

export function encryptPk(hex: string): void {
  check('encryptPk', hex);
}
