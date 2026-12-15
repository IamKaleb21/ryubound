// The panel's rules, tested without a window: `node --test` in rust/ryu-desktop/frontend.
// Every case is one message the backend sends, and what the panel must draw for it.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  commandError,
  initial,
  apply,
  cards,
  binder,
  badgesText,
  monOf,
  statusChips,
  worldChip,
  worldTag,
  DASH,
} from '../js/messages.js';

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

// ---- contract v2: the binder ----------------------------------------------------------------
// The fields above are the ones the backend has always sent. v2 adds gender, shiny, status, types,
// ability, nature, moves, the level cap and the fight. Everything here is optional: a message
// without it must read as unknown, never as a guess.

const luke = {
  key: 'k1',
  species: 1,
  name: 'BULBASAUR',
  nickname: 'Luke',
  level: 11,
  hp: 33,
  maxHp: 33,
  item: null,
  isEgg: false,
  dead: false,
  gender: 'M',
  shiny: false,
  status: null,
  types: ['Grass', 'Poison'],
  ability: 'Overgrow',
  nature: 'Modest',
  moves: [
    { name: 'Tackle', type: 'Normal', power: 40, category: 'physical' },
    { name: 'Growl', type: 'Normal', power: null, category: 'status' },
    { name: 'Vine Whip', type: 'Grass', power: 45, category: 'physical' },
    { name: 'Leech Seed', type: 'Grass', power: null, category: 'status' },
  ],
};

const webito = {
  key: 'k2', species: 824, name: 'BLIPBUG', nickname: 'webito', level: 7,
  hp: 22, maxHp: 22, types: ['Bug'], moves: [],
};

const paloma = {
  key: 'k3', species: 661, name: 'FLETCHLING', nickname: 'paloma', level: 7,
  hp: 23, maxHp: 23, gender: 'F', types: ['Normal', 'Flying'], moves: [],
};

const fletchling = {
  species: 661, name: 'FLETCHLING', level: 2, gender: 'M', shiny: false,
  hp: 13, maxHp: 13, status: null, types: ['Normal', 'Flying'],
  moves: [{ name: 'Tackle', type: 'Normal', power: 40, category: 'physical' }],
};

const wildBattle = {
  type: 'me',
  party: [luke, webito, paloma],
  zone: 443,
  place: 'Ruta 19',
  badges: 0,
  battle: true,
  cap: { boss: 'Cheren', level: 13 },
  fight: { kind: 'wild', active: [1], foes: [fletchling], catch: 39 },
};

const read = (message) => binder(apply(initial('imkaleb21'), message));

test('the binder reads the trainer card, the cap and the party', () => {
  const b = read({ ...wildBattle, battle: false, fight: null });
  assert.equal(b.you.name, 'imkaleb21');
  assert.equal(b.you.place, 'Ruta 19');
  assert.equal(b.you.badges.count, 0);
  assert.equal(b.you.badges.total, 8);
  assert.equal(b.you.cap.boss, 'Cheren');
  assert.equal(b.you.cap.level, 13);
  assert.equal(b.you.cap.known, true);
  assert.equal(b.party.length, 3);
  assert.equal(b.caught, 3);
  assert.equal(b.fight, null);
  assert.equal(b.battle, false);
  assert.equal(b.roomName, null);
});

test('a v2 party mon keeps every field the panel draws', () => {
  const [mon] = read({ ...wildBattle, fight: null }).party;
  assert.equal(mon.nickname, 'Luke');
  assert.equal(mon.species, 'Bulbasaur', 'an ALL-CAPS species name is tidied for display');
  assert.equal(mon.dex, 1, 'the number the sprite is fetched by');
  assert.equal(mon.gender, 'M');
  assert.equal(mon.genderMark, '\u2642');
  assert.equal(mon.shiny, false);
  assert.equal(mon.status, null);
  assert.deepEqual(mon.types, ['Grass', 'Poison']);
  assert.equal(mon.ability, 'Overgrow');
  assert.equal(mon.nature, 'Modest');
  assert.deepEqual(mon.moves.map((m) => m.name), ['Tackle', 'Growl', 'Vine Whip', 'Leech Seed']);
  assert.equal(mon.moves[1].status, true);
  assert.equal(mon.egg, false);
});

