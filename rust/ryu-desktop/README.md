# Ryubound

Boundless Black 2 in one Tauri 2 window: the launcher, the game on a WebGL2 canvas and the binder
beside it — your trainer card, your party as sleeves, the fight on screen and the room's pages. No Electron, no Node, no bundler — `cargo build` compiles the backend and embeds
`frontend/` as the page, and that folder is the whole front end.

```
 ┌──────────────────────────────┐        ┌── Ryubound (one process) ──────────────────────────────┐
 │ frontend/index.html          │ invoke │ start_game → emu.rs: the core on its own thread    │
 │  style.css   theme variables │ ─────▶ │ stop_game  → running=false, join (the save flushes)│
 │  js/main.js  screens         │ ◀───── │ ws.rs: frames + the room's text messages           │
 │  js/game.js  WebGL2 canvas   │  ws    │ hub.rs: a mailbox one frame deep                   │
 │  js/panel.js the binder      │        │ launcher/: config, ROM check, address, relay, core │
 └──────────────────────────────┘        └────────────────────────────────────────────────────┘
```

## Run

```sh
cd rust/ryu-desktop
cargo run --release            # the launcher: ROM, save, name, room, Play
```

The core has to be somewhere Ryubound looks: next to the binary, in `~/.local/share/ryubound/`,
in the old `~/.local/share/ryu/`, or, in the repository, at
`tools/native/linux-x64/melondsds_libretro.so`. The ROM must be Boundless Black 2
(game code `IMWE`); anything else is refused with the code it found.

The spike's measured mode still works and skips the launcher:

```sh
cargo run --release -- <core.so> <rom.nds> --sav <copy.sav> --transport ws --bench 20 --png <dir>/canvas.png
```

| flag | meaning |
| --- | --- |
| `--sav <file>` | battery save loaded at start, written back when it changes (use a copy) |
| `--transport ipc\|ws` | how the page takes frames (default `ipc`; the app uses `ws`) |
| `--bench <seconds>` | tap A every 90 frames, print a line a second, then one `BENCH` line and quit |
| `--png <file>` | let the page save its own canvas there once, ~10 s in |

Controls: arrows move, X = A, Z = B, S = X, A = Y, Q = L, W = R, Enter = Start, Right Shift =
Select, the mouse on the bottom screen is the touch screen, and a gamepad uses souldew's defaults
(A right, B bottom, X top, Y left; LT/ZL pauses, RT/ZR steps the speed).

Layout: F2 opens the screens menu, F3 steps through the layouts, F4 swaps the two screens,
F1 (or Tab) shows and hides the binder. See [Screen layouts](#screen-layouts).

## Where things live

| what | where |
| --- | --- |
| the remembered form | `~/.config/ryubound/config.toml` (`$XDG_CONFIG_HOME`) |
| backups of the save, taken before each session | `~/.local/share/ryubound/backups` (`$XDG_DATA_HOME`) |
| the log | `~/.local/state/ryubound/ryubound.log` (`$XDG_STATE_HOME`) |
| the core, installed | next to the binary in `~/.local/share/ryubound/` (the old `~/.local/share/ryu/` is still checked) |
| the app itself, installed | `rust/packaging/linux/install.sh` puts `ryubound` in `~/.local/share/ryubound/ryubound`, a symlink in `~/.local/bin`, the menu entry `ryubound.desktop` and its icon |

On the first start with no Ryubound config, `~/.config/ryu/config.toml` (the old name) is copied
to `~/.config/ryubound/config.toml`; the old file is left in place and is no longer read after
that. Backups taken by the old name stay in `~/.local/share/ryu/backups` — they are never moved or
deleted; new backups go to `~/.local/share/ryubound/backups`.

`config.toml` is the same TOML the egui launcher wrote — one `key = value` per line, unset paths
left out:

```toml
rom = "/games/Boundless Black 2.nds"
sav = "/games/Boundless Black 2.sav"
name = "Kesha"
host = true
join = ""
```

`host = true` means "Create room": the app hosts the relay on `0.0.0.0:7878` and shows the address
friends type. `host = false` means "Join" and `join` holds their address (`192.168.1.5`,
`host:port`, or a full `ws://…/ws`). The game always talks to the relay over `ws://127.0.0.1:7878/ws`
when it hosts, so a session is the same code either way. The relay's own page (a browser tab,
`http://<address>:7878/?room=boundless`) shows the same teams.

## Restyle the front

The page is plain HTML, CSS and ES modules; nothing is compiled. Two ways to work on it:

