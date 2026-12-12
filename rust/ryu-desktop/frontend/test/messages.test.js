// The panel's rules, tested without a window: `node --test` in rust/ryu-desktop/frontend.
// Every case is one message the backend sends, and what the panel must draw for it.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import { initial, apply, cards, badgesText, monOf, statusChips, DASH } from '../js/messages.js';

const mon = (extra = {}) => ({
  key: 1,
  name: 'Zoroark',
  nickname: 'Kage',
  level: 42,
  hp: 118,
  maxHp: 130,
  item: null,
  ...extra,
});

test('a room with nothing in it draws the player alone', () => {
  const state = initial('Kesha');
  const list = cards(state);
  assert.equal(list.length, 1);
  assert.equal(list[0].name, 'Kesha');
  assert.equal(list[0].you, true);
  assert.deepEqual(list[0].party, []);
});

test('the me message fills the player card', () => {
  const state = apply(initial('Kesha'), {
    type: 'me',
    party: [mon()],
    zone: 14,
    place: 'Pueblo Ocre',
    badges: 3,
    battle: false,
  });
  const [you] = cards(state);
  assert.equal(you.place, 'Pueblo Ocre');
  assert.equal(you.badges, '3');
  assert.equal(you.battle, false);
  assert.equal(you.party.length, 1);
  assert.equal(you.party[0].nickname, 'Kage');
  assert.equal(you.party[0].species, 'Zoroark');
  assert.equal(you.party[0].level, 42);
});

test('a zone without a place name is still shown', () => {
  const state = apply(initial('Kesha'), { type: 'me', party: [], zone: 7, place: null });
  assert.equal(cards(state)[0].place, 'Route 7');
});

test('everybody in the room follows the player, by name', () => {
  const state = initial('Kesha');
  let next = apply(state, {
    type: 'snapshot',
    room: 'boundless',
    players: {
      Willow: { party: [], place: 'Bosque Azul' },
      Kesha: { party: [] },
      Nando: { party: [] },
    },
  });
  assertEquals(next.room, 'boundless');
  assert.deepEqual(
    cards(next).map((card) => card.name),
    ['Kesha', 'Nando', 'Willow'],
  );
});

test('a player the snapshot drops disappears', () => {
  let state = apply(initial('Kesha'), {
    type: 'snapshot',
    room: 'boundless',
    players: { Willow: { party: [] }, Nando: { party: [] } },
  });
  assert.equal(cards(state).length, 3);
  state = apply(state, { type: 'snapshot', room: 'boundless', players: { Willow: { party: [] } } });
  assert.deepEqual(
    cards(state).map((card) => card.name),
    ['Kesha', 'Willow'],
  );
});

test('presence says who is online, including someone with no state yet', () => {
  let state = apply(initial('Kesha'), {
    type: 'snapshot',
    room: 'boundless',
    players: { Willow: { party: [] } },
  });
  state = apply(state, { type: 'presence', room: 'boundless', online: ['Kesha', 'Aria'] });
  const list = cards(state);
  assert.deepEqual(
    list.map((card) => [card.name, card.online]),
    [
      ['Kesha', true],
      ['Aria', true],
      ['Willow', false],
    ],
  );
});

test('the player is online until the relay says otherwise', () => {
  assert.equal(cards(initial('Kesha'))[0].online, true);
  const away = apply(initial('Kesha'), { type: 'presence', room: 'boundless', online: ['Willow'] });
  assert.equal(cards(away)[0].online, false);
});

test('hit points become a fraction and one of three levels', () => {
  assert.equal(monOf(mon(), 0).hpLevel, 'full');
  assert.equal(monOf(mon({ hp: 65, maxHp: 130 }), 0).hpLevel, 'mid');
  assert.equal(monOf(mon({ hp: 26, maxHp: 130 }), 0).hpLevel, 'low');
  assert.equal(monOf(mon({ hp: 0, maxHp: 130 }), 0).hpLevel, 'low');
  assert.equal(monOf(mon({ hp: 65, maxHp: 130 }), 0).percent, 50);
  assert.equal(monOf(mon({ hp: null, maxHp: 130 }), 0).percent, null, 'no reading, no bar');
  assert.equal(monOf(mon({ hp: 10, maxHp: 0 }), 0).hpLevel, null, 'a zero maximum has no fraction');
});

test('a fainted Pokémon keeps its row and its dagger', () => {
  const row = monOf(mon({ hp: 0, dead: true }), 3);
  assert.equal(row.dead, true);
  assert.equal(row.slot, '\u2020');
  assert.equal(row.level, 42);
});

test('an egg is drawn as an egg, not as a level', () => {
  const row = monOf({ key: 6, name: 'Eevee', level: 1, hp: 12, maxHp: 12, isEgg: true }, 5);
  assert.equal(row.egg, true);
});

test('badges are a count, names, or nothing', () => {
  assert.equal(badgesText(3), '3');
  assert.equal(badgesText(['Boulder', 'Cascade']), 'Boulder, Cascade');
  assert.equal(badgesText([{ name: 'Volcano' }]), 'Volcano');
  assert.equal(badgesText([]), DASH);
  assert.equal(badgesText(null), DASH);
});

test('the status message drives the chips', () => {
  let state = initial('Kesha');
  assert.deepEqual(statusChips(state), []);
  state = apply(state, { type: 'status', paused: true, speed: 3, pad: 'DualSense' });
  assert.deepEqual(
    statusChips(state).map((chip) => chip.label),
    ['Paused', '\u00d73', 'DualSense'],
  );
  state = apply(state, { type: 'status', paused: false, speed: 1, pad: null });
  assert.deepEqual(statusChips(state), []);
});

test('a status message is the whole status, not a patch', () => {
  // The backend sends `status` when the status changes and always carries all three fields, so a
  // field that is absent means "nothing": a pad that was unplugged does not linger.
  let state = apply(initial('Kesha'), { type: 'status', paused: true, speed: 2, pad: 'Pad' });
  state = apply(state, { type: 'status', paused: false, speed: 1, pad: null });
  assert.deepEqual([state.paused, state.speed, state.pad], [false, 1, null]);
});

test('an unknown or broken message changes nothing', () => {
  const state = apply(initial('Kesha'), { type: 'me', party: [mon()] });
  assert.equal(apply(state, { type: 'nonsense' }), state);
  assert.equal(apply(state, null), state);
  assert.equal(apply(state, 'me'), state);
  assert.deepEqual(apply(state, { type: 'snapshot', players: 'nope' }).players, {});
});

test('an error from the relay is kept for the panel to show', () => {
  const state = apply(initial('Kesha'), { type: 'error', message: 'room is full' });
  assert.equal(state.error, 'room is full');
});

function assertEquals(actual, expected) {
  assert.deepEqual(actual, expected);
}
