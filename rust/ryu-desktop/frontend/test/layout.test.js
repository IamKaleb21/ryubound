// The screen layout's rules, tested without a window: `node --test` in rust/ryu-desktop/frontend.
//
// The module is pure math: a stage size and the options go in, the two screen rects come out, and a
// pointer in the stage comes back as a point on the DS bottom screen (or null). Every test below
// asserts the observable arrangement, never an internal field.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  DEFAULTS,
  FILTERS,
  GAP_MAX,
  LAYOUTS,
  PANELS,
  ROTATIONS,
  SIZINGS,
  STORAGE_KEY,
  compute,
  fromQuery,
  hitTest,
  load,
  mapSource,
  normalize,
  save,
} from '../js/layout.js';

const STAGE = { w: 1024, h: 768 };

/** A storage stand-in: the same two calls localStorage answers. */
function fakeStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => map.set(key, String(value)),
  };
}

const opts = (patch = {}) => normalize({ ...DEFAULTS, ...patch });
const area = (r) => r.w * r.h;
const inside = (r, stage) => r.x >= 0 && r.y >= 0 &&
  r.x + r.w <= stage.w && r.y + r.h <= stage.h;
const ratio = (r) => r.w / r.h;

function assertFourThree(rect, label, rotated = false) {
  const expected = rotated ? 3 / 4 : 4 / 3;
  assert.ok(Math.abs(ratio(rect) - expected) < 0.02,
    `${label}: ${rect.w}x${rect.h} is not 4:3 (${ratio(rect).toFixed(3)})`);
}

test('the defaults are today\'s look: vertical, even, integer, panel right', () => {
  const o = normalize();
  assert.deepEqual(o, DEFAULTS);
  assert.equal(o.layout, 'vertical');
  assert.equal(o.sizing, 'even');
  assert.equal(o.integer, true);
  assert.equal(o.panel, 'right');
  assert.equal(o.gap, 0);
  assert.equal(o.rotation, 0);
  assert.equal(o.swap, false);
  assert.equal(o.filter, 'nearest');
  assert.equal(STORAGE_KEY, 'ryu.layout.v1');
});

test('vertical stacks the top over the bottom, whole multiples, centred', () => {
  const out = compute(STAGE, opts());
  const { top, bottom } = out.screens;
  assert.deepEqual([top.x, top.y, top.w, top.h], [256, 0, 512, 384]);
  assert.deepEqual([bottom.x, bottom.y, bottom.w, bottom.h], [256, 384, 512, 384]);
  assert.equal(top.which, 'top');
  assert.equal(bottom.which, 'bottom');
  assert.equal(out.rotation, 0);
  assert.equal(top.orientation, 0);
  assert.ok(inside(top, STAGE) && inside(bottom, STAGE));
  assert.equal(top.y + top.h, bottom.y, 'the two screens touch at the default gap');
});

test('horizontal puts the two screens side by side, each centred in its column', () => {
  const { top, bottom } = compute(STAGE, opts({ layout: 'horizontal' })).screens;
  assert.deepEqual([top.x, top.y, top.w, top.h], [0, 192, 512, 384]);
  assert.deepEqual([bottom.x, bottom.y, bottom.w, bottom.h], [512, 192, 512, 384]);
  assert.equal(top.x + top.w, bottom.x);
  assert.equal(top.y, bottom.y);
});

test('swapping moves the screens, it does not resize them', () => {
  const plain = compute(STAGE, opts()).screens;
  const swapped = compute(STAGE, opts({ swap: true })).screens;
  assert.deepEqual([swapped.top.w, swapped.top.h], [plain.top.w, plain.top.h]);
  assert.equal(swapped.top.y, 384, 'the top screen sits where the bottom screen was');
  assert.equal(swapped.bottom.y, 0);
  assert.equal(swapped.top.which, 'top');
  assert.equal(swapped.bottom.which, 'bottom');
});