test('a message without the v2 fields reads as unknown, never as a guess', () => {
  const b = read({
    type: 'me',
    party: [{ key: 1, name: 'Zoroark', level: 42, hp: 10, maxHp: 20 }],
    zone: 14,
  });
  const [mon] = b.party;
  assert.equal(mon.dex, null, 'no species number, so no sprite to fetch');
  assert.equal(mon.gender, null);
  assert.equal(mon.genderMark, null);
  assert.equal(mon.shiny, false);
  assert.equal(mon.status, null);
  assert.deepEqual(mon.types, []);
  assert.equal(mon.ability, null);
  assert.equal(mon.nature, null);
  assert.deepEqual(mon.moves, []);
  assert.equal(b.you.cap.known, false);
  assert.equal(b.you.cap.boss, null);
  assert.equal(b.you.cap.level, null);
  assert.equal(b.you.badges.count, null);
});

test('the wild spread reads the foe and the active mon', () => {
  const { fight } = read(wildBattle);
  assert.equal(fight.kind, 'wild');
  assert.equal(fight.label, 'Wild encounter');
  assert.equal(fight.catch, 39);
  assert.equal(fight.foes.length, 1);
  assert.equal(fight.foe.name, 'Fletchling');
  assert.equal(fight.foe.dex, 661);
  assert.equal(fight.foe.level, 2);
  assert.equal(fight.foe.genderMark, '\u2642');
  assert.deepEqual(fight.foe.types, ['Normal', 'Flying']);
  assert.equal(fight.foe.hp, 13);
  assert.equal(fight.foe.maxHp, 13);
  assert.equal(fight.foe.percent, 100);
  assert.equal(fight.foe.hpLevel, 'full');
  assert.equal(fight.mine.nickname, 'Luke');
  assert.equal(fight.activeSlot, 0, 'active [1] is the first party slot');
});

test('a move card says what it does to the foe\'s typing', () => {
  const { moves } = read(wildBattle).fight;
  const by = Object.fromEntries(moves.map((m) => [m.name, m]));
  assert.deepEqual(by.Tackle.vs, [{ text: '\u00d71', cls: 'n1', foe: 'Fletchling' }]);
  assert.equal(by.Tackle.powerLabel, '40 power');
  assert.equal(by.Tackle.type, 'Normal');
  assert.deepEqual(by['Vine Whip'].vs, [{ text: '\u00d7\u00bd', cls: 'half', foe: 'Fletchling' }]);
  assert.equal(by['Vine Whip'].powerLabel, '45 power');
  assert.equal(by.Growl.status, true);
  assert.deepEqual(by.Growl.vs, [{ text: '\u2014', cls: 'na', foe: null }]);
  assert.equal(by.Growl.powerLabel, 'no damage');
  assert.equal(by['Leech Seed'].status, true);
});

test('a damaging move of a type the chart does not know shows a question mark', () => {
  const { moves } = read({
    ...wildBattle,
    party: [{ ...luke, moves: [{ name: 'Cosmic Ray', type: 'Cosmic', power: 80, category: 'special' }] }],
    fight: { ...wildBattle.fight, active: ['k1'] },
  }).fight;
  assert.equal(moves[0].type, 'Cosmic', 'the type is shown as sent');
  assert.deepEqual(moves[0].vs, [{ text: '?', cls: 'na', foe: 'Fletchling' }]);
  assert.equal(moves[0].powerLabel, '80 power');
});

