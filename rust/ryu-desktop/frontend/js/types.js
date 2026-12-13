// The type chart, and nothing else.
//
// Gen 6 on (X/Y and later, so Boundless Black 2): Fairy exists, and Steel takes Ghost and Dark
// normally. A type the chart does not know — a ROM hack's own type, "???" — is *unknown*, not
// neutral: `effectiveness` answers null so the page can print "?" instead of a made-up multiplier.
//
// Pure on purpose: no DOM, no network, no game data. Ported from souldew's shared/typechart.mjs
// (retailSingle with gen ≥ 6, plus the Fairy matchups).

/** The attacking types, in the order a dex lists them. */
export const TYPES = Object.freeze([
  'Normal', 'Fighting', 'Flying', 'Poison', 'Ground', 'Rock', 'Bug', 'Ghost', 'Steel',
  'Fire', 'Water', 'Grass', 'Electric', 'Psychic', 'Ice', 'Dragon', 'Dark', 'Fairy',
]);

// attacker → { defender: multiplier }, only what is not 1×. Lowercase keys; display uses TYPES.
const CHART = {
  normal: { rock: 0.5, ghost: 0, steel: 0.5 },
  fighting: { normal: 2, flying: 0.5, poison: 0.5, rock: 2, bug: 0.5, ghost: 0, steel: 2, psychic: 0.5, ice: 2, dark: 2, fairy: 0.5 },
  flying: { fighting: 2, rock: 0.5, bug: 2, steel: 0.5, grass: 2, electric: 0.5 },
  poison: { poison: 0.5, ground: 0.5, rock: 0.5, ghost: 0.5, steel: 0, grass: 2, fairy: 2 },
  ground: { flying: 0, poison: 2, rock: 2, bug: 0.5, steel: 2, fire: 2, grass: 0.5, electric: 2 },
  rock: { fighting: 0.5, flying: 2, ground: 0.5, bug: 2, steel: 0.5, fire: 2, ice: 2 },
  bug: { fighting: 0.5, flying: 0.5, poison: 0.5, ghost: 0.5, steel: 0.5, fire: 0.5, grass: 2, psychic: 2, dark: 2, fairy: 0.5 },
  ghost: { normal: 0, ghost: 2, psychic: 2, dark: 0.5 },
  steel: { rock: 2, steel: 0.5, fire: 0.5, water: 0.5, electric: 0.5, ice: 2, fairy: 2 },
  fire: { rock: 0.5, bug: 2, steel: 2, fire: 0.5, water: 0.5, grass: 2, ice: 2, dragon: 0.5 },
  water: { ground: 2, rock: 2, fire: 2, water: 0.5, grass: 0.5, dragon: 0.5 },
  grass: { flying: 0.5, poison: 0.5, ground: 2, rock: 2, bug: 0.5, steel: 0.5, fire: 0.5, water: 2, grass: 0.5, dragon: 0.5 },
  electric: { flying: 2, ground: 0, water: 2, grass: 0.5, electric: 0.5, dragon: 0.5 },
  psychic: { fighting: 2, poison: 2, steel: 0.5, psychic: 0.5, dark: 0 },
  ice: { flying: 2, ground: 2, steel: 0.5, fire: 0.5, water: 0.5, grass: 2, ice: 0.5, dragon: 2 },
  dragon: { steel: 0.5, dragon: 2, fairy: 0 },
  dark: { fighting: 0.5, ghost: 2, psychic: 2, dark: 0.5, fairy: 0.5 },
  fairy: { fighting: 2, poison: 0.5, steel: 0.5, fire: 0.5, dragon: 2, dark: 2 },
};

const key = (type) => (typeof type === 'string' ? type.trim().toLowerCase() : '');

/** Does the chart know this type? Any case, as the messages send names capitalized. */
export function chartable(type) {
  const name = key(type);
  return name !== '' && Object.prototype.hasOwnProperty.call(CHART, name);
}

/** One attacking type against one defending type; null when either side is unknown. */
function single(attacker, defender) {
  const a = key(attacker);
  const d = key(defender);
  if (!chartable(a) || !chartable(d)) return null;
  return CHART[a][d] ?? 1;
}

/**
 * A move's multiplier against a defender's one or two types: 0, 0.25, 0.5, 1, 2 or 4.
 * Null when the attacker's type or any defender type is unknown — the page shows "?" then.
 * @param {string} moveType
 * @param {string[]|null} defenderTypes
 */
export function effectiveness(moveType, defenderTypes) {
  if (!Array.isArray(defenderTypes) || defenderTypes.length === 0) return null;
  if (!chartable(moveType)) return null;
  let out = 1;
  for (const type of new Set(defenderTypes.map(key))) {
    const m = single(moveType, type);
    if (m === null) return null;
    out *= m;
  }
  return out;
}

/** How a multiplier is written on a move card: ×0 ×¼ ×½ ×1 ×2 ×4, or "?" when unknown. */
export function formatMultiplier(multiplier) {
  if (multiplier === 0) return '\u00d70';
  if (multiplier === 0.25) return '\u00d7\u00bc';
  if (multiplier === 0.5) return '\u00d7\u00bd';
  if (multiplier === 1) return '\u00d71';
  if (multiplier === 2) return '\u00d72';
  if (multiplier === 4) return '\u00d74';
  return '?';
}
