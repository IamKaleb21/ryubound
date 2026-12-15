// The Binder's trades, tested without a window: `node --test` in rust/ryu-desktop/frontend.
// Each case is one message or one action from the trade contract (odd/tasks/ryubound-trades.md, L8)
// and what the page must keep or show for it.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  applyTrades,
  canAnswer,
  canCancel,
  canConfirm,
  canDismiss,
  dismissTrade,
  tradeMons,
  tradeText,
} from '../js/trades.js';
import { initial, apply, binder } from '../js/messages.js';
import { worldMessages } from '../js/fixture.js';

const luke = {
  key: 'k1',
  species: 1,
  name: 'BULBASAUR',
  nickname: 'Luke',
  level: 11,
  hp: 33,
  maxHp: 33,
  slot: 0,
};

const webito = {
  key: 'k2',
  species: 824,
  name: 'BLIPBUG',
  nickname: 'webito',
  level: 7,
  hp: 22,
  maxHp: 22,
  slot: 1,
};

const tepig = {
  key: 'n1',
  species: 498,
  name: 'TEPIG',
  nickname: '',
  level: 12,
  hp: 36,
  maxHp: 40,
  slot: 0,
};

const trade = (extra = {}) => ({
  id: 't1',
  role: 'proposer',
  partner: 'nando',
  phase: 'offered',
  give: luke,
  get: null,
  ...extra,
});

const message = (raw) => ({ type: 'trade', trade: raw });

test('a trade message adds a trade and a later message updates the same id', () => {
  let trades = applyTrades([], message(trade()));
  assert.equal(trades.length, 1);
  assert.equal(trades[0].id, 't1');
  assert.equal(trades[0].phase, 'offered');
  assert.deepEqual(trades[0].give, luke);
  assert.equal(trades[0].get, null);

  trades = applyTrades(trades, message(trade({ phase: 'answered', get: webito })));
  assert.equal(trades.length, 1, 'the same id is one trade, not two');
  assert.equal(trades[0].phase, 'answered');
  assert.deepEqual(trades[0].get, webito);
});

test('each phase travels through the reducer without losing the trade', () => {
  let trades = applyTrades([], message(trade()));
  for (const phase of ['answered', 'confirmed', 'written', 'saved']) {
    trades = applyTrades(trades, message(trade({ phase, get: webito, error: 'x' })));
    assert.equal(trades.length, 1);
    assert.equal(trades[0].phase, phase);
    assert.equal(trades[0].id, 't1');
    assert.equal(trades[0].error, 'x');
  }
});

test('a trades snapshot replaces the whole set the page had', () => {
  let trades = applyTrades([], message(trade({ id: 'old' })));
  trades = applyTrades(trades, {
    type: 'trades',
    trades: [trade({ id: 'b', partner: 'willow' }), trade({ id: 'c', phase: 'written' })],
  });
  assert.deepEqual(trades.map((entry) => entry.id), ['b', 'c']);
  assert.equal(trades[0].partner, 'willow');

  trades = applyTrades(trades, { type: 'trades', trades: [] });
  assert.deepEqual(trades, [], 'an empty snapshot clears the page');
});

test('a trade change for an unknown id is added once', () => {
  let trades = applyTrades([], message(trade({ id: 't1' })));
  trades = applyTrades(trades, message(trade({ id: 't2', partner: 'willow' })));
  assert.deepEqual(trades.map((entry) => entry.id), ['t1', 't2']);
});

test('malformed trade messages change nothing', () => {
  const trades = applyTrades([], message(trade()));
  assert.equal(applyTrades(trades, null), trades);
  assert.equal(applyTrades(trades, { type: 'trade' }), trades);
  assert.equal(applyTrades(trades, message(null)), trades);
  assert.equal(applyTrades(trades, message({ ...trade(), id: '' })), trades);
  assert.equal(applyTrades(trades, message({ ...trade(), phase: 'nonsense' })), trades);
  assert.equal(applyTrades(trades, message({ ...trade(), role: 'watcher' })), trades);
  assert.equal(applyTrades(trades, { type: 'trades', trades: 'nope' }), trades);
});

