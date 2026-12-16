// The Binder's battles (step 3, L31): pure reducers over the backend's battle events and the
// copy each phase shows. No DOM, no Tauri.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  BATTLE_PHASES,
  LOST_HINT,
  applyBattle,
  battleActions,
  battleHint,
  battleText,
  canBattleAnswer,
  canBattleCancel,
  normalizeBattle,
} from '../js/battle.js';
import { initial, apply } from '../js/messages.js';

const view = (extra = {}) => ({
  id: 'b1',
  role: 'inviter',
  partner: 'ana',
  phase: 'waiting',
  ...extra,
});

test('a battle event is normalized and malformed ones are ignored', () => {
  const battle = normalizeBattle(view());
  assert.deepEqual(battle, {
    id: 'b1',
    role: 'inviter',
    partner: 'ana',
    phase: 'waiting',
    error: null,
    hint: null,
  });
  assert.equal(normalizeBattle(view({ error: 'x', hint: 'y' })).error, 'x');
  assert.equal(normalizeBattle(view({ hint: 'y' })).hint, 'y');
  for (const bad of [
    null,
    {},
    view({ id: '' }),
    view({ role: 'watcher' }),
    view({ phase: 'nope' }),
    [],
  ]) {
    assert.equal(normalizeBattle(bad), null, JSON.stringify(bad));
  }
  assert.deepEqual(BATTLE_PHASES, [
    'invited', 'waiting', 'battle', 'ended', 'declined', 'cancelled', 'failed',
  ]);
});

test('battle and battles messages keep only the current battle', () => {
  const current = normalizeBattle(view());
  const changed = applyBattle(current, {
    type: 'battle',
    battle: view({ phase: 'battle' }),
  });
  assert.equal(changed.phase, 'battle');
  assert.equal(changed.id, 'b1');

  assert.equal(applyBattle(current, { type: 'battle', battle: view({ id: '' }) }), current);
  assert.equal(applyBattle(current, { type: 'trade', trade: {} }), current);

  const snapshot = applyBattle(current, {
    type: 'battles',
    battles: [view({ id: 'b2', phase: 'invited', role: 'accepter' })],
  });
  assert.equal(snapshot.id, 'b2');
  assert.equal(snapshot.phase, 'invited');
  assert.equal(applyBattle(current, { type: 'battles', battles: [] }), null);
  assert.equal(applyBattle(current, { type: 'battles', battles: 'nope' }), current);
});

test('the invite card offers Accept/Decline and waiting or battle offer Cancel', () => {
  const incoming = normalizeBattle(view({ phase: 'invited', role: 'accepter' }));
  assert.equal(canBattleAnswer(incoming), true);
  assert.equal(canBattleCancel(incoming), false);
  assert.deepEqual(battleActions(incoming), [
    { action: 'accept', label: 'Accept' },
    { action: 'decline', label: 'Decline' },
  ]);
  assert.equal(canBattleAnswer(normalizeBattle(view())), false, 'only the accepter answers');
  assert.equal(canBattleAnswer(normalizeBattle(view({ phase: 'invited', role: 'inviter' }))), false);

  for (const phase of ['waiting', 'battle']) {
    const battle = normalizeBattle(view({ phase }));
    assert.equal(canBattleCancel(battle), true, phase);
    assert.deepEqual(battleActions(battle), [{ action: 'cancel', label: 'Cancel' }]);
  }
  for (const phase of ['ended', 'declined', 'cancelled', 'failed']) {
    const battle = normalizeBattle(view({ phase }));
    assert.equal(canBattleCancel(battle), false, phase);
    assert.equal(canBattleAnswer(battle), false, phase);
    assert.deepEqual(battleActions(battle), []);
  }
});

test('the copy names the friend and the lost-friend move hint is exact', () => {
  assert.equal(LOST_HINT, 'Your friend left — choose a move to leave the battle');
  assert.match(battleText(normalizeBattle(view({ phase: 'invited', role: 'accepter' }))), /ana/);
  assert.match(battleText(normalizeBattle(view())), /ana/);
  assert.match(battleText(normalizeBattle(view({ phase: 'battle' }))), /ana/);
  assert.equal(battleText(normalizeBattle(view({ phase: 'ended' }))), 'Battle ended.');
  assert.equal(
    battleText(normalizeBattle(view({ phase: 'failed', error: 'Your friend left.' }))),
    'Your friend left.',
  );
  assert.equal(
    battleText(normalizeBattle(view({ phase: 'failed' }))),
    'Battle failed.',
  );
  assert.equal(
    battleText(normalizeBattle(view({ phase: 'declined' }))),
    'Battle declined.',
  );
  assert.equal(
    battleText(normalizeBattle(view({ phase: 'cancelled' }))),
    'Battle cancelled.',
  );

  const lost = normalizeBattle(view({
    phase: 'failed',
    error: 'Your friend left.',
    hint: LOST_HINT,
  }));
  assert.equal(battleHint(lost), LOST_HINT);
  assert.equal(battleHint(normalizeBattle(view())), null);
});

test('the page dispatch keeps the battle beside the room state', () => {
  let state = initial('imkaleb21');
  assert.equal(state.battle, null);
  state = apply(state, { type: 'battle', battle: view() });
  assert.equal(state.battle.id, 'b1');
  const broken = apply(state, { type: 'battle', battle: view({ phase: 'nope' }) });
  assert.equal(broken, state, 'a broken battle message leaves the page untouched');
  const snapshot = apply(state, {
    type: 'battles',
    battles: [view({ id: 'b9', phase: 'invited', role: 'accepter' })],
  });
  assert.equal(snapshot.battle.id, 'b9');
});
