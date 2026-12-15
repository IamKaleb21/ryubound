// The layout menu: the compact popover from the binder's header that changes how the two DS screens
// sit. It owns no state — every control reports the whole option set to `onChange`, and the page
// remembers it. The look is the binder's: sunk wells, one gold accent, mono for the measurement
// line, all from the tokens at the top of style.css.

import {
  DEFAULTS,
  FILTERS,
  LAYOUTS,
  PANELS,
  ROTATIONS,
  SIZINGS,
  describe,
  normalize,
} from './layout.js';

const LAYOUT_NAMES = {
  vertical: 'Vertical',
  horizontal: 'Horizontal',
  hybrid: 'Hybrid',
  'single-top': 'Top only',
  'single-bottom': 'Bottom only',
};
const PANEL_NAMES = { right: 'Right', left: 'Left', hidden: 'Hidden' };
const SIZING_NAMES = { even: 'Even', top: 'Top', bottom: 'Bottom' };
const FILTER_NAMES = { nearest: 'Sharp', linear: 'Smooth' };

function h(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === 'class') node.className = value;
    else if (key === 'text') node.textContent = value;
    else if (key.startsWith('on')) node.addEventListener(key.slice(2).toLowerCase(), value);
    else if (value !== undefined && value !== null) node.setAttribute(key, String(value));
  }
  node.append(...children.filter((child) => child !== null && child !== undefined));
  return node;
}

/** A labelled group: the name on top, the control under it. */
function group(name, control) {
  const id = `lg-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`;
  control.id = id;
  return h('div', { class: 'lg-group', role: 'group', 'aria-labelledby': `${id}-label` },
    h('span', { class: 'lg-label', id: `${id}-label`, text: name }),
    control);
}

/** The launcher's segmented switch, reused: radio inputs inside labels, one gold-lit choice. */
function segmented(name, values, names, onPick) {
  const wrap = h('div', { class: 'segmented lg-seg', 'data-count': String(values.length),
    role: 'radiogroup', 'aria-label': name });
  for (const value of values) {
    const input = h('input', { type: 'radio', name: `lg-${name}`, value });
    input.addEventListener('change', () => {
      if (input.checked) onPick(value);
    });
    wrap.append(h('label', { class: 'segment' }, input,
      h('span', { text: names[value] ?? String(value) })));
  }
  return wrap;
}

function toggle(name, onFlip, { id = null } = {}) {
  const input = h('input', { type: 'checkbox' });
  if (id) input.id = id;
  input.addEventListener('change', () => onFlip(input.checked));
  const label = h('label', { class: 'lg-switch' }, input,
    h('span', { class: 'lg-track', 'aria-hidden': 'true' }, h('span', { class: 'lg-knob' })),
    h('span', { class: 'lg-switch-name', text: name }));
  return { label, input };
}

/**
 * @param {object} options
 * @param {HTMLElement} options.mount  where the popover lives
 * @param {(options: object) => void} options.onChange  every edit, already normalized
 * @param {(open: boolean) => void} [options.onOpenChange]  the menu opened or closed
 * @param {(on: boolean) => void} [options.onSharedWorld]  the shared world toggle flipped
 */