test('dismiss removes only a finished trade', () => {
  let trades = applyTrades([], {
    type: 'trades',
    trades: [
      trade({ id: 'offered' }),
      trade({ id: 'answered', phase: 'answered' }),
      trade({ id: 'written', phase: 'written' }),
      trade({ id: 'saved', phase: 'saved' }),
      trade({ id: 'declined', phase: 'declined' }),
      trade({ id: 'cancelled', phase: 'cancelled' }),
      trade({ id: 'failed', phase: 'failed' }),
      trade({ id: 'broken-with-error', phase: 'failed', error: 'boom' }),
    ],
  });
  const before = trades;
  assert.equal(dismissTrade(trades, 'missing'), before, 'an unknown id is a no-op');
  assert.equal(dismissTrade(trades, 'offered'), before, 'an open trade cannot be dismissed');
  assert.equal(dismissTrade(trades, 'answered'), before);
  assert.equal(dismissTrade(trades, 'written'), before);

  trades = dismissTrade(trades, 'saved');
  assert.deepEqual(trades.map((entry) => entry.id), [
    'offered', 'answered', 'written', 'declined', 'cancelled', 'failed', 'broken-with-error',
  ]);
  trades = dismissTrade(trades, 'failed');
  assert.equal(trades.some((entry) => entry.id === 'failed'), false);
});

test('the copy names the friend and the Pokémon each phase shows', () => {
  const offered = applyTrades([], message(trade()))[0];
  assert.equal(tradeText(offered), 'Waiting for nando');

  const incoming = applyTrades([], message(trade({
    role: 'partner', give: null, get: tepig,
  })))[0];
  assert.match(tradeText(incoming), /choose/i);
  assert.match(tradeText(incoming), /decline/i);

  const answered = applyTrades([], message(trade({ phase: 'answered', get: tepig })))[0];
  assert.match(tradeText(answered), /confirm/i);
  assert.match(tradeText(answered), /Tepig/);

  const partnerAnswered = applyTrades([], message(trade({
    role: 'partner', phase: 'answered', get: luke,
  })))[0];
  assert.match(tradeText(partnerAnswered), /nando/);

  const confirmed = applyTrades([], message(trade({ phase: 'confirmed' })))[0];
  assert.equal(
    tradeText(confirmed),
    'Trading\u2026 (happens as soon as both games are out of battle)',
  );

  const written = applyTrades([], message(trade({ phase: 'written', get: tepig })))[0];
  assert.equal(tradeText(written), 'Traded! Save your game to keep Tepig');

  const saved = applyTrades([], message(trade({ phase: 'saved', get: tepig })))[0];
  assert.equal(tradeText(saved), 'Trade saved.');
});

test('declined, cancelled and failed show their error when present and a reason otherwise', () => {
  const failed = applyTrades([], message(trade({ phase: 'failed', error: 'The bytes did not match' })))[0];
  assert.equal(tradeText(failed), 'The bytes did not match');
  assert.equal(tradeText(applyTrades([], message(trade({ phase: 'failed' })))[0]), 'Trade failed.');
  assert.equal(tradeText(applyTrades([], message(trade({ phase: 'declined' })))[0]), 'Trade declined.');
  assert.equal(tradeText(applyTrades([], message(trade({ phase: 'cancelled' })))[0]), 'Trade cancelled.');
});