test('doubles: one effectiveness per foe', () => {
  const { moves } = read({
    ...wildBattle,
    fight: {
      ...wildBattle.fight,
      foes: [fletchling, { ...fletchling, species: 519, name: 'PIDOVE', types: ['Normal', 'Flying'] }],
    },
  }).fight;
  assert.deepEqual(moves[2].vs, [
    { text: '\u00d7\u00bd', cls: 'half', foe: 'Fletchling' },
    { text: '\u00d7\u00bd', cls: 'half', foe: 'Pidove' },
  ]);
});

test('the active slot is found by key when the message names it that way', () => {
  const { fight } = read({ ...wildBattle, fight: { ...wildBattle.fight, active: ['k2'] } });
  assert.equal(fight.activeSlot, 1);
  assert.equal(fight.mine.nickname, 'webito');
});

test('an active slot that matches nothing leaves the you-card empty, not invented', () => {
  const { fight } = read({ ...wildBattle, fight: { ...wildBattle.fight, active: [7] } });
  assert.equal(fight.mine, null);
  assert.deepEqual(fight.moves, []);
  assert.deepEqual(fight.switchRow.map((mon) => mon.out), [false, false, false]);
});

test('a trainer fight has no catch odds and says so', () => {
  const { fight } = read({
    ...wildBattle,
    fight: { kind: 'trainer', active: [1], foes: [{ ...fletchling, level: 9 }], catch: null },
  });
  assert.equal(fight.label, 'Trainer battle');
  assert.equal(fight.catch, null);
});

test('a fight with no kind is still a fight, labelled plainly', () => {
  const { fight } = read({ ...wildBattle, fight: { foes: [fletchling], active: [], catch: null } });
  assert.equal(fight.kind, null);
  assert.equal(fight.label, 'Battle');
});

test('the battle flag alone is a battle with nothing read yet', () => {
  const b = read({ ...wildBattle, battle: true, fight: null });
  assert.equal(b.battle, true);
  assert.equal(b.fight, null);
});

test('the switch row marks who is out, and keeps the dead ones', () => {
  const { fight } = read({
    ...wildBattle,
    party: [luke, { ...webito, hp: 0, dead: true }, paloma],
  });
  assert.equal(fight.switchRow.length, 3);
  assert.deepEqual(fight.switchRow.map((mon) => mon.out), [true, false, false]);
  assert.equal(fight.switchRow[1].dead, true);
  assert.equal(fight.switchRow[1].hpLevel, 'low');
});

test('badges fill the eight slots, and a count past eight stops at eight', () => {
  assert.equal(read({ type: 'me', party: [], badges: 3 }).you.badges.count, 3);
  assert.equal(read({ type: 'me', party: [], badges: 12 }).you.badges.count, 8);
  assert.equal(read({ type: 'me', party: [], badges: ['Boulder', 'Cascade'] }).you.badges.count, 2);
  assert.equal(read({ type: 'me', party: [], badges: null }).you.badges.count, null);
});

test('the room lists friends with their lead, place, badges and party', () => {
  let state = apply(initial('imkaleb21'), {
    type: 'snapshot',
    room: 'boundless',
    players: {
      nando: {
        party: [
          { key: 1, species: 498, name: 'TEPIG', level: 12, hp: 36, maxHp: 40, types: ['Fire'] },
          { key: 2, species: 504, name: 'PATRAT', level: 5, hp: 0, maxHp: 22, dead: true },
        ],
        place: 'Pueblo Ocre',
        badges: 1,
      },
      willow: {
        party: [
          { key: 1, species: 495, name: 'SNIVY', level: 14, hp: 41, maxHp: 58, status: 'PSN' },
        ],
        place: 'Ciudad Virbank',
        badges: 1,
      },
    },
  });
  state = apply(state, { type: 'presence', room: 'boundless', online: ['imkaleb21', 'nando'] });
  const b = binder(state);
  assert.equal(b.roomName, 'boundless');
  assert.deepEqual(b.friends.map((f) => f.name), ['nando', 'willow']);
  assert.deepEqual(b.friends.map((f) => f.online), [true, false]);
  assert.equal(b.friends[0].place, 'Pueblo Ocre');
  assert.equal(b.friends[0].lead.species, 'Tepig');
  assert.equal(b.friends[0].lead.dex, 498);
  assert.equal(b.friends[0].badges.count, 1);
  assert.equal(b.friends[0].party[1].dead, true);
  assert.equal(b.friends[1].party[0].status, 'PSN');
  assert.deepEqual(b.online, { count: 2, total: 3 });
});