test('the gap is 0–96 and it is the distance between the screens', () => {
  assert.equal(normalize({ gap: 200 }).gap, GAP_MAX);
  assert.equal(normalize({ gap: -12 }).gap, 0);
  assert.equal(normalize({ gap: 'nope' }).gap, DEFAULTS.gap);
  const stage = { w: 1030, h: 768 };
  const { top, bottom } = compute(stage, opts({ layout: 'horizontal', gap: 24, integer: false })).screens;
  assert.ok(Math.abs(bottom.x - (top.x + top.w) - 24) <= 1, 'a 24px gap');
  const loose = compute(STAGE, opts({ gap: 96, integer: false })).screens;
  assert.ok(Math.abs(loose.bottom.y - (loose.top.y + loose.top.h) - 96) <= 1, 'a 96px gap');
});

test('even sizing keeps the two screens the same size', () => {
  for (const layout of ['vertical', 'horizontal']) {
    const { top, bottom } = compute(STAGE, opts({ layout })).screens;
    assert.deepEqual([top.w, top.h], [bottom.w, bottom.h], layout);
  }
});

test('emphasis gives the named screen the larger cell in every layout', () => {
  const top = compute(STAGE, opts({ sizing: 'top' })).screens;
  assert.ok(area(top.top) > area(top.bottom), 'emphasize top');
  const bottom = compute(STAGE, opts({ sizing: 'bottom' })).screens;
  assert.ok(area(bottom.bottom) > area(bottom.top), 'emphasize bottom');
  // Swap moves the emphasized screen (the top) into the bottom slot, and the emphasis follows it.
  const swapped = compute(STAGE, opts({ sizing: 'top', swap: true })).screens;
  assert.ok(area(swapped.top) > area(swapped.bottom));
  assert.ok(swapped.top.y > swapped.bottom.y, 'the top screen is now the lower one');
});

test('integer scaling is a whole multiple of 256x192 and stays inside the stage', () => {
  for (const layout of LAYOUTS) {
    for (const [w, h] of [[1024, 768], [1600, 900], [1280, 800]]) {
      const out = compute({ w, h }, opts({ layout, gap: 12 }));
      for (const rect of Object.values(out.screens).filter(Boolean)) {
        assert.ok(inside(rect, { w, h }), `${layout} ${w}x${h}: ${JSON.stringify(rect)}`);
        const nativeW = rect.orientation % 180 === 0 ? 256 : 192;
        assert.equal(rect.w % nativeW, 0,
          `${layout} ${w}x${h}: ${rect.w} is not a whole multiple of ${nativeW}`);
        assertFourThree(rect, layout, rect.orientation % 180 !== 0);
      }
    }
  }
});

test('with integer scaling off the pair fills the stage along its axis', () => {
  const stage = { w: 1000, h: 700 };
  const { top, bottom } = compute(stage, opts({ integer: false })).screens;
  assert.equal(Math.round(top.y), 0);
  assert.equal(Math.round(bottom.y + bottom.h), 700);
  assert.equal(Math.round(top.x), Math.round(bottom.x));
  assertFourThree(top, 'filled top');
  const side = compute(stage, opts({ layout: 'horizontal', integer: false })).screens;
  assert.equal(Math.round(side.top.x), 0);
  assert.equal(Math.round(side.bottom.x + side.bottom.w), 1000);
});

test('hybrid is one large screen with the small one beside it, bottom aligned', () => {
  const { top, bottom } = compute(STAGE, opts({ layout: 'hybrid', gap: 12 })).screens;
  assert.ok(area(top) > area(bottom), 'the main screen is the larger one');
  assert.ok(top.x + top.w <= bottom.x, 'the small screen is beside the large one');
  assert.equal(bottom.x - (top.x + top.w), 12, 'the gap is kept');
  assert.equal(bottom.y + bottom.h, top.y + top.h, 'their bottoms line up');
  assertFourThree(top, 'hybrid main');
  assertFourThree(bottom, 'hybrid small');
  assert.ok(inside(top, STAGE) && inside(bottom, STAGE));
});

test('hybrid hands the large slot to the emphasized screen, and swap flips it', () => {
  const plain = compute(STAGE, opts({ layout: 'hybrid' })).screens;
  assert.ok(plain.top.x < plain.bottom.x, 'the top screen takes the large slot on the left');
  const swapped = compute(STAGE, opts({ layout: 'hybrid', swap: true })).screens;
  assert.ok(swapped.bottom.x < swapped.top.x, 'swap puts the bottom screen in the large slot');
  const emphasized = compute(STAGE, opts({ layout: 'hybrid', sizing: 'bottom' })).screens;
  assert.ok(emphasized.bottom.x < emphasized.top.x, 'the emphasis picks the large slot');
  const both = compute(STAGE, opts({ layout: 'hybrid', sizing: 'bottom', swap: true })).screens;
  assert.ok(both.top.x < both.bottom.x);
});

