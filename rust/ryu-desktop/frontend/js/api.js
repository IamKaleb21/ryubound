// The only place the page talks to the Rust side. In the app every call is a Tauri command; opened
// as a plain file in a browser there is no backend, so each call answers with a fixture instead and
// the page stays editable without building anything.

import { fixture } from './fixture.js';

const tauri = globalThis.window ? window.__TAURI__ : undefined;

/** A room code for the browser-only fixture page, where the Rust generator is not reachable. */
function fallbackRoom() {
  const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
  const bytes = new Uint8Array(12);
  if (globalThis.crypto && typeof globalThis.crypto.getRandomValues === 'function') {
    globalThis.crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) bytes[i] = Math.floor(Math.random() * 256);
  }
  return [...bytes].map((byte) => alphabet[byte % alphabet.length]).join('');
}

/** `true` when the page runs inside the app (commands are real). */
export const inTauri = Boolean(tauri && tauri.core && tauri.core.invoke);

async function call(command, args, fallback) {
  if (!inTauri) return typeof fallback === 'function' ? fallback() : fallback;
  return tauri.core.invoke(command, args);
}

export const api = {
  info: () => call('launcher_info', undefined, fixture.info),
  remember: (form) => call('remember', { form }, undefined),
  checkRom: (path) => call('check_rom', { path }, undefined),
  hostAddress: () => call('host_address', undefined, fixture.info.host_address),
  generateRoom: () => call('generate_room', undefined, fallbackRoom),
  startGame: (form) => call('start_game', { form }, fixture.started),
  stopGame: () => call('stop_game', undefined, undefined),
  setKey: (key, down) => call('set_key', { key, down }, undefined),
  setTouch: (x, y) => call('set_touch', { x, y }, undefined),
  reportStats: (report) => call('report_stats', { report }, undefined),
  savePng: (data) => call('save_png', { data }, 'fixture.png'),

  /** Trades: the L8 contract between the Binder and the backend (slot 0-5; null slot = decline). */
  tradeOffer: (to, slot) => call('trade_offer', { to, slot }, { id: 'fixture-trade' }),
  tradeAnswer: (id, slot = null) => call('trade_answer', { id, slot: slot ?? null }, undefined),
  tradeConfirm: (id) => call('trade_confirm', { id }, undefined),
  tradeCancel: (id) => call('trade_cancel', { id }, undefined),

  /** PvP battles (L31): accept/decline an invite, cancel a waiting or running battle. */
  battleAccept: (id) => call('battle_accept', { id }, undefined),
  battleDecline: (id) => call('battle_decline', { id }, undefined),
  battleCancel: (id) => call('battle_cancel', { id }, undefined),

  /** Shared world: turn the ghost driver on or off for the running session. */
  setSharedWorld: (on) => call('set_shared_world', { on: Boolean(on) }, undefined),

  /** The native file dialog (tauri-plugin-dialog), with a filter and a title. */
  openFile: (options) => call('plugin:dialog|open', { options }, null),
};
