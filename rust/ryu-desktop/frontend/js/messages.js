// The room as the backend's text messages describe it, turned into what the binder draws.
//
// Pure on purpose — no DOM, no Tauri — so the rules that matter (who is in the room, in what order,
// what a hurt Pokémon looks like, what a move does to a foe's typing) are tested by `node --test`
// without a window: see test/. The page imports this module directly; the browser and the test
// runner read the same code.
//
// Two message contracts arrive here, and the same functions read both:
//   v1  me/snapshot carry party, zone, place, badges, battle — nothing more.
//   v2  adds gender, shiny, status, types, ability, nature, moves on a party entry, `cap` for the
//       run's next level cap, and `fight` for the wild/trainer battle on screen.
// A v2 field that is absent is *unknown*: it comes out of the view model as null or [] so the page
// can omit it or print "?", and is never filled in from a guess.

import { effectiveness, formatMultiplier } from './types.js';
import { applyTrades } from './trades.js';
import { applyBattle } from './battle.js';

export const DASH = '\u2014';

const GENDER_MARK = { M: '\u2642', F: '\u2640' };

/**
 * A room with nothing in it yet.
 * @param {string} youName the player's own name, from the launcher form
 */
export function initial(youName = 'you') {
  return {
    youName,
    me: null,
    room: null,
    players: {},
    online: [],
    paused: false,
    speed: 1,
    pad: null,
    error: null,
    trades: [],
    battle: null,
    world: null,
  };
}

/**
 * Apply one message from the backend. Unknown types (and anything malformed) return the state
 * untouched — the same object, so the renderer can skip a redraw.
 */
export function apply(state, message) {
  if (!message || typeof message !== 'object') return state;
  switch (message.type) {
    case 'me':
      return {
        ...state,
        me: {
          party: Array.isArray(message.party) ? message.party : [],
          zone: numberOr(message.zone),
          place: textOr(message.place),
          badges: message.badges ?? null,
          battle: typeof message.battle === 'boolean' ? message.battle : null,
          cap: capOf(message.cap),
          fight: fightOf(message.fight),
        },
      };
    case 'snapshot':
      return {
        ...state,
        room: message.room ?? state.room,
        players:
          message.players && typeof message.players === 'object' ? message.players : {},
      };
    case 'presence':
      return {
        ...state,
        room: message.room ?? state.room,
        online: Array.isArray(message.online) ? message.online.slice() : [],
      };
    case 'status':
      return {
        ...state,
        paused: message.paused === true,
        speed: numberOr(message.speed) ?? 1,
        pad: textOr(message.pad),
      };
    case 'error':
      return { ...state, error: String(message.message ?? 'the relay reported an error') };
    case 'world':
      return {
        ...state,
        world: {
          on: message.on === true,
          available: message.available === true,
          shown: Array.isArray(message.shown)
            ? message.shown.filter((name) => typeof name === 'string' && name !== '')
            : [],
        },
      };
    case 'trade':
    case 'trades': {
      // The trades reducer owns the rules; an ignored or unchanged message keeps the state object.
      const trades = applyTrades(state.trades, message);
      return trades === state.trades ? state : { ...state, trades };
    }
    case 'battle':
    case 'battles': {
      const battle = applyBattle(state.battle ?? null, message, state.dismissedBattles ?? []);
      return battle === (state.battle ?? null) ? state : { ...state, battle };
    }
    default:
      return state;
  }
}

/**
 * The cards to draw, in reading order: you first, then everybody else by name.
 * @returns {Array<object>}
 */
export function cards(state) {
  const names = new Set(Object.keys(state.players || {}));
  for (const name of state.online || []) names.add(name);
  names.delete(state.youName);
  const sorted = [...names].sort((a, b) => a.localeCompare(b));

  const list = [cardOf(state, state.youName, state.me, true)];
  for (const name of sorted) list.push(cardOf(state, name, state.players?.[name], false));
  return list;
}

