/* global URL, process */
// Inputs for the battle5-rs recording (rust-anything `domain.generator`): every fixture ROM as lowercase
// hex, in name order. A recorded case holds the ROM itself, so the recording replays anywhere.
import { readdirSync, readFileSync } from 'node:fs';

const dir = new URL('./fixtures/', import.meta.url);
const names = readdirSync(dir)
  .filter((name) => name.endsWith('.nds'))
  .sort();
for (const name of names) {
  const hex = readFileSync(new URL(name, dir)).toString('hex');
  process.stdout.write(`${JSON.stringify({ fn: 'battleCode5', args: [hex] })}\n`);
}
