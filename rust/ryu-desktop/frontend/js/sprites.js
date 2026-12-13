// Sprites, at runtime, by National Dex number — the way the proposal fetches them.
//
// Nothing is bundled with the app: a `.spr` starts as an empty plate and asks PokeAPI's public sprite
// tree for the number it needs. Generation-vii icons first (they stop at Zeraora, #807), then the
// HOME renders, then the plain front sprite; a shiny pulls the shiny path of each first. One probe
// per sprite is remembered for the life of the page, images are only asked for when they scroll into
// view, and a sprite that never arrives becomes an initials chip — offline is a look, not a break.

const BASE = 'https://raw.githubusercontent.com/PokeAPI/sprites/master/sprites/pokemon';
const ICON_MAX = 807; // generation-vii icons end at Zeraora

/** The URLs to try for one sprite, best first. Empty when there is no number to fetch by. */
export function spriteSources(dex, shiny = false) {
  if (!Number.isInteger(dex) || dex < 1) return [];
  const plain = [];
  const glinting = [];
  if (dex <= ICON_MAX) {
    plain.push(`${BASE}/versions/generation-vii/icons/${dex}.png`);
    glinting.push(`${BASE}/versions/generation-vii/icons/shiny/${dex}.png`);
  }
  plain.push(`${BASE}/other/home/${dex}.png`);
  glinting.push(`${BASE}/other/home/shiny/${dex}.png`);
  plain.push(`${BASE}/${dex}.png`);
  // A shiny with no shiny render falls back to the ordinary one rather than to an initials chip.
  return shiny ? [...glinting, ...plain] : plain;
}

// `dex|shiny` → the first URL that loaded, or null. A promise, so two cards asking at once share
// the one request instead of racing each other.
const cache = new Map();

/** The first sprite URL that loads for this species, or null. Remembered for the page's life. */
export function spriteUrl(dex, shiny = false) {
  if (!Number.isInteger(dex) || dex < 1) return Promise.resolve(null);
  const key = `${dex}|${shiny ? 1 : 0}`;
  if (!cache.has(key)) cache.set(key, firstThatLoads(spriteSources(dex, shiny)));
  return cache.get(key);
}

async function firstThatLoads(sources) {
  for (const url of sources) {
    if (await loads(url)) return url;
  }
  return null;
}

function loads(url) {
  if (typeof Image === 'undefined') return Promise.resolve(false);
  return new Promise((resolve) => {
    const probe = new Image();
    probe.addEventListener('load', () => resolve(probe.naturalWidth > 0), { once: true });
    probe.addEventListener('error', () => resolve(false), { once: true });
    probe.src = url;
  });
}

// Only ask for a sprite once its plate is near the viewport: a long room costs nothing until it is
// looked at.
let observer = null;

function watch(plate, load) {
  if (typeof IntersectionObserver === 'undefined') {
    load();
    return;
  }
  if (!observer) {
    observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          observer.unobserve(entry.target);
          entry.target.__load?.();
        }
      },
      { rootMargin: '150px' },
    );
  }
  plate.__load = load;
  observer.observe(plate);
}

/**
 * A sprite plate: an element that fills itself in. Give it the dex number and a name to fall back
 * on; without a number it is an initials chip straight away.
 * @param {{dex?: number|null, shiny?: boolean, name?: string|null}} options
 * @returns {HTMLElement}
 */
export function sprite({ dex = null, shiny = false, name = null } = {}) {
  const plate = document.createElement('span');
  plate.className = 'spr';
  plate.dataset.n = initialsOf(name);
  if (name) plate.title = name;
  const number = Number.isInteger(dex) ? dex : null;
  if (number === null) {
    miss(plate);
  } else {
    watch(plate, () => {
      spriteUrl(number, shiny).then((url) => (url ? place(plate, url) : miss(plate)));
    });
  }
  return plate;
}

function place(plate, url) {
  const img = new Image();
  img.alt = '';
  img.decoding = 'async';
  img.addEventListener('error', () => miss(plate), { once: true });
  img.src = url;
  plate.append(img);
}

function miss(plate) {
  plate.classList.add('miss');
  if (plate.querySelector('b')) return;
  const chip = document.createElement('b');
  chip.textContent = plate.dataset.n || '??';
  plate.append(chip);
}

/** Two letters to recognise a sprite that never arrived: "Mr. Mime" → MM, "Bulbasaur" → BU. */
export function initialsOf(name) {
  const text = String(name ?? '').trim();
  if (text === '') return '??';
  const words = text.split(/[\s-]+/).filter((word) => word !== '');
  if (words.length >= 2) return (words[0].charAt(0) + words[1].charAt(0)).toUpperCase();
  return text.slice(0, 2).toUpperCase();
}
