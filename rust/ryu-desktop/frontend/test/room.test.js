// The room code the launcher validates and the Generate action fills in: `node --test` here, and the
// same rules are enforced again in Rust before Play (`launcher/room.rs`).

import { test } from 'node:test';
import assert from 'node:assert/strict';

import { DEFAULT_ROOM, ROOM_MAX, ROOM_MIN, validateRoom } from '../js/room.js';

test('the default room keeps old sessions and configs working', () => {
  assert.equal(DEFAULT_ROOM, 'boundless');
  assert.deepEqual(validateRoom(DEFAULT_ROOM), { value: 'boundless', error: null });
});

test('a room code is trimmed and must be non-empty', () => {
  assert.deepEqual(validateRoom('  K7Q2M9X4  '), { value: 'K7Q2M9X4', error: null });
  assert.deepEqual(validateRoom('   '), { value: '', error: 'Enter a room code.' });
  assert.equal(validateRoom('').error, 'Enter a room code.');
});

test('a room code only uses letters, digits, - and _', () => {
  for (const good of ['abc', 'A-b_9', 'Boundless']) {
    assert.equal(validateRoom(good).error, null, good);
  }
  for (const bad of ['room name', 'room/name', 'room?x=1', 'a.b', 'ñandú']) {
    assert.deepEqual(validateRoom(bad), {
      value: bad,
      error: 'Room code can only use letters, digits, - and _.',
    });
  }
});

test('a room code has length bounds', () => {
  assert.equal(ROOM_MIN, 3);
  assert.equal(ROOM_MAX, 32);
  assert.equal(validateRoom('ab').error, 'Room code must be 3 to 32 characters long.');
  assert.equal(
    validateRoom('a'.repeat(ROOM_MAX + 1)).error,
    'Room code must be 3 to 32 characters long.',
  );
  assert.equal(validateRoom('a'.repeat(ROOM_MIN)).error, null);
  assert.equal(validateRoom('a'.repeat(ROOM_MAX)).error, null);
});
