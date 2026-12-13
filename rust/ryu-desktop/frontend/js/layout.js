// Where the two DS screens go, and where a click on them lands.
//
// Pure math, no DOM: a stage size and the options go in, one rect per screen comes out, and the
// pointer inverse comes back as a point on the DS bottom screen (0..255, 0..191) or null. The
// vocabulary follows melonDS: layout, sizing, rotation, gap, swap, integer scaling, filtering, and
// which side the binder sits on. The page draws whichever rects this module returns, so every
// arrangement is the same two textured quads.

/** The DS screen as the core sends it: each screen is 256x192 inside one 256x384 frame. */
const SCREEN = { w: 256, h: 192 };

export const LAYOUTS = ['vertical', 'horizontal', 'hybrid', 'single-top', 'single-bottom'];
export const SIZINGS = ['even', 'top', 'bottom'];
export const FILTERS = ['nearest', 'linear'];
export const PANELS = ['right', 'left', 'hidden'];
export const ROTATIONS = [0, 90, 180, 270];
export const GAP_MAX = 96;
export const STORAGE_KEY = 'ryu.layout.v1';

/** Today's look: stacked screens, both the same size, whole pixels, binder on the right. */
export const DEFAULTS = Object.freeze({
  layout: 'vertical',
  swap: false,
  sizing: 'even',
  gap: 0,
  rotation: 0,
  integer: true,
  filter: 'nearest',
  panel: 'right',
});

const TRUTHY = ['1', 'true', 'on', 'yes'];
const FALSY = ['0', 'false', 'off', 'no'];

function pick(value, allowed, fallback) {
  return allowed.includes(value) ? value : fallback;
}

function flag(value, fallback) {
  if (value === undefined || value === null || value === '') return fallback;
  if (typeof value === 'boolean') return value;
  if (typeof value === 'number') return value !== 0;
  if (typeof value === 'string') {
    const plain = value.trim().toLowerCase();
    if (TRUTHY.includes(plain)) return true;
    if (FALSY.includes(plain)) return false;
  }
  return fallback;
}

/** One option set, with every value inside its vocabulary. Never throws. */
export function normalize(options = {}) {
  const given = options && typeof options === 'object' ? options : {};
  const gap = Number(given.gap);
  const rotation = Number(given.rotation);
  return {
    layout: pick(given.layout, LAYOUTS, DEFAULTS.layout),
    swap: flag(given.swap, DEFAULTS.swap),
    sizing: pick(given.sizing, SIZINGS, DEFAULTS.sizing),
    gap: Number.isFinite(gap) ? Math.min(GAP_MAX, Math.max(0, Math.round(gap))) : DEFAULTS.gap,
    rotation: ROTATIONS.includes(rotation) ? rotation : DEFAULTS.rotation,
    integer: flag(given.integer, DEFAULTS.integer),
    filter: pick(given.filter, FILTERS, DEFAULTS.filter),
    panel: pick(given.panel, PANELS, DEFAULTS.panel),
  };
}

/** Turn a vector by a quarter count, clockwise as seen on screen (y grows down). */
function turn(dx, dy, degrees) {
  const angle = ((degrees % 360) + 360) % 360;
  if (angle === 90) return [-dy, dx];
  if (angle === 180) return [-dx, -dy];
  if (angle === 270) return [dy, -dx];
  return [dx, dy];
}

function other(which) {
  return which === 'top' ? 'bottom' : 'top';
}

/** The scale one screen takes inside a box. Integer scaling is a whole multiple, 1 at the least. */
function fitScale(boxW, boxH, integer) {
  const raw = Math.min(boxW / SCREEN.w, boxH / SCREEN.h);
  if (!Number.isFinite(raw) || raw <= 0) return 0;
  if (raw >= 1) return integer ? Math.floor(raw) : raw;
  return raw;
}

/** A screen at `scale`, centred in a box (the box and the screen share the 4:3 ratio). */
function place(box, scale) {
  const w = Math.max(1, Math.round(SCREEN.w * scale));
  const h = Math.max(1, Math.round(SCREEN.h * scale));
  return { x: box.x + (box.w - w) / 2, y: box.y + (box.h - h) / 2, w, h, scale };
}

/**
 * Two screens along one axis: stacked, or side by side. Each takes its share of the axis (even, or
 * the emphasized screen's 62%), and the pair as a whole is centred with exactly the gap between
 * them — no slack creeps in when integer scaling leaves room inside a cell.
 */
