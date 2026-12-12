// Input guard for rust/adapter/battle5.ts: only a ROM as lowercase byte pairs reaches it.
// It is also loaded by the generated `index.cjs` before Rust is called, so its errors are part of
// the recorded behavior and the port never repeats a check.
const HEX = /^(?:[0-9a-f]{2})*$/;
// A ROM that can cross as a JSON string. A retail ROM is 512 MB (1 GB of hex): the Rust port's
/// byte-level function takes those bytes directly instead.
const MAX_HEX = 2 * 1024 * 1024;

export function battleCode5(romHex: unknown): void {
  if (typeof romHex !== 'string') throw new TypeError('battleCode5: romHex must be a string');
  if (romHex.length > MAX_HEX) {
    throw new RangeError('battleCode5: romHex holds at most 1 MiB of ROM');
  }
  if (!HEX.test(romHex)) throw new TypeError('battleCode5: romHex must be lowercase byte pairs');
}