/**
 * The whole binder page: the trainer card, the party as sleeves, the fight when there is one, and
 * the room's other players. Everything the renderer needs, and nothing it has to decide.
 */
export function binder(state) {
  const me = state.me || {};
  const [you, ...others] = cards(state);
  const fight = readFight(me.fight, you.party);
  const online = Array.isArray(state.online) ? state.online : [];

  return {
    you: {
      name: you.name,
      online: you.online,
      place: you.place,
      battle: me.battle === true,
      badges: { count: you.badgeSlots, total: 8 },
      cap: me.cap || capOf(null),
    },
    roomName: textOr(state.room),
    party: you.party,
    caught: you.party.filter((mon) => !mon.egg).length,
    fight,
    friends: others.map((card) => friendView(card, state.world)),
    online: { count: online.length, total: others.length + 1 },
    // The spread opens on the fight the backend read; the flag alone says "in a fight, not read".
    battle: fight !== null || me.battle === true,
    error: textOr(state.error),
  };
}

/** One player's card. */
function cardOf(state, name, data, you) {
  const info = data || {};
  const party = Array.isArray(info.party) ? info.party : [];
  const online = state.online || [];
  return {
    name,
    you,
    // Until the relay names the room, the player looking at the panel is online by definition.
    online: you ? online.length === 0 || online.includes(name) : online.includes(name),
    place: textOr(info.place) ?? (numberOr(info.zone) === null ? null : `Route ${info.zone}`),
    badges: badgesText(info.badges),
    badgeSlots: badgeCount(info.badges),
    battle: info.battle === true,
    party: party.map(monOf),
  };
}

/** One party row: the name to show, the level, and the hit points as a fraction of the track. */
export function monOf(mon, index) {
  const { hp, maxHp, percent, hpLevel } = hpOf(mon?.hp, mon?.maxHp);
  const gender = genderOf(mon);
  return {
    slot: mon?.dead ? '\u2020' : String(index + 1),
    key: mon?.key ?? null,
    nickname: textOr(mon?.nickname) ?? '',
    species: tidyName(textOr(mon?.name)) ?? tidyName(textOr(mon?.species)) ?? '',
    dex: numberOr(mon?.dex) ?? numberOr(mon?.species) ?? null,
    level: numberOr(mon?.level),
    hp,
    maxHp,
    percent,
    hpLevel,
    item: textOr(mon?.item) ?? '',
    egg: mon?.isEgg === true,
    dead: mon?.dead === true,
    gender,
    genderMark: gender === null ? null : GENDER_MARK[gender] ?? null,
    shiny: mon?.shiny === true,
    status: textOr(mon?.status),
    types: typesOf(mon?.types),
    ability: textOr(mon?.ability),
    nature: textOr(mon?.nature),
    moves: movesOf(mon?.moves),
  };
}

/** Badges as one line: a count, or the names when the relay sends them. */
export function badgesText(badges) {
  if (typeof badges === 'number' && Number.isFinite(badges)) return String(badges);
  if (Array.isArray(badges)) {
    if (badges.length === 0) return DASH;
    return badges
      .map((badge) =>
        typeof badge === 'string'
          ? badge
          : String(badge?.name ?? badge?.label ?? badge?.id ?? DASH),
      )
      .join(', ');
  }
  return textOr(badges) ?? DASH;
}

/** How many of the eight badge slots are filled; null when nothing is known. */
export function badgeCount(badges) {
  if (typeof badges === 'number' && Number.isFinite(badges)) {
    return Math.max(0, Math.min(8, Math.floor(badges)));
  }
  if (Array.isArray(badges)) return Math.min(badges.length, 8);
  return null;
}