test('each role and phase allows only its own actions', () => {
  const at = (extra) => applyTrades([], message(trade(extra)))[0];

  const offeredProposer = at({});
  assert.equal(canAnswer(offeredProposer), false);
  assert.equal(canConfirm(offeredProposer), false);
  assert.equal(canCancel(offeredProposer), true);
  assert.equal(canDismiss(offeredProposer), false);

  const offeredPartner = at({ role: 'partner' });
  assert.equal(canAnswer(offeredPartner), true);
  assert.equal(canConfirm(offeredPartner), false);
  assert.equal(canCancel(offeredPartner), true);

  const answeredProposer = at({ phase: 'answered', get: tepig });
  assert.equal(canConfirm(answeredProposer), true);
  assert.equal(canAnswer(answeredProposer), false);
  assert.equal(canCancel(answeredProposer), true);

  const answeredPartner = at({ role: 'partner', phase: 'answered', get: luke });
  assert.equal(canConfirm(answeredPartner), false, 'only the proposer confirms');
  assert.equal(canCancel(answeredPartner), true);

  const confirmed = at({ phase: 'confirmed' });
  // Data is being exchanged: the backend may already be prepared and then refuses a cancel.
  assert.equal(canCancel(confirmed), false);
  assert.equal(canConfirm(confirmed), false);

  const written = at({ phase: 'written', get: tepig });
  assert.equal(canCancel(written), false, 'a written trade is past cancelling');
  assert.equal(canDismiss(written), false, 'it stays until it is saved');

  for (const phase of ['saved', 'declined', 'cancelled', 'failed']) {
    const done = at({ phase });
    assert.equal(canDismiss(done), true, `${phase} is dismissable`);
    assert.equal(canCancel(done), false, `${phase} cannot be cancelled`);
  }
});

test('the mons are viewer-relative and labelled for the role and phase (L9)', () => {
  const at = (extra) => applyTrades([], message(trade(extra)))[0];

  const proposerOffered = at({ phase: 'offered', give: luke, get: null });
  assert.deepEqual(
    tradeMons(proposerOffered).map((row) => [row.kind, row.label]),
    [['give', 'You give']],
  );

  const partnerOffered = at({ role: 'partner', phase: 'offered', give: null, get: tepig });
  assert.deepEqual(
    tradeMons(partnerOffered).map((row) => [row.kind, row.label]),
    [['get', 'From nando']],
    'the partner sees the proposer mon as coming from them, and gives nothing yet',
  );
  assert.equal(tradeMons(partnerOffered)[0].mon.nickname || tradeMons(partnerOffered)[0].mon.name, 'TEPIG');

  const proposerAnswered = at({ phase: 'answered', give: luke, get: tepig });
  assert.deepEqual(
    tradeMons(proposerAnswered).map((row) => [row.kind, row.label]),
    [['give', 'You give'], ['get', 'You get']],
  );

  const partnerAnswered = at({ role: 'partner', phase: 'answered', give: luke, get: tepig });
  assert.deepEqual(
    tradeMons(partnerAnswered).map((row) => [row.kind, row.label]),
    [['give', 'You give'], ['get', 'You get']],
    'once answered, both roles label the mons from their own side',
  );
});

test('the written prompt names the Pokémon this player receives for either role', () => {
  const at = (extra) => applyTrades([], message(trade(extra)))[0];
  const proposer = at({ phase: 'written', give: luke, get: tepig });
  const partner = at({ role: 'partner', phase: 'written', give: luke, get: tepig });
  assert.equal(tradeText(proposer), 'Traded! Save your game to keep Tepig');
  assert.equal(tradeText(partner), 'Traded! Save your game to keep Tepig');
});

test('the fixture sample pages show viewer-relative mons in every phase', () => {
  let state = initial('imkaleb21');
  for (const message of worldMessages) state = apply(state, message);
  const phases = new Set(state.trades.map((entry) => entry.phase));
  for (const phase of [
    'offered', 'answered', 'confirmed', 'written', 'saved', 'declined', 'cancelled', 'failed',
  ]) {
    assert.ok(phases.has(phase), `the world fixture shows ${phase}`);
  }

  const incoming = state.trades.find((entry) => entry.role === 'partner' && entry.phase === 'offered');
  assert.ok(incoming, 'a partner offer is in the sample');
  assert.equal(incoming.give, null, 'the partner has not picked a mon to give yet');
  assert.ok(incoming.get, 'the partner is shown the proposer mon they would get');

  for (const entry of state.trades.filter((t) => ['answered', 'confirmed', 'written', 'saved'].includes(t.phase))) {
    assert.ok(entry.give && entry.get, `${entry.id} has both viewer-relative mons once answered`);
  }

  const partnerAnswered = state.trades.find((entry) => entry.role === 'partner' && entry.phase === 'answered');
  assert.match(String(partnerAnswered.give.key), /^k/, 'the partner gives one of their own party mons');
  assert.doesNotMatch(String(partnerAnswered.get.key), /^k/, 'the partner receives the other side mon');
});

