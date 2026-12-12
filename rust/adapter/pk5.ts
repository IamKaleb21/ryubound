// Plain-data adapter over souldew's PK4/PK5 crypto (shared/gen4save.mjs) for the rust-anything port.
// Bytes cross as lowercase hex strings so the recording holds exact byte arrays.
import { decryptPK4, encryptPK4 } from '../../shared/gen4save.mjs';
import * as guard from './pk5.guard.ts';

const fromHex = (hex: string): Uint8Array => {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
};

const toHex = (u8: Uint8Array): string => Array.from(u8, (b) => b.toString(16).padStart(2, '0')).join('');

export interface Decrypted {
  data: string;
  checksumOk: boolean;
}

/** Decrypt one stored (136-byte), Gen 5 party (220-byte) or Gen 4 party (236-byte) Pokémon. */
export function decryptPk(hex: string): Decrypted {
  guard.decryptPk(hex);
  const { data, checksumOk } = decryptPK4(fromHex(hex));
  return { data: toHex(data), checksumOk };
}

/** Inverse of decryptPk: recompute the checksum, shuffle the blocks and encrypt. */
export function encryptPk(hex: string): string {
  guard.encryptPk(hex);
  return toHex(encryptPK4(fromHex(hex)));
}
