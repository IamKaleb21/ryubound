// The room as the backend's text messages describe it, turned into what the panel draws.
//
// Pure on purpose — no DOM, no Tauri — so the rules that matter (who is in the room, in what order,
// what a hurt Pokémon looks like) are tested by `node --test` without a window: see test/. The page
// imports this module directly; the browser and the test runner read the same code.

export const DASH = '—';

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
    battle: info.battle === true,
    party: party.map(monOf),
  };
}

/** One party row: the name to show, the level, and the hit points as a fraction of the track. */
export function monOf(mon, index) {
  const hp = numberOr(mon?.hp);
  const maxHp = numberOr(mon?.maxHp);
  const ratio = hp !== null && maxHp !== null && maxHp > 0 ? clamp(hp / maxHp) : null;
  return {
    slot: mon?.dead ? '\u2020' : String(index + 1),
    nickname: textOr(mon?.nickname) ?? '',
    species: textOr(mon?.name) ?? textOr(mon?.species) ?? '',
    level: numberOr(mon?.level),
    hp,
    maxHp,
    percent: ratio === null ? null : Math.round(ratio * 1000) / 10,
    hpLevel: ratio === null ? null : ratio <= 0.2 ? 'low' : ratio <= 0.5 ? 'mid' : 'full',
    item: textOr(mon?.item) ?? '',
    egg: mon?.isEgg === true,
    dead: mon?.dead === true,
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

/** The chips the panel shows for the session: paused, speed, pad. Only what is set. */
export function statusChips(state) {
  const chips = [];
  if (state.paused) chips.push({ key: 'paused', label: 'Paused' });
  if (numberOr(state.speed) !== null && state.speed > 1) {
    chips.push({ key: 'speed', label: `\u00d7${state.speed}` });
  }
  if (state.pad) chips.push({ key: 'pad', label: state.pad });
  return chips;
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