/** The chips the panel shows for the session: paused, speed, pad, shared world. Only what is set. */
export function statusChips(state) {
  const chips = [];
  if (state.paused) chips.push({ key: 'paused', label: 'Paused' });
  if (numberOr(state.speed) !== null && state.speed > 1) {
    chips.push({ key: 'speed', label: `\u00d7${state.speed}` });
  }
  if (state.pad) chips.push({ key: 'pad', label: state.pad });
  const world = worldChip(state.world);
  if (world) chips.push(world);
  return chips;
}

/** The shared world chip: hidden until the backend's first `world` message; unavailable wins. */
export function worldChip(world) {
  if (!world) return null;
  if (!world.available) {
    return {
      key: 'world',
      label: 'Shared world unavailable',
      title: 'This ROM could not be patched; friends are not shown on the map',
    };
  }
  return world.on
    ? { key: 'world', label: 'Shared world' }
    : { key: 'world', label: 'Shared world off' };
}

/** True when this friend's ghost is on the local player's map right now. */
export function worldTag(world, name) {
  return Boolean(
    world && world.on && world.available && Array.isArray(world.shown) && world.shown.includes(name),
  );
}

// ---- the fight ---------------------------------------------------------------------------------

/** Whatever `fight` the message carried, read without inventing anything. */
function fightOf(fight) {
  if (!fight || typeof fight !== 'object') return null;
  const foes = Array.isArray(fight.foes) ? fight.foes.map(foeOf).filter(Boolean) : [];
  return {
    kind: fight.kind === 'wild' || fight.kind === 'trainer' ? fight.kind : null,
    active: Array.isArray(fight.active) ? fight.active.slice() : [],
    foes,
    catch: numberOr(fight.catch),
  };
}

/** The spread on screen: both sides, the moves against the foe's typing, the switch row. */
function readFight(raw, party) {
  if (!raw) return null;
  const activeSlot = activeIndexOf(party, raw.active);
  const mine = activeSlot === null ? null : party[activeSlot];
  return {
    kind: raw.kind,
    label: raw.kind === 'wild' ? 'Wild encounter' : raw.kind === 'trainer' ? 'Trainer battle' : 'Battle',
    foes: raw.foes,
    foe: raw.foes[0] ?? null,
    mine,
    activeSlot,
    catch: raw.catch,
    moves: mine ? moveRows(mine.moves, raw.foes) : [],
    switchRow: party.map((mon, index) => ({ ...mon, out: index === activeSlot })),
  };
}

/**
 * Which party slot is out. `active` is a list of slots the backend read; it may name the slot by
 * its key or by its 1-based number, so both are tried, in that order. Nothing matches → null,
 * and the spread shows no you-card rather than a guessed one.
 */
function activeIndexOf(party, active) {
  if (!Array.isArray(active)) return null;
  for (const entry of active) {
    const byKey = party.findIndex((mon) => mon.key !== null && String(mon.key) === String(entry));
    if (byKey !== -1) return byKey;
  }
  for (const entry of active) {
    const slot = numberOr(entry);
    if (slot !== null && slot >= 1 && slot <= party.length) return slot - 1;
  }
  return null;
}

/** One move card: what it is, and what it does to each foe on screen. */
function moveRows(moves, foes) {
  const list = Array.isArray(foes) ? foes : [];
  return moves.map((move) => {
    let vs;
    if (move.status) {
      vs = [{ text: DASH, cls: 'na', foe: null }];
    } else if (list.length === 0) {
      vs = [{ text: '?', cls: 'na', foe: null }];
    } else {
      vs = list.map((foe) => {
        const multiplier = effectiveness(move.type, foe.types);
        return { text: formatMultiplier(multiplier), cls: multiplierClass(multiplier), foe: foe.name };
      });
    }
    return { ...move, vs, powerLabel: powerLabel(move) };
  });
}

function multiplierClass(multiplier) {
  if (multiplier === null) return 'na';
  if (multiplier < 1) return 'half';
  if (multiplier === 1) return 'n1';
  return 'strong';
}

function powerLabel(move) {
  if (move.status) return 'no damage';
  return move.power === null ? 'power ?' : `${move.power} power`;
}

