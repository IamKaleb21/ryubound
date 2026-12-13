// Count uncaught errors so `--bench` can report them (see game.js panelSummary).
globalThis.__ryuErrors = 0;
addEventListener('error', () => { globalThis.__ryuErrors += 1; });
addEventListener('unhandledrejection', () => { globalThis.__ryuErrors += 1; });

// The boot: two screens in one page, the launcher's form and the game with its panel.
//
// Query switches, all of them optional:
//   ?mode=game          open straight on the game (the spike's `ryu <core> <rom> --bench …` run)
//   ?transport=ws|ipc   how frames travel (the game screen uses `ws` in the app)
//   ?ws_port=&ws_token= the loopback socket the backend opened for this session
//   ?bench=1            hide the panel and report numbers (what `--bench` measures)
//   ?png=1              save the game canvas once, ~10 s in (the one picture a run keeps)
//   ?fixture=empty      draw the launcher as a first run looks, with no backend
//   ?fixture=world      draw the binder with sample messages, overworld, with no backend
//   ?fixture=battle     …with a wild encounter on the spread (`?fixture=game` is the same page)

import { api } from './api.js';
import { createLauncher } from './launcher.js';
import { createGame } from './game.js';
import { createPanel } from './panel.js';
import { apply, initial } from './messages.js';
import { battleMessages, emptyInfo, fixtureName, worldMessages } from './fixture.js';

const query = new URLSearchParams(location.search);
const BENCH = query.get('bench') === '1';
const WANT_PNG = query.get('png') === '1';
const FIXTURE = fixtureOf(query.get('fixture'));
const EMPTY = query.get('fixture') === 'empty';
const STRAIGHT_TO_GAME = query.get('mode') === 'game';
const TRANSPORT = query.get('transport') || 'ws';

const launcherScreen = document.getElementById('launcher');
const gameScreen = document.getElementById('game');
const overlay = document.getElementById('overlay');

// The CLI's direct game mode names the player in the URL; the launcher sets it from its form.
let youName = query.get('name') || 'you';
let state = initial(youName);

const panel = createPanel(document.getElementById('panel'));

// The panel does not need WebGL: a webview without it still shows the room, and the fixture screens
// (which never have a session) render in a browser that has no GPU at all.
let game;
try {
  game = createGame({
    canvas: document.getElementById('screen'),
    stage: document.getElementById('stage'),
    onMessage: (message) => {
      state = apply(state, message);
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
    stats: {},
  };
}

const launcher = createLauncher({ onPlay: play });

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
  panel.render(state);
  show('game');
  showOverlay('Starting the core…');
  const live = await game.start({
    transport: 'ws',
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
  panel.render(state);
  show('launcher');
  launcher.load(await api.info());
  document.getElementById('play').focus();
}

document.getElementById('leave').addEventListener('click', leave);

async function boot() {
  if (BENCH) document.body.classList.add('bench');

  if (FIXTURE) {
    // The binder's layout with sample messages and no engine: what a screenshot of the page shows.
    youName = fixtureName;
    state = initial(youName);
    for (const message of FIXTURE.messages) state = apply(state, message);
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
      transport: TRANSPORT,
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

boot().catch((err) => {
  console.error('boot', err);
  showOverlay(String(err));
});