function pair(size, horizontal, o) {
  const axis = horizontal ? size.w : size.h;
  const cross = horizontal ? size.h : size.w;
  // A window narrower than the gap still gets both screens inside the stage.
  const gap = Math.min(o.gap, Math.max(0, axis - 2));
  const avail = Math.max(1, axis - gap);
  const first = o.swap ? 'bottom' : 'top';
  const second = other(first);
  let shares = [0.5, 0.5];
  if (o.sizing !== 'even') {
    shares = first === o.sizing ? [0.62, 0.38] : [0.38, 0.62];
  }
  const measure = (share) => {
    const boxW = horizontal ? avail * share : cross;
    const boxH = horizontal ? cross : avail * share;
    const scale = fitScale(boxW, boxH, o.integer);
    return {
      w: Math.max(1, Math.round(SCREEN.w * scale)),
      h: Math.max(1, Math.round(SCREEN.h * scale)),
    };
  };
  const [a, b] = [measure(shares[0]), measure(shares[1])];
  let at = (axis - (horizontal ? a.w + gap + b.w : a.h + gap + b.h)) / 2;
  const rects = {};
  for (const [which, d] of [[first, a], [second, b]]) {
    rects[which] = horizontal
      ? { x: at, y: (cross - d.h) / 2, w: d.w, h: d.h }
      : { x: (cross - d.w) / 2, y: at, w: d.w, h: d.h };
    at += (horizontal ? d.w : d.h) + gap;
  }
  return rects;
}

/** One large screen with the other small beside it, their bottoms in line. */
function hybrid(size, o) {
  const gap = Math.min(o.gap, Math.max(0, size.w - 1));
  // Emphasis names the screen that wants the large slot; swap then moves the pair across it.
  const emphasis = o.sizing === 'bottom' ? 'bottom' : 'top';
  const big = o.swap ? other(emphasis) : emphasis;
  const mainBoxW = Math.max(1, (size.w - gap) * 0.68);
  const mainScale = fitScale(mainBoxW, size.h, o.integer);
  const mainW = Math.max(1, Math.round(SCREEN.w * mainScale));
  const mainH = Math.max(1, Math.round(SCREEN.h * mainScale));
  const columnW = Math.max(1, size.w - gap - mainW);
  let miniScale = fitScale(columnW, Math.max(1, size.h * 0.45), o.integer);
  // The companion stays a companion: never more than two fifths of the main screen.
  const cap = mainScale * 0.42;
  if (miniScale > cap) miniScale = cap;
  // Whole multiples when there is room for one; a tiny window still gets a visible screen.
  if (o.integer) {
    const whole = Math.floor(miniScale);
    miniScale = whole >= 1 ? whole : (columnW >= SCREEN.w ? 1 : miniScale);
  }
  const miniW = Math.max(1, Math.round(SCREEN.w * miniScale));
  const miniH = Math.max(1, Math.round(SCREEN.h * miniScale));
  const blockW = mainW + gap + miniW;
  const blockH = Math.max(mainH, miniH);
  const left = (size.w - blockW) / 2;
  const top = (size.h - blockH) / 2;
  const large = { x: left, y: top + (blockH - mainH) / 2, w: mainW, h: mainH };
  const tiny = { x: left + mainW + gap, y: top + blockH - miniH, w: miniW, h: miniH };
  return big === 'top' ? { top: large, bottom: tiny } : { top: tiny, bottom: large };
}

/** One screen that fills the stage. */
function single(size, which, o) {
  const rect = place({ x: 0, y: 0, w: size.w, h: size.h }, fitScale(size.w, size.h, o.integer));
  return which === 'top' ? { top: rect, bottom: null } : { top: null, bottom: rect };
}

/**
 * The placement of both screens for a stage size and options.
 *
 * `screens.top` / `screens.bottom` are rects in stage CSS pixels, or null when that screen is not
 * shown. Each carries `orientation` (0/90/180/270, the same turn the page draws with), so a rotated
 * arrangement is still two axis-aligned quads.
 */
export function compute(stage, options) {
  const o = normalize(options);
  const width = Math.max(0, Math.round(Number(stage?.w) || 0));
  const height = Math.max(0, Math.round(Number(stage?.h) || 0));
  const empty = {
    stage: { w: width, h: height },
    rotation: o.rotation,
    screens: { top: null, bottom: null },
    block: null,
  };
  if (width < 1 || height < 1) return empty;

  // A quarter turn lays the arrangement out on swapped axes, so the fit uses the real room.
  const quarter = o.rotation === 90 || o.rotation === 270;
  const area = quarter ? { w: height, h: width } : { w: width, h: height };
  const arranged = o.layout === 'hybrid' ? hybrid(area, o)
    : o.layout === 'single-top' ? single(area, 'top', o)
      : o.layout === 'single-bottom' ? single(area, 'bottom', o)
        : pair(area, o.layout === 'horizontal', o);

  const aroundX = area.w / 2;
  const aroundY = area.h / 2;
  const stageX = width / 2;
  const stageY = height / 2;
  const screens = { top: null, bottom: null };
  for (const which of ['top', 'bottom']) {
    const rect = arranged[which];
    if (!rect) continue;
    const [dx, dy] = turn(rect.x + rect.w / 2 - aroundX, rect.y + rect.h / 2 - aroundY, o.rotation);
    const w = Math.max(1, Math.round(quarter ? rect.h : rect.w));
    const h = Math.max(1, Math.round(quarter ? rect.w : rect.h));
    screens[which] = {
      which,
      x: Math.round(stageX + dx - w / 2),
      y: Math.round(stageY + dy - h / 2),
      w,
      h,
      orientation: o.rotation,
    };
  }

  const shown = [screens.top, screens.bottom].filter(Boolean);
  const left = Math.min(...shown.map((r) => r.x));
  const top = Math.min(...shown.map((r) => r.y));
  const right = Math.max(...shown.map((r) => r.x + r.w));
  const bottom = Math.max(...shown.map((r) => r.y + r.h));
  return {
    stage: { w: width, h: height },
    rotation: o.rotation,
    screens,
    block: { x: left, y: top, w: right - left, h: bottom - top },
  };
}