/** A foe on the battle spread. Unknown fields stay null so the card omits them. */
function foeOf(foe) {
  if (!foe || typeof foe !== 'object') return null;
  const { hp, maxHp, percent, hpLevel } = hpOf(foe.hp, foe.maxHp);
  const gender = genderOf(foe);
  return {
    name:
      tidyName(textOr(foe.name)) ??
      tidyName(textOr(typeof foe.species === 'string' ? foe.species : null)) ??
      '???',
    dex: numberOr(foe.dex) ?? numberOr(foe.species) ?? null,
    level: numberOr(foe.level),
    gender,
    genderMark: gender === null ? null : GENDER_MARK[gender] ?? null,
    shiny: foe.shiny === true,
    hp,
    maxHp,
    percent,
    hpLevel,
    status: textOr(foe.status),
    types: typesOf(foe.types),
    moves: movesOf(foe.moves),
  };
}

/** A friend's page: who they are, where, how many badges, and their party as small rows. */
function friendView(card, world) {
  return {
    name: card.name,
    online: card.online,
    onMap: card.online && worldTag(world, card.name),
    place: card.place,
    battle: card.battle,
    badges: { count: card.badgeSlots, total: 8 },
    party: card.party,
    lead: card.party[0] ?? null,
  };
}

// ---- small readers -----------------------------------------------------------------------------

function capOf(cap) {
  const boss = textOr(cap?.boss);
  const level = numberOr(cap?.level);
  return { known: boss !== null || level !== null || cap?.level === 0, boss, level };
}

function genderOf(mon) {
  const raw = textOr(mon?.gender);
  if (raw === null) return null;
  const letter = raw.charAt(0).toUpperCase();
  return letter === 'M' || letter === 'F' ? letter : null;
}

function typesOf(types) {
  if (!Array.isArray(types)) return [];
  return types.map((type) => textOr(type)).filter((type) => type !== null);
}

function movesOf(moves) {
  if (!Array.isArray(moves)) return [];
  return moves
    .filter((move) => move && typeof move === 'object')
    .map((move) => ({
      name: textOr(move.name) ?? DASH,
      type: textOr(move.type),
      power: numberOr(move.power),
      category: textOr(move.category),
      status: String(move.category ?? '').toLowerCase() === 'status',
    }));
}

function hpOf(hp, maxHp) {
  const current = numberOr(hp);
  const max = numberOr(maxHp);
  const ratio = current !== null && max !== null && max > 0 ? clamp(current / max) : null;
  return {
    hp: current,
    maxHp: max,
    percent: ratio === null ? null : Math.round(ratio * 1000) / 10,
    hpLevel: ratio === null ? null : ratio <= 0.2 ? 'low' : ratio <= 0.5 ? 'mid' : 'full',
  };
}

/**
 * The ROM hands out species names in capitals ("BULBASAUR"); a page reads them tidied. Mixed case
 * names are left exactly as sent — only an ALL-CAPS name is rewritten.
 */
function tidyName(name) {
  if (name === null) return null;
  if (name !== name.toUpperCase() || !/[A-Z]/.test(name)) return name;
  return name
    .split(/([\s-])/)
    .map((part) =>
      /^[\s-]$/.test(part) || part === ''
        ? part
        : part.charAt(0).toUpperCase() + part.slice(1).toLowerCase(),
    )
    .join('');
}

function clamp(value) {
  return Math.max(0, Math.min(1, value));
}

function numberOr(value) {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function textOr(value) {
  if (value === undefined || value === null) return null;
  const text = String(value).trim();
  return text === '' ? null : text;
}

/** A command the backend refused, shown on the panel's error line. */
export function commandError(state, command, err, label = 'Trade') {
  const text = err instanceof Error ? err.message : String(err ?? `${command} failed`);
  return { ...state, error: `${label}: ${text}` };
}
