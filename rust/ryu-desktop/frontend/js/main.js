// Count uncaught errors so `--bench` can report them (see game.js panelSummary).
globalThis.__ryuErrors = 0;
addEventListener('error', () => { globalThis.__ryuErrors += 1; });
addEventListener('unhandledrejection', () => { globalThis.__ryuErrors += 1; });

// The boot: two screens in one page, the launcher's form and the game with its panel.
//
// Query switches, all of them optional:
//   ?mode=game          open straight on the game (the spike's `ryubound <core> <rom> --bench …` run)
//   ?ws_port=&ws_token= the loopback socket the backend opened for this session
//   ?bench=1            hide the panel and report numbers (what `--bench` measures)
//   ?png=1              save the game canvas once, ~10 s in (the one picture a run keeps)
//   ?fixture=empty      draw the launcher as a first run looks, with no backend
//   ?fixture=world      draw the binder with sample messages, overworld, with no backend
//   ?fixture=world-unavailable   …the same page with the shared world unavailable
//   ?fixture=battle     …with a wild encounter on the spread (`?fixture=game` is the same page)
//   ?layout=&swap=&sizing=&gap=&rotation=&integer=&filter=&panel=   any screen layout (see layout.js)
//   ?menu=1             open the layout menu once, for a picture of it
//
// The layout is remembered in localStorage (`ryu.layout.v1`); a URL that names any of its keys wins
// for that visit and is not written back.

import { api } from './api.js';
import { createLauncher } from './launcher.js';
import { createGame } from './game.js';
import { createPanel } from './panel.js';
import { createSettings } from './settings.js';
import { apply, commandError, initial } from './messages.js';
import { dismissTrade } from './trades.js';
import { battleDone } from './battle.js';
import {
  battleMessages,
  emptyInfo,
  fixtureName,
  worldMessages,
  worldUnavailableMessages,
} from './fixture.js';
import { DEFAULTS, fromQuery, nextLayout, readSaved, writeSaved } from './layout.js';

const query = new URLSearchParams(location.search);
const BENCH = query.get('bench') === '1';
const WANT_PNG = query.get('png') === '1';
const FIXTURE = fixtureOf(query.get('fixture'));
const EMPTY = query.get('fixture') === 'empty';
const STRAIGHT_TO_GAME = query.get('mode') === 'game';
const WANT_MENU = query.get('menu') === '1';

const launcherScreen = document.getElementById('launcher');
const gameScreen = document.getElementById('game');
const overlay = document.getElementById('overlay');
const layoutButton = document.getElementById('layout-open');
const stageLayoutButton = document.getElementById('stage-layout');

// The CLI's direct game mode names the player in the URL; the launcher sets it from its form.
let youName = query.get('name') || 'you';
let state = initial(youName);

// Any layout key in the URL is what this visit shows; otherwise the choice from last time.
const LAYOUT_FROM_URL = Object.keys(DEFAULTS).some((key) => query.has(key));
let options = LAYOUT_FROM_URL ? fromQuery(query) : readSaved();

/** A refused command: shown on the panel's error line, and kept in the console. */
function refused(command, label = 'Trade') {
  return (err) => {
    console.error(command, err);
    state = commandError(state, command, err, label);
    settings.setWorld(state.world);
    panel.render(state);
  };
}

