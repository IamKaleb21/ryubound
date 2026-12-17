// The Binder's PvP battles (step 3, odd task L31): pure reducers over the backend's battle events
// and the copy each phase shows. No DOM and no Tauri, so `node --test` exercises every rule.

export const BATTLE_PHASES = [
  'invited', 'waiting', 'battle', 'ended', 'declined', 'cancelled', 'failed',
];

const PHASE_SET = new Set(BATTLE_PHASES);
const TERMINAL = new Set(['ended', 'declined', 'cancelled', 'failed']);

/** The hint the backend sends when the friend is lost while the move menu is open (L30). */
export const LOST_HINT = 'Your friend left — choose a move to leave the battle';

/** One battle card as the page keeps it, or null when the message cannot be read. */
export function normalizeBattle(raw) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const id = raw.id === undefined || raw.id === null ? '' : String(raw.id).trim();
  if (id === '') return null;
  if (raw.role !== 'inviter' && raw.role !== 'accepter') return null;
  if (!PHASE_SET.has(raw.phase)) return null;
  return {
    id,
    role: raw.role,
    partner: textOr(raw.partner) ?? '',
    phase: raw.phase,
    error: textOr(raw.error),
    hint: textOr(raw.hint),
  };
}

/**
 * Apply one `battle` or `battles` message; malformed or unchanged messages return `current`.
 * Battles whose id is in `dismissed` (cards the player closed) are ignored.
 */
export function applyBattle(current, message, dismissed = []) {
  if (!message || typeof message !== 'object') return current;
  const closed = (battle) => dismissed.includes(battle.id);
  if (message.type === 'battle') {
    const battle = normalizeBattle(message.battle);
    if (!battle || closed(battle)) return current;
    if (current && sameBattle(current, battle)) return current;
    return battle;
  }
  if (message.type === 'battles') {
    if (!Array.isArray(message.battles)) return current;
    let next = null;
    for (const raw of message.battles) {
      const battle = normalizeBattle(raw);
      if (battle && !closed(battle)) next = battle;
    }
    if (next === null) return current === null ? current : null;
    if (current && sameBattle(current, next)) return current;
    return next;
  }
  return current;
}

/** The accepter can accept or decline an open invite. */
export function canBattleAnswer(battle) {
  return Boolean(battle) && battle.phase === 'invited' && battle.role === 'accepter';
}

/** The waiting or running battle can be cancelled. */
export function canBattleCancel(battle) {
  return Boolean(battle) && (battle.phase === 'waiting' || battle.phase === 'battle');
}

/** The buttons one battle card shows, in reading order. */
export function battleActions(battle) {
  if (canBattleAnswer(battle)) {
    return [
      { action: 'accept', label: 'Accept' },
      { action: 'decline', label: 'Decline' },
    ];
  }
  if (canBattleCancel(battle)) {
    return [{ action: 'cancel', label: 'Cancel' }];
  }
  if (battleDone(battle)) {
    return [{ action: 'dismiss', label: 'Dismiss' }];
  }
  return [];
}

/** The one line the battle card shows for its phase. */
export function battleText(battle) {
  if (!battle) return '';
  const partner = battle.partner || 'your friend';
  switch (battle.phase) {
    case 'invited':
      return `Battle invite from ${partner}.`;
    case 'waiting':
      return `Waiting for ${partner} to start the battle\u2026`;
    case 'battle':
      return `In battle with ${partner}.`;
    case 'ended':
      return 'Battle ended.';
    case 'declined':
      return battle.error || 'Battle declined.';
    case 'cancelled':
      return battle.error || 'Battle cancelled.';
    case 'failed':
      return battle.error || 'Battle failed.';
    default:
      return '';
  }
}

/** The lost-friend move hint, when the backend sent one. */
export function battleHint(battle) {
  return battle && battle.hint ? battle.hint : null;
}

/** Whether a battle card is finished (no actions remain). */
export function battleDone(battle) {
  return Boolean(battle) && TERMINAL.has(battle.phase);
}

function sameBattle(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}

function textOr(value) {
  if (value === undefined || value === null) return null;
  const text = String(value).trim();
  return text === '' ? null : text;
}