test('single shows one screen and the other is absent', () => {
  const topOnly = compute(STAGE, opts({ layout: 'single-top' })).screens;
  assert.equal(topOnly.top.which, 'top');
  assert.equal(topOnly.bottom, null);
  assert.deepEqual([topOnly.top.x, topOnly.top.y, topOnly.top.w, topOnly.top.h], [0, 0, 1024, 768]);
  const bottomOnly = compute(STAGE, opts({ layout: 'single-bottom' })).screens;
  assert.equal(bottomOnly.bottom.which, 'bottom');
  assert.equal(bottomOnly.top, null);
});

test('rotation 0/90/180/270 turns the whole arrangement by a quarter turn', () => {
  const plain = compute(STAGE, opts()).screens;
  const quarter = compute(STAGE, opts({ rotation: 90 })).screens;
  assert.equal(compute(STAGE, opts({ rotation: 90 })).rotation, 90);
  for (const rect of [quarter.top, quarter.bottom]) {
    assert.equal(rect.orientation, 90);
    assert.ok(rect.h > rect.w, 'a 4:3 screen turned a quarter is tall');
    assertFourThree(rect, 'rotated', true);
  }
  assert.ok(quarter.bottom.x < quarter.top.x, 'a clockwise quarter turn sends the top screen right');
  const half = compute(STAGE, opts({ rotation: 180 })).screens;
  assert.equal(half.top.orientation, 180);
  assert.deepEqual([half.top.w, half.top.h], [plain.top.w, plain.top.h]);
  assert.equal(half.top.y, plain.bottom.y);
  const three = compute(STAGE, opts({ rotation: 270 })).screens;
  assert.equal(three.top.orientation, 270);
  assert.ok(three.top.x < three.bottom.x, 'three quarters sends the top screen left');
  assert.equal(normalize({ rotation: 45 }).rotation, 0);
  assert.deepEqual(ROTATIONS, [0, 90, 180, 270]);
});

test('a 90° turn of the vertical pair reads as a horizontal pair', () => {
  const turned = compute({ w: 768, h: 1024 }, opts({ rotation: 90 })).screens;
  assert.ok(Math.abs(turned.top.w - turned.bottom.w) <= 1);
  const plain = compute({ w: 1024, h: 768 }, opts({ layout: 'horizontal' })).screens;
  assert.ok(Math.abs(turned.top.w - plain.top.h) <= 1, 'the turned screen is as tall as the plain one');
  for (const rect of [turned.top, turned.bottom]) {
    assert.ok(inside(rect, { w: 768, h: 1024 }));
  }
});

test('the screens never overlap and never leave the stage', () => {
  const stages = [{ w: 1024, h: 768 }, { w: 1280, h: 800 }, { w: 1920, h: 1080 },
    { w: 640, h: 480 }, { w: 120, h: 80 }];
  for (const layout of LAYOUTS) {
    for (const rotation of ROTATIONS) {
      for (const swap of [false, true]) {
        for (const stage of stages) {
          const out = compute(stage, opts({ layout, rotation, swap, gap: 12 }));
          const rects = Object.values(out.screens).filter(Boolean);
          for (const rect of rects) assert.ok(inside(rect, stage), `${layout}/${rotation}: inside`);
          if (rects.length === 2) {
            const [a, b] = rects;
            const overlapX = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x);
            const overlapY = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
            assert.ok(overlapX <= 0 || overlapY <= 0, `${layout}/${rotation}: no overlap`);
          }
        }
      }
    }
  }
});

test('the pointer lands on the DS bottom screen in the default layout', () => {
  const out = compute(STAGE, opts());
  assert.deepEqual(hitTest(out, 512, 576), { x: 128, y: 96 }, 'the middle of the bottom screen');
  assert.deepEqual(hitTest(out, 256, 384), { x: 0, y: 0 }, 'its top-left corner');
  assert.deepEqual(hitTest(out, 767, 767), { x: 255, y: 191 }, 'its bottom-right corner');
  assert.equal(hitTest(out, 512, 100), null, 'the top screen is not touch');
  assert.equal(hitTest(out, 0, 768), null, 'outside the stage is not touch');
});