test('the page dispatch keeps trades beside the room state', () => {
  let state = initial('imkaleb21');
  assert.deepEqual(state.trades, [], 'a new room has no trades');

  state = apply(state, message(trade()));
  assert.equal(state.trades.length, 1);
  assert.equal(state.trades[0].id, 't1');

  state = apply(state, {
    type: 'trades',
    trades: [trade({ id: 't2', partner: 'willow' })],
  });
  assert.deepEqual(state.trades.map((entry) => entry.id), ['t2']);

  const broken = apply(state, message({ ...trade(), phase: 'nonsense' }));
  assert.equal(broken, state, 'a broken trade message leaves the page state untouched');

  const next = apply(state, {
    type: 'snapshot',
    room: 'boundless',
    players: { nando: { party: [tepig] } },
  });
  assert.deepEqual(next.trades, state.trades, 'a room message does not touch trades');
  assert.equal(binder(next).friends.length, 1, 'the room still reads as before');
});

test('a refused trade command is shown in the panel error line', async () => {
  const { initial, commandError } = await import('../js/messages.js');
  const state = commandError(initial('Ana'), 'trade_offer', 'that Pokémon is already in another open trade');
  assert.equal(state.error, 'Trade: that Pokémon is already in another open trade');
  const fromError = commandError(initial('Ana'), 'trade_cancel', new Error('already prepared'));
  assert.equal(fromError.error, 'Trade: already prepared');
});

test('an in-doubt or paused trade shows its reason instead of the generic line', async () => {
  const { tradeText } = await import('../js/trades.js');
  const waiting = { id: 't', role: 'proposer', partner: 'Beto', phase: 'confirmed', error: 'Waiting for Beto to finish the trade' };
  assert.equal(tradeText(waiting), 'Waiting for Beto to finish the trade');
  assert.equal(
    tradeText({ ...waiting, error: undefined }),
    'Trading\u2026 (happens as soon as both games are out of battle)'
  );
});

test('an in-game trade carries via game and shows the map hints instead of the picker buttons', () => {
  const gameTrades = applyTrades([], {
    type: 'trade',
    trade: trade({ id: 'g1', via: 'game', role: 'partner', phase: 'offered', give: null, get: tepig }),
  });
  assert.equal(gameTrades.length, 1);
  assert.equal(gameTrades[0].via, 'game');
  assert.equal(
    tradeText(gameTrades[0]),
    'Talk to nando on the map to choose your Pokémon',
  );
  assert.equal(canAnswer(gameTrades[0]), false, 'the game screen is the picker');
  assert.equal(canConfirm(gameTrades[0]), false);
  assert.equal(canCancel(gameTrades[0]), true, 'Cancel is available while waiting');

  const proposer = applyTrades([], message(trade({
    id: 'g2', via: 'game', role: 'proposer', phase: 'offered',
  })))[0];
  assert.equal(tradeText(proposer), 'Waiting for nando to choose\u2026');
  assert.equal(canCancel(proposer), true);

  const answered = applyTrades([], message(trade({
    id: 'g2', via: 'game', role: 'proposer', phase: 'answered', get: tepig,
  })))[0];
  assert.equal(tradeText(answered), 'Waiting for nando to choose\u2026');
  assert.equal(canConfirm(answered), false, 'the in-game proposer confirms automatically');
  assert.equal(canCancel(answered), true);

  const confirmed = applyTrades([], message(trade({
    id: 'g2', via: 'game', role: 'proposer', phase: 'confirmed', get: tepig,
  })))[0];
  assert.equal(canCancel(confirmed), false, 'prepared trades cannot be cancelled');
  assert.match(tradeText(confirmed), /Trading/);

  const plain = applyTrades([], message(trade({ id: 'p1' })))[0];
  assert.equal('via' in plain, false, 'a Binder trade keeps its old shape');
});
