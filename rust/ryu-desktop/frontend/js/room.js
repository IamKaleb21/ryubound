// The room code the launcher shows: one code both players type to meet in the same room. The same
// rules live in Rust (`launcher/room.rs`), which validates again before Play and generates the
// random codes with the app's random helper.

export const DEFAULT_ROOM = 'boundless';
export const ROOM_MIN = 3;
export const ROOM_MAX = 32;

const ALLOWED = /^[A-Za-z0-9_-]+$/;

/**
 * Validate a room code typed in the launcher.
 * @param {string} value
 * @returns {{ value: string, error: string | null }} the trimmed code and the message to show
 */
export function validateRoom(value) {
  const room = String(value ?? '').trim();
  if (!room) return { value: room, error: 'Enter a room code.' };
  if (!ALLOWED.test(room)) {
    return { value: room, error: 'Room code can only use letters, digits, - and _.' };
  }
  if (room.length < ROOM_MIN || room.length > ROOM_MAX) {
    return { value: room, error: 'Room code must be 3 to 32 characters long.' };
  }
  return { value: room, error: null };
}