test('source points round-trip through every layout, rotation and swap', () => {
  const samples = [[8, 8], [128, 96], [247, 183], [1, 190], [254, 1]];
  for (const layout of LAYOUTS) {
    for (const rotation of ROTATIONS) {
      for (const swap of [false, true]) {
        const stage = { w: 1180, h: 820 };
        const out = compute(stage, opts({ layout, rotation, swap, gap: 10 }));
        if (!out.screens.bottom) {
          assert.equal(hitTest(out, stage.w / 2, stage.h / 2), null, `${layout}: no bottom screen`);
          continue;
        }
        for (const [sx, sy] of samples) {
          const page = mapSource(out, 'bottom', sx, sy);
          const hit = hitTest(out, page.x, page.y);
          assert.ok(hit, `${layout}/${rotation}/${swap}: ${sx},${sy} mapped on screen`);
          assert.ok(Math.abs(hit.x - sx) <= 1 && Math.abs(hit.y - sy) <= 1,
            `${layout}/${rotation}/${swap}: ${sx},${sy} came back as ${hit.x},${hit.y}`);
        }
        // A point on the top screen is never a touch, and neither is the gap between them.
        const top = out.screens.top;
        if (top) {
          const middle = hitTest(out, top.x + top.w / 2, top.y + top.h / 2);
          assert.equal(middle, null, `${layout}/${rotation}/${swap}: the top screen is not touch`);
        }
        assert.equal(hitTest(out, -5, -5), null);
        assert.equal(hitTest(out, stage.w + 5, stage.h / 2), null);
      }
    }
  }
});

test('a zero stage has no screens and no touch', () => {
  const out = compute({ w: 0, h: 0 }, opts());
  assert.equal(out.screens.top, null);
  assert.equal(out.screens.bottom, null);
  assert.equal(hitTest(out, 0, 0), null);
});

test('the options a session remembers survive a reload, bad values do not', () => {
  const storage = fakeStorage();
  assert.deepEqual(load(storage), DEFAULTS, 'nothing saved yet');
  const chosen = opts({ layout: 'hybrid', gap: 40, rotation: 90, swap: true, panel: 'hidden',
    integer: false, filter: 'linear', sizing: 'bottom' });
  save(storage, chosen);
  assert.deepEqual(load(storage), chosen);
  assert.ok(storage.getItem(STORAGE_KEY).includes('hybrid'));
  storage.setItem(STORAGE_KEY, '{not json');
  assert.deepEqual(load(storage), DEFAULTS, 'garbage falls back');
  storage.setItem(STORAGE_KEY, JSON.stringify({ layout: 'nope', gap: 999, rotation: 12, panel: 'up' }));
  const repaired = load(storage);
  assert.equal(repaired.layout, DEFAULTS.layout);
  assert.equal(repaired.gap, GAP_MAX);
  assert.equal(repaired.rotation, 0);
  assert.equal(repaired.panel, DEFAULTS.panel);
});

test('the URL can open any layout, for the render checks', () => {
  const query = new URLSearchParams('layout=hybrid&rotation=90&swap=1&gap=40&panel=hidden&integer=0&filter=linear&sizing=bottom');
  const parsed = fromQuery(query);
  assert.equal(parsed.layout, 'hybrid');
  assert.equal(parsed.rotation, 90);
  assert.equal(parsed.swap, true);
  assert.equal(parsed.gap, 40);
  assert.equal(parsed.panel, 'hidden');
  assert.equal(parsed.integer, false);
  assert.equal(parsed.filter, 'linear');
  assert.equal(parsed.sizing, 'bottom');
  assert.deepEqual(fromQuery(new URLSearchParams('')), DEFAULTS);
});

test('the vocabularies the settings menu offers are closed sets', () => {
  assert.deepEqual(LAYOUTS, ['vertical', 'horizontal', 'hybrid', 'single-top', 'single-bottom']);
  assert.deepEqual(SIZINGS, ['even', 'top', 'bottom']);
  assert.deepEqual(FILTERS, ['nearest', 'linear']);
  assert.deepEqual(PANELS, ['right', 'left', 'hidden']);
});
