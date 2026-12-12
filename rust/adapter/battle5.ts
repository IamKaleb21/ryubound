// Plain-data adapter over souldew's Gen 5 battle-flag locator (`shared/live/battle5.mjs`): the original
// takes the whole ROM as a `Uint8Array`, which a plain-data case cannot hold. Here the ROM crosses as
// lowercase hex (the same shape `rust/adapter/party5.ts` uses for a RAM window), so a recording holds only
// small synthetic ROMs; the ported Rust crate also exposes the byte-level function so the tool itself can
// hand it a 512 MB ROM without hex. The locating logic is the exported original, called as it is.
import { gen5BattleCode } from '../../shared/live/battle5.mjs';
import * as guard from './battle5.guard.ts';

/** Where a ROM puts its Gen 5 battle flag (`gen5BattleCode`). */
export interface BattleCode5 {
  /** The flag word's RAM address: `at` + the code's own flag offset (`0` for Black/White, `12` for Black 2/White 2). */
  addr: number;
  /** The RAM address the battle code's own bytes stand at while a battle runs. */
  at: number;
  /** Those bytes, as this ROM has them. */
  bytes: number[];
  /** The overlay that carries the battle code. */
  overlay: number;
  /** `'bw'` or `'b2w2'`. */
  family: string;
}

const fromHex = (hex: string): Uint8Array => {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
};

/**
 * `gen5BattleCode(rom)` with the ROM as lowercase hex: where this ROM keeps its battle code, or `null`
 * (another game, or its overlays give no single answer).
 */
export function battleCode5(romHex: string): BattleCode5 | null {
  guard.battleCode5(romHex);
  return gen5BattleCode(fromHex(romHex)) as BattleCode5 | null;
}