- **In a browser**: open `rust/ryu-desktop/frontend/index.html` directly. Without the app there is
  no backend, so `?fixture=empty` draws the launcher as a first run looks, `?fixture=world` draws
  the binder in the overworld and `?fixture=battle` draws a wild encounter (`?fixture=game` still
  opens the battle page). All three are labelled *sample data*.

  A `file://` page needs `--allow-file-access-from-files` for its ES modules to load in Chromium,
  which is how the layout screenshots are taken:

  ```sh
  chrome-headless-shell --headless --allow-file-access-from-files \
    --window-size=1920,1080 --virtual-time-budget=6000 --screenshot=out.png \
    "file://$PWD/rust/ryu-desktop/frontend/index.html?mode=game&fixture=battle"
  ```
- **In the app**: `cargo run --release`, then edit `frontend/` and restart. (`cargo run` embeds the
  folder at build time.)

Everything visual is decided at the top of `frontend/style.css`: the palette (`--ground`, `--panel`,
`--card`, `--line`, `--ink`, `--dim`, `--faint`, `--gold`), the eighteen `--type-*` colours, the
three type stacks (`--ui`, `--disp`, `--mono`), the text steps, the radii, the spacing,
`--panel-width` and the shadow. No other rule holds a colour. Change one there and the whole window
follows.

| file | what it holds |
| --- | --- |
| `index.html` | the two screens: `#launcher` and `#game` (canvas + `#panel`) |
| `style.css` | the theme variables, then the layout |
| `js/main.js` | boot, the screen switch, the layout hotkeys, the query switches (`?fixture=`, `?bench=`, `?png=`, `?layout=…`) |
| `js/launcher.js` | the form, the native file dialog, Create room / Join, Play |
| `js/game.js` | the WebGL2 canvas (one quad per screen), both transports, keys and touch, the numbers |
| `js/layout.js` | where each screen goes and what a click on it means — pure, and tested |
| `js/settings.js` | the layout menu: the popover, its controls, its keys |
| `js/panel.js` | drawing the binder: trainer card, sleeves, the battle spread, room pages |
| `js/messages.js` | the messages turned into that view model — pure, and tested |
| `js/types.js` | the Gen 6+ type chart, effectiveness and "?" for unknown types — pure, tested |
| `js/sprites.js` | runtime sprites by dex number: icons, then HOME, cached, initials on failure |
| `js/api.js` | the only place the page calls the backend |
| `js/fixture.js` | the sample data those `?fixture=` screens use |

The panel's rules and the layout maths are tested without a window:

```sh
cd rust/ryu-desktop/frontend && node --test
```

## Screen layouts

The two screens are not welded together: each is drawn as its own quad cut from the 256×384 frame,
so any arrangement is still two draws. The options follow melonDS, and every one of them is in the
**Screens** popover (the Layout button in the binder's header, or F2):

| option | choices | default |
| --- | --- | --- |
| Layout | vertical, horizontal, hybrid (one large + the small one beside it), top only, bottom only | vertical |
| Sizing | even, emphasize top, emphasize bottom (which screen gets the larger cell; in hybrid, the large slot) | even |
| Gap | 0–96 px between the screens | 0 |
| Swap screens | exchange the two screens' places | off |
| Whole pixels | integer scaling; off fills the stage while keeping 4:3 | on |
| Filtering | sharp (nearest) or smooth (linear) | sharp |
| Rotation | 0°, 90°, 180°, 270° — the whole arrangement turns | 0° |
| Binder | right, left, hidden (the game fills the window) | right |

The choice is remembered in `localStorage` under `ryu.layout.v1` and restored on the next run.
Touch is mapped through the same maths in every arrangement: `layout.js#hitTest` answers the DS
bottom-screen point (0..255, 0..191) for a pointer, or null when the pointer is on the top screen,
in the gap, or outside — and `js/game.js` sends that as the core's frame point (+192 for the bottom
half). Hotkeys: F2 menu, F3 next layout, F4 swap, F1/Tab the binder, Esc closes the menu; they do
not collide with any game key.

For a picture of a layout (headless shell has no WebGL2, so the page draws the two rects with the
top and bottom labelled — never a desktop screenshot):

```sh
chrome-headless-shell --allow-file-access-from-files --no-sandbox \
  --window-size=1920,1080 --virtual-time-budget=6000 --screenshot=horizontal.png \
  "file://$PWD/frontend/index.html?fixture=world&layout=horizontal&gap=16"
```

`?layout=`, `?swap=`, `?sizing=`, `?gap=`, `?rotation=`, `?integer=`, `?filter=` and `?panel=` apply
for that visit only and are not written back; `?menu=1` opens the popover for the picture.