const panel = createPanel(document.getElementById('panel'), {
  offer: (to, slot) => {
    api.tradeOffer(to, slot).catch(refused('trade_offer'));
  },
  answer: (id, slot) => {
    api.tradeAnswer(id, slot).catch(refused('trade_answer'));
  },
  confirm: (id) => {
    api.tradeConfirm(id).catch(refused('trade_confirm'));
  },
  cancel: (id) => {
    api.tradeCancel(id).catch(refused('trade_cancel'));
  },
  dismiss: (id) => {
    state = { ...state, trades: dismissTrade(state.trades, id) };
    panel.render(state);
  },
  battleAccept: (id) => {
    api.battleAccept(id).catch(refused('battle_accept', 'Battle'));
  },
  battleDecline: (id) => {
    api.battleDecline(id).catch(refused('battle_decline', 'Battle'));
  },
  battleCancel: (id) => {
    api.battleCancel(id).catch(refused('battle_cancel', 'Battle'));
  },
  battleDismiss: (id) => {
    if (!battleDone(state.battle) || state.battle.id !== id) return;
    state = { ...state, battle: null, dismissedBattles: [...(state.dismissedBattles ?? []), id] };
    panel.render(state);
  },
  onInputChange: () => syncInput(),
});

// The panel does not need WebGL: a webview without it still shows the room, and the fixture screens
// (which never have a session) render in a browser that has no GPU at all.
let game;
try {
  game = createGame({
    canvas: document.getElementById('screen'),
    stage: document.getElementById('stage'),
    layout: options,
    placeholder: Boolean(FIXTURE),
    onMessage: (message) => {
      state = apply(state, message);
      settings.setWorld(state.world);
      panel.render(state);
    },
    onError: (text) => showOverlay(text),
  });
} catch (err) {
  console.error(err);
  game = {
    start: async () => false,
    stop: () => {},
    fit: () => {},
    snapshot: () => '',
    setLayout: (next) => next,
    layout: () => options,
    outcome: () => null,
    setInputEnabled: () => {},
    stats: {},
  };
}

const settings = createSettings({
  mount: gameScreen,
  onChange: (next) => applyLayout(next),
  onOpenChange: syncMenuState,
  onSharedWorld: (on) => {
    api.setSharedWorld(on).catch(refused('set_shared_world', 'Shared world'));
  },
});

const launcher = createLauncher({ onPlay: play });

function syncMenuState() {
  const open = settings.isOpen();
  layoutButton.setAttribute('aria-expanded', String(open && settings.isOpenAt(layoutButton)));
  stageLayoutButton.setAttribute('aria-expanded', String(open && settings.isOpenAt(stageLayoutButton)));
  syncInput();
}

/** The menu and a focused/open trade dialog own the keyboard; the game must not see their keys. */
function syncInput() {
  game.setInputEnabled(!settings.isOpen() && !panel.inputBlocked());
}

/** Every layout change lands here: the canvas, the binder's side, and the remembered choice. */
function applyLayout(next, { persist = true } = {}) {
  options = game.setLayout(next);
  document.documentElement.dataset.panel = options.panel;
  stageLayoutButton.hidden = options.panel !== 'hidden';
  settings.setOptions(options);
  if (settings.isOpen()) settings.place();
  syncMenuState();
  if (persist) writeSaved(options);
  return options;
}

function toggleMenu(near) {
  settings.toggle(near);
  syncMenuState();
}

layoutButton.addEventListener('click', () => toggleMenu(layoutButton));
stageLayoutButton.addEventListener('click', () => toggleMenu(stageLayoutButton));

// A resized window moves the anchor under the menu; a fixed popover would be left behind.
addEventListener('resize', () => {
  if (settings.isOpen()) settings.place();
});

// The keys the layout owns. None of them are game keys (arrows, X, Z, S, A, Q, W, Enter, Shift).
addEventListener('keydown', (event) => {
  if (gameScreen.hidden) return;
  switch (event.code) {
    case 'F2':
      event.preventDefault();
      toggleMenu(options.panel === 'hidden' ? stageLayoutButton : layoutButton);
      break;
    case 'F3':
      event.preventDefault();
      applyLayout(nextLayout(options));
      break;
    case 'F4':
      event.preventDefault();
      applyLayout({ ...options, swap: !options.swap });
      break;
    case 'F1':
    case 'Tab':
      // Tab inside the menu is focus movement; everywhere else it is the binder's show/hide.
      if (settings.isOpen()) return;
      event.preventDefault();
      applyLayout({ ...options, panel: options.panel === 'hidden' ? 'right' : 'hidden' });
      break;
    default:
      break;
  }
});

