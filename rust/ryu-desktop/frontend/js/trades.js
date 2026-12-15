// The Binder's trades: pure reducers over the backend's trade messages plus the copy each phase
// shows. No DOM and no Tauri, so `node --test` exercises every rule without a window.
//
// Contract (odd/tasks/ryubound-trades.md, L8): the backend sends `trade` on every change and
// `trades` once on connect; each trade is kept once, by its id, in arrival order. A finished trade
// (saved, declined, cancelled, failed) is removed by `dismissTrade`; an open one cannot be.
// L9: `give` and `get` are VIEWER-RELATIVE for both roles — `give` is the mon this player gives,
// `get` is the mon this player receives. Partner in `offered` has `give: null` and `get` = the
// proposer's mon; from `answered` on both are set.

export const PHASES = [
  'offered', 'answered', 'confirmed', 'written', 'saved', 'declined', 'cancelled', 'failed',
];

const PHASE_SET = new Set(PHASES);
// Cancellable until it is written: once the bytes are in RAM, the trade runs to saved.
const CANCELLABLE = new Set(['offered', 'answered']);
const TERMINAL = new Set(['saved', 'declined', 'cancelled', 'failed']);

/** One trade record as the page keeps it, or null when the message cannot be read. */
export function normalizeTrade(raw) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const id = raw.id === undefined || raw.id === null ? '' : String(raw.id).trim();
  if (id === '') return null;
  if (raw.role !== 'proposer' && raw.role !== 'partner') return null;
  if (!PHASE_SET.has(raw.phase)) return null;
  const trade = {
    id,
    role: raw.role,
    partner: textOr(raw.partner) ?? '',
    phase: raw.phase,
    give: monOrNull(raw.give),
    get: monOrNull(raw.get),
    error: textOr(raw.error),
  };
  // Optional field for trades driven by the game's own screens (step 3): old Binder trades keep
  // the shape they always had.
  if (raw.via === 'game') trade.via = 'game';
  return trade;
}

/** Whether this trade was started by talking to a friend's ghost in the field. */
export function isGameTrade(trade) {
  return Boolean(trade) && trade.via === 'game';
}

/**
 * Apply one `trade` or `trades` message to the trades list. Anything else, or anything malformed,
 * returns the list it was given untouched (same reference).
 */
export function applyTrades(trades, message) {
  const list = Array.isArray(trades) ? trades : [];
  if (!message || typeof message !== 'object') return list;

  if (message.type === 'trades') {
    if (!Array.isArray(message.trades)) return list;
    const next = [];
    const seen = new Set();
    for (const raw of message.trades) {
      const trade = normalizeTrade(raw);
      if (!trade || seen.has(trade.id)) continue;
      seen.add(trade.id);
      next.push(trade);
    }
    return sameList(list, next) ? list : next;
  }

  if (message.type === 'trade') {
    const trade = normalizeTrade(message.trade);
    if (!trade) return list;
    const index = list.findIndex((entry) => entry.id === trade.id);
    if (index === -1) return [...list, trade];
    if (sameTrade(list[index], trade)) return list;
    const next = list.slice();
    next[index] = trade;
    return next;
  }

  return list;
}

/** Remove a finished trade. Unknown ids and still-open trades leave the list unchanged. */
export function dismissTrade(trades, id) {
  const list = Array.isArray(trades) ? trades : [];
  const index = list.findIndex((entry) => entry.id === String(id));
  if (index === -1) return list;
  if (!TERMINAL.has(list[index].phase)) return list;
  return [...list.slice(0, index), ...list.slice(index + 1)];
}

/** The partner must pick a Pokémon of their own, or decline. */
export function canAnswer(trade) {
  if (isGameTrade(trade)) return false;
  return Boolean(trade) && trade.role === 'partner' && trade.phase === 'offered';
}

/** The proposer accepts the partner's pick. */
export function canConfirm(trade) {
  if (isGameTrade(trade)) return false;
  return Boolean(trade) && trade.role === 'proposer' && trade.phase === 'answered';
}

/** A trade can be cancelled until data is exchanged (from `confirmed` on, a side may be prepared). */
export function canCancel(trade) {
  return Boolean(trade) && CANCELLABLE.has(trade.phase);
}

/** A finished trade is dismissed by the player once they have read it. */
export function canDismiss(trade) {
  return Boolean(trade) && TERMINAL.has(trade.phase);
}

/**
 * The mons a trade card shows, in reading order, each with its viewer-side label. Only non-null
 * mons are listed: the proposer in `offered` has just `give`; the partner in `offered` has just
 * `get` (the proposer's mon, shown as coming from them); from `answered` on both are shown.
 */
export function tradeMons(trade) {
  if (!trade) return [];
  const incoming = trade.role === 'partner' && trade.phase === 'offered';
  const rows = [];
  if (trade.give) rows.push({ kind: 'give', label: 'You give', mon: trade.give });
  if (trade.get) {
    rows.push({
      kind: 'get',
      label: incoming ? `From ${trade.partner || 'them'}` : 'You get',
      mon: trade.get,
    });
  }
  return rows;
}

/** The one line the card shows for the trade's current role and phase. */
export function tradeText(trade) {
  if (!trade) return '';
  const partner = trade.partner || 'your friend';
  if (isGameTrade(trade)) {
    if (trade.phase === 'offered' && trade.role === 'partner') {
      return `Talk to ${partner} on the map to choose your Pokémon`;
    }
    if (trade.phase === 'offered' || trade.phase === 'answered') {
      return `Waiting for ${partner} to choose\u2026`;
    }
  }
  switch (trade.phase) {
    case 'offered':
      return trade.role === 'proposer'
        ? `Waiting for ${partner}`
        : `Choose a Pokémon to give ${partner} in return, or decline.`;
    case 'answered':
      if (trade.error) return trade.error;
      return trade.role === 'proposer'
        ? `Confirm to trade ${monName(trade.give)} for ${monName(trade.get)}.`
        : `Waiting for ${partner} to confirm.`;
    case 'confirmed':
      // A reason from the backend (waiting for the partner, a duplicate to resolve) wins.
      return trade.error || 'Trading\u2026 (happens as soon as both games are out of battle)';
    case 'written':
      return `Traded! Save your game to keep ${monName(trade.get)}`;
    case 'saved':
      return 'Trade saved.';
    case 'declined':
      return trade.error || 'Trade declined.';
    case 'cancelled':
      return trade.error || 'Trade cancelled.';
    case 'failed':
      return trade.error || 'Trade failed.';
    default:
      return '';
  }
}

// ---- small readers -----------------------------------------------------------------------------

function monOrNull(mon) {
  if (!mon || typeof mon !== 'object' || Array.isArray(mon)) return null;
  return { ...mon };
}

function sameList(a, b) {
  if (a.length !== b.length) return false;
  for (let index = 0; index < a.length; index += 1) {
    if (!sameTrade(a[index], b[index])) return false;
  }
  return true;
}

function sameTrade(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}

function monName(mon) {
  if (!mon || typeof mon !== 'object') return 'your new Pokémon';
  const nickname = textOr(mon.nickname);
  if (nickname) return nickname;
  const name = tidyName(textOr(mon.name));
  if (name) return name;
  const species = tidyName(textOr(mon.species));
  if (species) return species;
  return 'your new Pokémon';
}

/** Same reading as messages.js: only an ALL-CAPS ROM name is tidied for display. */
function tidyName(name) {
  if (name === null) return '';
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

function textOr(value) {
  if (value === undefined || value === null) return null;
  const text = String(value).trim();
  return text === '' ? null : text;
}