export function createSettings({ mount, onChange, onOpenChange, onSharedWorld }) {
  let current = { ...DEFAULTS };
  let world = null;
  let opener = null;

  const layoutSelect = h('select', { class: 'lg-select', 'aria-label': 'Screen layout' });
  for (const layout of LAYOUTS) {
    layoutSelect.append(h('option', { value: layout, text: LAYOUT_NAMES[layout] }));
  }
  layoutSelect.addEventListener('change', () => set({ layout: layoutSelect.value }));

  const sizes = segmented('sizing', SIZINGS, SIZING_NAMES, (v) => set({ sizing: v }));
  const rotation = segmented('rotation', ROTATIONS.map(String), Object.fromEntries(
    ROTATIONS.map((r) => [String(r), `${r}°`])), (v) => set({ rotation: Number(v) }));
  const panels = segmented('panel', PANELS, PANEL_NAMES, (v) => set({ panel: v }));
  const filters = segmented('filter', FILTERS, FILTER_NAMES, (v) => set({ filter: v }));

  const gapValue = h('output', { class: 'lg-value', 'aria-live': 'polite' });
  const gap = h('input', { class: 'lg-range', type: 'range', min: '0', max: '96', step: '2',
    'aria-label': 'Gap between the screens' });
  gap.addEventListener('input', () => set({ gap: Number(gap.value) }));
  const gapRow = h('div', { class: 'lg-gap' }, gap, gapValue);

  const swap = toggle('Swap screens', (v) => set({ swap: v }));
  const integer = toggle('Whole pixels', (v) => set({ integer: v }));
  const worldSwitch = toggle(
    'Show friends on the map',
    (v) => onSharedWorld?.(v),
    { id: 'world-toggle' },
  );

  const summary = h('p', { class: 'lg-summary' });
  const menu = h('div', { class: 'lg-menu', id: 'layout-menu', hidden: '', role: 'dialog',
    'aria-label': 'Screen layout' },
  h('header', { class: 'lg-head' },
    h('h3', { text: 'Screens' }),
    h('button', { type: 'button', class: 'button ghost small lg-close', text: 'Close',
      onclick: () => close() })),
  group('Layout', layoutSelect),
  group('Sizing', sizes),
  h('div', { class: 'lg-pair' },
    group('Gap', gapRow),
    h('div', { class: 'lg-side' }, swap.label, integer.label)),
  group('Filtering', filters),
  group('Rotation', rotation),
  group('Binder', panels),
  group('Shared world', worldSwitch.label),
  summary,
  h('footer', { class: 'lg-foot' },
    h('button', { type: 'button', class: 'button ghost small', text: 'Reset',
      onclick: () => set({ ...DEFAULTS }) }),
    h('p', { class: 'lg-keys',
      text: 'F2 menu · F3 layout · F4 swap · F1/Tab binder · Esc close' })));
  mount.append(menu);

  function set(patch) {
    current = normalize({ ...current, ...patch });
    paint();
    onChange?.(current);
  }

  function paint() {
    layoutSelect.value = current.layout;
    for (const input of sizes.querySelectorAll('input')) input.checked = input.value === current.sizing;
    for (const input of rotation.querySelectorAll('input')) {
      input.checked = Number(input.value) === current.rotation;
    }
    for (const input of panels.querySelectorAll('input')) input.checked = input.value === current.panel;
    for (const input of filters.querySelectorAll('input')) input.checked = input.value === current.filter;
    swap.input.checked = current.swap;
    integer.input.checked = current.integer;
    gap.value = String(current.gap);
    gapValue.textContent = `${current.gap} px`;
    summary.textContent = describe(current);
    paintWorld();
  }

  function paintWorld() {
    const available = Boolean(world && world.available);
    worldSwitch.input.disabled = !available;
    worldSwitch.input.checked = Boolean(world && world.on);
  }

  function place() {
    if (menu.hidden) return;
    const width = menu.offsetWidth;
    const height = menu.offsetHeight;
    const box = opener?.getBoundingClientRect?.();
    const visible = Boolean(box && (box.width > 0 || box.height > 0));
    // With the binder hidden its header button has no box: the menu takes the window's corner.
    let left = visible ? box.right - width : innerWidth - width - 8;
    let top = visible ? box.bottom + 6 : 10;
    if (visible && document.documentElement.dataset.panel === 'left') left = box.left;
    left = Math.min(Math.max(8, left), Math.max(8, innerWidth - width - 8));
    if (top + height > innerHeight - 8) top = Math.max(8, innerHeight - height - 8);
    menu.style.left = `${Math.round(left)}px`;
    menu.style.top = `${Math.round(top)}px`;
  }

  function open(near) {
    opener = near || opener;
    menu.hidden = false;
    paint();
    place();
    onOpenChange?.(true);
    layoutSelect.focus();
  }

  function close() {
    if (menu.hidden) return;
    menu.hidden = true;
    opener?.focus?.();
    onOpenChange?.(false);
  }

  function toggleMenu(near) {
    if (menu.hidden) open(near);
    else close();
  }

  const onDocumentDown = (event) => {
    if (menu.hidden) return;
    if (menu.contains(event.target)) return;
    if (opener?.contains?.(event.target)) return;
    close();
  };
  const onKey = (event) => {
    if (event.key === 'Escape' && !menu.hidden) {
      event.preventDefault();
      close();
    }
  };
  addEventListener('pointerdown', onDocumentDown, true);
  addEventListener('keydown', onKey);

  return {
    setOptions(next) {
      current = normalize(next);
      paint();
    },
    /** The last `world` message: `on` fills the checkbox, `available` enables it. */
    setWorld(next) {
      world = next ?? null;
      paintWorld();
    },
    open,
    close,
    toggle: toggleMenu,
    isOpen: () => !menu.hidden,
    isOpenAt: (node) => !menu.hidden && opener === node,
    paint,
    place,
    element: menu,
  };
}
