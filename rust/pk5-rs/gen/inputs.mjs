// Input generator for the pk5-rs port (rust-anything `domain.generator`).
// Prints `{"fn","args"}` lines: random bytes of every Pokémon size, plus real encrypted Pokémon
// (built with the original encryptPK4) so decryption reaches a valid checksum and every block order.
/* global process */
import { encryptPK4 } from '../../../shared/gen4save.mjs';

const SIZES = [136, 220, 236];
let seed = Number(process.env.RUST_ANYTHING_SEED ?? 1) >>> 0 || 1;
const cases = Number(process.env.RUST_ANYTHING_CASES ?? 200);

const next = () => {
  seed ^= seed << 13; seed >>>= 0;
  seed ^= seed >>> 17;
  seed ^= seed << 5; seed >>>= 0;
  return seed;
};
const bytes = (n) => Uint8Array.from({ length: n }, () => next() & 0xff);
const hex = (u8) => Array.from(u8, (b) => b.toString(16).padStart(2, '0')).join('');
const emit = (fn, h) => process.stdout.write(`${JSON.stringify({ fn, args: [h] })}\n`);

for (let i = 0; i < cases; i++) {
  const size = SIZES[i % SIZES.length];
  const plain = bytes(size);
  // Walk every block order: bits 13..17 of the PID pick the shuffle row.
  const pid = ((next() & ~(31 << 13)) | ((i % 32) << 13)) >>> 0;
  plain[0] = pid & 0xff; plain[1] = (pid >>> 8) & 0xff; plain[2] = (pid >>> 16) & 0xff; plain[3] = pid >>> 24;
  if (i % 7 === 0) plain.fill(0, 8);
  emit('encryptPk', hex(plain));
  emit('decryptPk', hex(encryptPK4(plain)));
  emit('decryptPk', hex(bytes(size)));
}