function clampInt(value, max) {
  return Math.min(max, Math.max(0, Math.floor(value)));
}

/**
 * A pointer in stage CSS pixels, as a point on the DS bottom screen (0..255, 0..191).
 * Null when the pointer is not on the bottom screen: the top screen, the gap, or outside.
 */
export function hitTest(outcome, px, py) {
  const rect = outcome?.screens?.bottom;
  if (!rect) return null;
  if (!(px >= rect.x && px < rect.x + rect.w && py >= rect.y && py < rect.y + rect.h)) return null;
  const quarter = rect.orientation === 90 || rect.orientation === 270;
  const scaleX = rect.w / (quarter ? SCREEN.h : SCREEN.w);
  const scaleY = rect.h / (quarter ? SCREEN.w : SCREEN.h);
  const [dx, dy] = turn(
    (px - (rect.x + rect.w / 2)) / scaleX,
    (py - (rect.y + rect.h / 2)) / scaleY,
    -rect.orientation,
  );
  return {
    x: clampInt(SCREEN.w / 2 + dx, SCREEN.w - 1),
    y: clampInt(SCREEN.h / 2 + dy, SCREEN.h - 1),
  };
}

/** The inverse of `hitTest`: a DS point as stage CSS pixels. Used by the tests and the fixture. */
export function mapSource(outcome, which, x, y) {
  const rect = outcome?.screens?.[which];
  if (!rect) return null;
  const quarter = rect.orientation === 90 || rect.orientation === 270;
  const scale = (rect.w / (quarter ? SCREEN.h : SCREEN.w)
    + rect.h / (quarter ? SCREEN.w : SCREEN.h)) / 2;
  const [dx, dy] = turn(
    (x - SCREEN.w / 2) * scale,
    (y - SCREEN.h / 2) * scale,
    rect.orientation,
  );
  return { x: rect.x + rect.w / 2 + dx, y: rect.y + rect.h / 2 + dy };
}

// ---- remembering the choice --------------------------------------------------------------------

/** Options from the stored JSON, or the defaults when it is missing or unreadable. */
export function decode(raw) {
  if (typeof raw !== 'string' || !raw) return { ...DEFAULTS };
  try {
    return normalize(JSON.parse(raw));
  } catch {
    return { ...DEFAULTS };
  }
}

export function save(storage, options) {
  const clean = normalize(options);
  try {
    storage?.setItem(STORAGE_KEY, JSON.stringify(clean));
  } catch {
    // A webview with storage denied still plays: the choice just does not outlive the window.
  }
  return clean;
}

export function load(storage) {
  try {
    return decode(storage?.getItem(STORAGE_KEY));
  } catch {
    return { ...DEFAULTS };
  }
}

/** The page's own storage, which may be absent (a fixture opened as a plain file). */
export function readSaved() {
  return load(globalThis.localStorage);
}

export function writeSaved(options) {
  return save(globalThis.localStorage, options);
}

/** Options named in the URL, for the render checks and for sharing a setup. */
export function fromQuery(params) {
  if (!params || typeof params.get !== 'function') return { ...DEFAULTS };
  const raw = {};
  for (const key of Object.keys(DEFAULTS)) {
    const value = params.get(key);
    if (value !== null) raw[key] = value;
  }
  return normalize(raw);
}

/** The next layout in the menu's order — what F3 cycles through. */
export function nextLayout(options) {
  const clean = normalize(options);
  const at = LAYOUTS.indexOf(clean.layout);
  return { ...clean, layout: LAYOUTS[(at + 1) % LAYOUTS.length] };
}

/** One line for the bench report and the settings footer. */
export function describe(options) {
  const o = normalize(options);
  return [
    o.layout + (o.swap ? ' swapped' : ''),
    o.sizing,
    `gap ${o.gap}`,
    `rot ${o.rotation}°`,
    o.integer ? 'whole pixels' : 'fit',
    o.filter === 'nearest' ? 'sharp' : 'smooth',
    `panel ${o.panel}`,
  ].join(' · ');
}
