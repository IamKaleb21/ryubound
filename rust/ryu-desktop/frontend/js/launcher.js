// The launcher screen: the remembered form, the native file dialogs, the room and the Play button.

import { api } from './api.js';
import { DEFAULT_ROOM, validateRoom } from './room.js';

const ROM_FILTER = [{ name: 'Nintendo DS ROM', extensions: ['nds'] }];
const SAV_FILTER = [{ name: 'Battery save', extensions: ['sav'] }];

/**
 * @param {object} options
 * @param {(form: object) => Promise<void>} options.onPlay called with a valid form
 */
export function createLauncher({ onPlay }) {
  const el = {
    form: document.getElementById('launcher-form'),
    romPick: document.getElementById('rom-pick'),
    romPath: document.getElementById('rom-path'),
    romHint: document.getElementById('rom-hint'),
    savPick: document.getElementById('sav-pick'),
    savNew: document.getElementById('sav-new'),
    savPath: document.getElementById('sav-path'),
    name: document.getElementById('name'),
    room: document.getElementById('room'),
    roomGenerate: document.getElementById('room-generate'),
    hostRow: document.getElementById('host-row'),
    joinRow: document.getElementById('join-row'),
    modeSwitch: document.getElementById('mode-switch'),
    join: document.getElementById('join'),
    hostAddress: document.getElementById('host-address'),
    hostCopy: document.getElementById('host-copy'),
    hostNote: document.getElementById('host-note'),
    backupNote: document.getElementById('backup-note'),
    coreLine: document.getElementById('core-line'),
    configPath: document.getElementById('config-path'),
    backupPath: document.getElementById('backup-path'),
    roomPage: document.getElementById('room-page'),
    play: document.getElementById('play'),
    status: document.getElementById('status'),
  };

  const form = { rom: null, sav: null, name: '', room: DEFAULT_ROOM, host: true, join: '' };
  let romName = 'Boundless Black 2';
  let romCode = 'IMWE';
  let info = null;

  /** Fill the screen from the remembered form. */
  function load(launcherInfo) {
    info = launcherInfo;
    romName = info.rom_name || romName;
    romCode = info.rom_code || romCode;
    Object.assign(form, {
      rom: info.config.rom,
      sav: info.config.sav,
      name: info.config.name,
      room: info.config.room || DEFAULT_ROOM,
      host: info.config.host,
      join: info.config.join,
    });
    el.name.value = form.name;
    el.room.value = form.room;
    el.join.value = form.join;
    el.configPath.textContent = info.config_path;
    el.backupPath.textContent = info.backup_dir;
    updateRoomPage();
    el.backupNote.textContent =
      `A copy of the save is kept in ${info.backup_dir} before every session — there is no undo in the game.`;
    el.romHint.textContent = `Only ${romName} (game code ${romCode}) is accepted.`;
    if (info.core) {
      el.coreLine.textContent = `Core found: ${info.core}`;
    } else {
      el.coreLine.textContent = info.core_error || 'No core found.';
      el.coreLine.classList.add('status', 'error');
    }
    el.hostAddress.textContent = info.host_address || 'No address on this machine.';
    for (const radio of document.querySelectorAll('input[name="mode"]')) {
      radio.checked = radio.value === (form.host ? 'host' : 'join');
    }
    scene();
    save();
  }

  function scene() {
    el.hostRow.hidden = !form.host;
    el.hostNote.hidden = !form.host;
    el.joinRow.hidden = form.host;
    el.modeSwitch.dataset.mode = form.host ? 'host' : 'join';
    el.romPath.textContent = form.rom ? baseName(form.rom) : 'No ROM chosen';
    el.romPath.classList.toggle('filled', Boolean(form.rom));
    el.romPath.title = form.rom || '';
    el.savPath.textContent = form.sav ? baseName(form.sav) : 'New game (no save)';
    el.savPath.classList.toggle('filled', Boolean(form.sav));
    el.savPath.title = form.sav || '';
  }

  function save() {
    api.remember({ ...form }).catch((err) => console.error('remember', err));
  }

  /** The room page in the footer follows the room code the form holds now. */
  function updateRoomPage() {
    const base = (info && info.room_page) || `http://localhost:7878/?room=${DEFAULT_ROOM}`;
    const room = form.room.trim();
    if (!room) {
      el.roomPage.textContent = base;
      return;
    }
    try {
      const url = new URL(base);
      url.searchParams.set('room', room);
      el.roomPage.textContent = url.toString();
    } catch {
      el.roomPage.textContent = base;
    }
  }

  function say(text, kind = '') {
    el.status.textContent = text;
    el.status.className = `status${kind ? ` ${kind}` : ''}`;
  }

  el.romPick.addEventListener('click', async () => {
    const picked = await api.openFile({
      title: `Choose the ${romName} ROM`,
      multiple: false,
      directory: false,
      filters: ROM_FILTER,
    });
    if (!picked) return;
    const path = typeof picked === 'string' ? picked : picked.path;
    try {
      await api.checkRom(path);
    } catch (err) {
      form.rom = null;
      scene();
      say(String(err), 'error');
      return;
    }
    form.rom = path;
    scene();
    save();
    say('ROM accepted.', 'ok');
  });

  el.savPick.addEventListener('click', async () => {
    const picked = await api.openFile({
      title: 'Choose the battery save (or start a new game)',
      multiple: false,
      directory: false,
      filters: SAV_FILTER,
    });
    if (!picked) return;
    form.sav = typeof picked === 'string' ? picked : picked.path;
    scene();
    save();
    say('Save chosen — a copy is backed up before the session.', 'ok');
  });

  el.savNew.addEventListener('click', () => {
    form.sav = null;
    scene();
    save();
  });

  el.name.addEventListener('input', () => {
    form.name = el.name.value;
  });
  el.name.addEventListener('change', save);

  el.join.addEventListener('input', () => {
    form.join = el.join.value;
  });
  el.join.addEventListener('change', save);

  el.room.addEventListener('input', () => {
    form.room = el.room.value;
    updateRoomPage();
  });
  el.room.addEventListener('change', save);

  el.roomGenerate.addEventListener('click', async () => {
    try {
      form.room = await api.generateRoom();
    } catch (err) {
      say(String(err), 'error');
      return;
    }
    el.room.value = form.room;
    updateRoomPage();
    save();
    say('Room code generated — share it with your friend.', 'ok');
  });

  for (const radio of document.querySelectorAll('input[name="mode"]')) {
    radio.addEventListener('change', async () => {
      if (!radio.checked) return;
      form.host = radio.value === 'host';
      scene();
      save();
      if (form.host) {
        // The address can change with the network: ask again when the mode is switched.
        el.hostAddress.textContent = await api.hostAddress();
      } else {
        el.join.focus();
      }
    });
  }

  el.hostCopy.addEventListener('click', async () => {
    const address = el.hostAddress.textContent.trim();
    if (!address) return;
    try {
      await navigator.clipboard.writeText(address);
      say('Address copied.', 'ok');
    } catch {
      // A webview without clipboard permission still shows the address: select it instead.
      el.hostAddress.textContent = address;
      say('Copy failed — select the address and copy it by hand.', 'error');
    }
  });

  el.form.addEventListener('submit', async (event) => {
    event.preventDefault();
    form.name = el.name.value.trim();
    form.join = el.join.value.trim();
    if (!form.rom) {
      say('Choose the ROM first.', 'error');
      el.romPick.focus();
      return;
    }
    if (!form.name) {
      say('Enter your name.', 'error');
      el.name.focus();
      return;
    }
    const room = validateRoom(el.room.value);
    if (room.error) {
      say(room.error, 'error');
      el.room.focus();
      return;
    }
    form.room = room.value;
    el.room.value = form.room;
    updateRoomPage();
    if (!form.host && !form.join) {
      say("Enter your friend's address, or create a room instead.", 'error');
      el.join.focus();
      return;
    }
    el.play.disabled = true;
    say('Starting…');
    try {
      await onPlay({ ...form });
      say('');
    } catch (err) {
      say(String(err), 'error');
    } finally {
      el.play.disabled = false;
    }
  });

  return {
    load,
    say,
    /** The form as the launcher holds it (the page's own tests and the panel's name). */
    current: () => ({ ...form }),
    info: () => info,
  };
}

/** The file's own name, for a path the page only has to recognise. */
export function baseName(path) {
  const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  return cut === -1 ? path : path.slice(cut + 1);
}
