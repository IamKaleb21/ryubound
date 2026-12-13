// The type chart the move cards read: `node --test` in rust/ryu-desktop/frontend.
// Gen 6 on (Fairy exists, Steel takes Ghost and Dark normally), and anything the chart does not know
// comes back as null so the page can print "?" instead of inventing a multiplier.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import { TYPES, chartable, effectiveness, formatMultiplier } from '../js/types.js';

test('the chart knows the eighteen types, English and capitalized, Fairy included', () => {
  assert.equal(TYPES.length, 18);
  assert.deepEqual([...TYPES].sort(), [
    'Bug', 'Dark', 'Dragon', 'Electric', 'Fairy', 'Fighting', 'Fire', 'Flying', 'Ghost',
    'Grass', 'Ground', 'Ice', 'Normal', 'Poison', 'Psychic', 'Rock', 'Steel', 'Water',
  ]);
  assert.equal(chartable('Fairy'), true);
  assert.equal(chartable('fairy'), true, 'the message may send any case');
  assert.equal(chartable('Cosmic'), false);
  assert.equal(chartable(''), false);
  assert.equal(chartable(null), false);
});

test('a move against a two-type defender multiplies out', () => {
  // Fletchling: Normal/Flying.
  assert.equal(effectiveness('Normal', ['Normal', 'Flying']), 1); // Tackle
  assert.equal(effectiveness('Grass', ['Normal', 'Flying']), 0.5); // Vine Whip
  assert.equal(effectiveness('Ice', ['Dragon', 'Flying']), 4); // quad weakness
  assert.equal(effectiveness('Fire', ['Grass', 'Poison']), 2);
});

test('an immunity is zero, not unknown', () => {
  assert.equal(effectiveness('Electric', ['Ground']), 0);
  assert.equal(effectiveness('Ground', ['Flying']), 0);
  assert.equal(effectiveness('Normal', ['Ghost']), 0);
  assert.equal(effectiveness('Dragon', ['Fairy']), 0);
});

test('Gen 6 and later: Steel no longer shrugs off Ghost and Dark', () => {
  assert.equal(effectiveness('Ghost', ['Steel']), 1);
  assert.equal(effectiveness('Dark', ['Steel']), 1);
  assert.equal(effectiveness('Ghost', ['Psychic']), 2);
});

test('Fairy has its Gen 6 matchups', () => {
  assert.equal(effectiveness('Fairy', ['Dragon', 'Flying']), 2);
  assert.equal(effectiveness('Poison', ['Fairy']), 2);
  assert.equal(effectiveness('Fighting', ['Fairy']), 0.5);
  assert.equal(effectiveness('Bug', ['Fairy']), 0.5);
});

test('a type the chart does not know, or a defender with no types, is unknown — never 1×', () => {
  assert.equal(effectiveness('???', ['Normal']), null);
  assert.equal(effectiveness('Normal', ['Cosmic']), null);
  assert.equal(effectiveness('Normal', ['Normal', 'Curse']), null);
  assert.equal(effectiveness('Normal', []), null);
  assert.equal(effectiveness('Normal', null), null);
  assert.equal(effectiveness(null, ['Normal']), null);
});

test('a type named twice counts once', () => {
  assert.equal(effectiveness('Ice', ['Dragon', 'Dragon']), 2);
  assert.equal(effectiveness('Grass', ['Water', 'water']), 2);
});

test('multiples wear the proposal\'s marks', () => {
  assert.equal(formatMultiplier(0), '\u00d70');
  assert.equal(formatMultiplier(0.25), '\u00d7\u00bc');
  assert.equal(formatMultiplier(0.5), '\u00d7\u00bd');
  assert.equal(formatMultiplier(1), '\u00d71');
  assert.equal(formatMultiplier(2), '\u00d72');
  assert.equal(formatMultiplier(4), '\u00d74');
  assert.equal(formatMultiplier(null), '?');
  assert.equal(formatMultiplier(0.333), '?');
});