// ---- shared world ----------------------------------------------------------------------------

test('a world message carries on, availability and the friends on the map', () => {
  const state = apply(initial('Kesha'), {
    type: 'world', on: true, available: true, shown: ['nando'],
  });
  assert.deepEqual(state.world, { on: true, available: true, shown: ['nando'] });
  const off = apply(state, { type: 'world', on: false, available: true, shown: [] });
  assert.deepEqual(off.world, { on: false, available: true, shown: [] });
});

test('before any world message the shared world status is unknown and hidden', () => {
  const state = initial('Kesha');
  assert.equal(state.world, null);
  assert.equal(worldChip(null), null);
  assert.equal(statusChips(state).some((chip) => chip.key === 'world'), false);
  assert.equal(binder(state).friends.every((friend) => friend.onMap === false), true);
});

test('the shared world chip says on, off or unavailable with its tooltip', () => {
  assert.deepEqual(
    worldChip({ on: true, available: true, shown: [] }),
    { key: 'world', label: 'Shared world' },
  );
  assert.deepEqual(
    worldChip({ on: false, available: true, shown: [] }),
    { key: 'world', label: 'Shared world off' },
  );
  assert.deepEqual(
    worldChip({ on: false, available: false, shown: [] }),
    {
      key: 'world',
      label: 'Shared world unavailable',
      title: 'This ROM could not be patched; friends are not shown on the map',
    },
  );
  const state = apply(initial('Kesha'), {
    type: 'world', on: true, available: true, shown: [],
  });
  assert.deepEqual(statusChips(state).map((chip) => chip.label), ['Shared world']);
});

test('a friend on the map is tagged only when shown and online', () => {
  let state = apply(initial('imkaleb21'), {
    type: 'snapshot',
    room: 'boundless',
    players: { nando: { party: [] }, willow: { party: [] } },
  });
  state = apply(state, {
    type: 'presence', room: 'boundless', online: ['imkaleb21', 'nando'],
  });
  state = apply(state, {
    type: 'world', on: true, available: true, shown: ['nando', 'willow'],
  });
  const by = Object.fromEntries(binder(state).friends.map((friend) => [friend.name, friend]));
  assert.equal(by.nando.onMap, true);
  assert.equal(by.willow.onMap, false, 'an offline friend is not tagged');
  assert.equal(worldTag(state.world, 'nando'), true);
  const off = apply(state, {
    type: 'world', on: false, available: true, shown: ['nando'],
  });
  assert.equal(worldTag(off.world, 'nando'), false, 'a stale shown name is not tagged while off');
});

test('a refused shared world command is shown with its own label', () => {
  const state = commandError(initial('Kesha'), 'set_shared_world', 'no session', 'Shared world');
  assert.equal(state.error, 'Shared world: no session');
  const trade = commandError(initial('Kesha'), 'trade_offer', 'nope');
  assert.equal(trade.error, 'Trade: nope');
});

test('friend party rows keep hit points visible, dead or not', () => {
  const state = apply(initial('imkaleb21'), {
    type: 'snapshot',
    room: 'boundless',
    players: { nando: { party: [{ key: 1, name: 'Tepig', hp: 36, maxHp: 40, level: 12 }] } },
  });
  const [friend] = binder(state).friends;
  assert.equal(friend.party[0].percent, 90);
  assert.equal(friend.party[0].hpLevel, 'full');
});