function show(screen) {
  launcherScreen.hidden = screen !== 'launcher';
  gameScreen.hidden = screen !== 'game';
  if (screen === 'game') game.fit();
}

function showOverlay(text) {
  overlay.textContent = text;
  overlay.hidden = !text;
}

/** Play: the backend starts the core and hands back the socket this page reads. */
async function play(form) {
  const started = await api.startGame(form);
  youName = form.name || 'you';
  state = initial(youName);
  settings.setWorld(state.world);
  panel.render(state);
  show('game');
  showOverlay('Starting the core…');
  const live = await game.start({
    wsPort: started.ws_port,
    wsToken: started.ws_token,
  });
  showOverlay(live ? '' : 'The game socket closed. Go back to the launcher and play again.');
}

/** Launcher: stop the session (the save is flushed on the way out) and show the form. */
async function leave() {
  game.stop();
  await api.stopGame().catch((err) => console.error('stop_game', err));
  showOverlay('');
  state = initial(youName);
  settings.setWorld(state.world);
  panel.render(state);
  show('launcher');
  launcher.load(await api.info());
  document.getElementById('play').focus();
}

document.getElementById('leave').addEventListener('click', leave);

async function boot() {
  if (BENCH) document.body.classList.add('bench');

  applyLayout(options, { persist: false });

  if (FIXTURE) {
    // The binder's layout with sample messages and no engine: what a screenshot of the page shows.
    youName = fixtureName;
    state = initial(youName);
    for (const message of FIXTURE.messages) state = apply(state, message);
    settings.setWorld(state.world);
    panel.render(state);
    document.getElementById('chip-fixture').hidden = false;
    show('game');
    showOverlay('No session — sample layout for this page.');
    return;
  }

  if (STRAIGHT_TO_GAME) {
    // The spike's run: the core is already going and the socket came in the URL.
    show('game');
    showOverlay('Starting the core…');
    const live = await game.start({
      wsPort: query.get('ws_port'),
      wsToken: query.get('ws_token') || '',
    });
    showOverlay(live ? '' : 'No frames are arriving.');
    return;
  }

  show('launcher');
  launcher.load(EMPTY ? emptyInfo : await api.info());
}

/**
 * The sample page the URL asks for. `empty` is a launcher, not a game screen, so it is not here;
 * `game` still opens the battle page, the name the README used before the binder.
 */
function fixtureOf(value) {
  if (value === 'world') return { messages: worldMessages };
  if (value === 'world-unavailable') return { messages: worldUnavailableMessages };
  if (value === 'battle' || value === 'game') return { messages: battleMessages };
  return null;
}

// ---- the two things a measured run does from the page itself ------------------------------------
if (BENCH) {
  // One key from the page, so the whole page → backend → core input path shows up in the
  // backend's `keys 0x…` column without anyone at the keyboard.
  setTimeout(() => {
    dispatchEvent(new KeyboardEvent('keydown', { code: 'KeyX' }));
    setTimeout(() => dispatchEvent(new KeyboardEvent('keyup', { code: 'KeyX' })), 1500);
  }, 8000);
}

if (WANT_PNG) {
  // The one picture a run keeps (never a desktop screenshot): the game canvas, once, ~10 s in.
  setTimeout(async () => {
    try {
      const path = await api.savePng(game.snapshot());
      console.log('png saved to', path);
    } catch (err) {
      console.error('save_png', err);
    }
  }, 10000);
}

boot()
  .then(() => {
    if (WANT_MENU && !gameScreen.hidden) toggleMenu(options.panel === 'hidden' ? stageLayoutButton : layoutButton);
  })
  .catch((err) => {
    console.error('boot', err);
    showOverlay(String(err));
  });