## The messages the binder reads

The backend sends JSON text messages on the same local WebSocket that carries frames (`ws://`
messages are binary; text is JSON). Contract v2 (odd/tasks/ryu-binder.md):

```jsonc
{"type":"me",
 "party":[{key,species,name,nickname,level,hp,maxHp,item,isEgg,dead,
           gender:"M"|"F"|null,shiny:false,status:"PSN"|null,
           types:["Grass","Poison"],ability:"Overgrow",nature:"Modest",
           moves:[{name,type,power,category:"physical"}]}],
 "zone":443,"place":"Ruta 19","badges":0,"battle":true,
 "cap":{"boss":"Cheren","level":13},
 "fight":null|{kind:"wild"|"trainer","active":[1],
   foes:[{species,name,level,gender,shiny,hp,maxHp,status,types,moves}],
   "catch":39}}
{"type":"snapshot","room":"boundless","players":{"nando":{…same fields…}}}
{"type":"presence","room":"boundless","online":["imkaleb21","nando"]}
{"type":"status","paused":false,"speed":2,"pad":"DualSense"}
```

`status` is the whole status on every change; `snapshot` replaces the room's players, and
`presence` says who is connected. A field the backend does not send is *unknown*: the page omits it
or prints **?** / **—**, and never fills it in. v1 messages (no `cap`, no `fight`, no per-mon v2
fields) still draw: the missing parts simply say nothing.

Sprites are fetched at runtime by National Dex number from PokeAPI's public sprite tree
(`raw.githubusercontent.com/PokeAPI/sprites`): generation-vii icons up to #807, then the HOME
renders, one probe per sprite cached in memory, initials chips when nothing loads. Nothing is
bundled. `tauri.conf.json` sets `security.csp: null`, so the webview allows that host already; a
CSP that ever gets added must carry `img-src https://raw.githubusercontent.com`.

## Layout

```
 Ryubound frontend (WebKitGTK)                Rust (one process)
 ┌──────────────────────────┐   invoke     ┌──────────────────────────────────────────┐
 │ index.html + js/         │ ───────────▶ │ start_game / stop_game / set_key / set_touch │
 │  WebGL2 canvas, panel    │ ◀─────────── │ launcher_info / check_rom / remember      │
 │  rAF loop, 1 texture     │   binary ws  │ ws.rs ─┐                                  │
 │  panel from JSON         │ ◀─────────── │        ├─ hub: one-frame mailbox          │
 └──────────────────────────┘   + JSON     │ emu.rs ┘  retro-rs, melonDS DS, 59.826 fps│
                                           │ audio: ryu-frontend's SDL queue (main)    │
                                           └──────────────────────────────────────────┘
```

- **The core owns a thread and a clock.** `emu.rs` creates the `retro-rs` emulator on its own thread
  and paces itself with the core's fps; it never looks at the webview. Frames go into `hub.rs`, a
  mailbox exactly one frame deep: publishing over a frame nobody took counts it as dropped, so a
  slow page can never make the backend queue or slow down.
- **The page only draws.** One `requestAnimationFrame` loop counts the refresh, uploads the newest
  frame with `texSubImage2D` into one `RGBA8` texture and swaps R/B in the fragment shader (the core
  hands out XRGB8888 little-endian = B, G, R, X). Each DS screen is a quad sampling its own half of
  that texture, placed wherever `layout.js` says; the canvas fills the stage and the arrangement is
  centred in it.
- **Play and Launcher are two commands.** `start_game` validates the form, hosts the relay when the
  form says so (bound before anything starts, so a busy port is reported), then starts the core
  thread and the socket; `stop_game` sets `running = false` and joins the thread, which is what
  writes the battery save.
- **Audio lives in Rust.** `ryu-frontend`'s SDL queue is opened on the main thread and the emulator
  thread only holds a `Pusher`; audio never shares the transport being measured and its underruns
  are counters instead of something to listen for.

## Measured

20 s per transport, `cargo build --release`, audio running, default WebKit settings:

| transport | received | drawn | frame age avg / max | mailbox drops | CPU (mean) |
| --- | --- | --- | --- | --- | --- |
| `ipc` (per-frame pull) | 59.8 /s | 58.9 /s | 8.3 / 18.3 ms | 0 | 56.8 % |
| `ws` (binary WebSocket) | 59.9 /s | 59.0 /s | 7.9 / 24.6 ms | 0 | 46.2 % |

Sound: 13 ms of inserted silence in 19 s after the boot second, no overflow. See
`odd/tasks/ryu-tauri-spike.md` for how each number is made.
