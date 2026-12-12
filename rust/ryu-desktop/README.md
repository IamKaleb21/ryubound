# ryu

Boundless Black 2 in one Tauri 2 window: the launcher, the game on a WebGL2 canvas and the room's
teams beside it. No Electron, no Node, no bundler — `cargo build` compiles the backend and embeds
`frontend/` as the page, and that folder is the whole front end.

```
 ┌──────────────────────────────┐        ┌── ryu (one process) ──────────────────────────────┐
 │ frontend/index.html          │ invoke │ start_game → emu.rs: the core on its own thread    │
 │  style.css   theme variables │ ─────▶ │ stop_game  → running=false, join (the save flushes)│
 │  js/main.js  screens         │ ◀───── │ ws.rs: frames + the room's text messages           │
 │  js/game.js  WebGL2 canvas   │  ws    │ hub.rs: a mailbox one frame deep                   │
 │  js/panel.js the room        │        │ launcher/: config, ROM check, address, relay, core │
 └──────────────────────────────┘        └────────────────────────────────────────────────────┘
```

## Run

```sh
cd rust/ryu-desktop
cargo run --release            # the launcher: ROM, save, name, room, Play
```

The core has to be somewhere ryu looks: next to the binary, in `~/.local/share/ryu/`, or, in the
repository, at `tools/native/linux-x64/melondsds_libretro.so`. The ROM must be Boundless Black 2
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

## Where things live

| what | where |
| --- | --- |
| the remembered form | `~/.config/ryu/config.toml` (`$XDG_CONFIG_HOME`) |
| backups of the save, taken before each session | `~/.local/share/ryu/backups` (`$XDG_DATA_HOME`) |
| the core, installed | next to the binary in `~/.local/share/ryu/` |
| the app itself, installed | `rust/packaging/linux/install.sh` puts `ryu` in `~/.local/share/ryu/ryu`, a symlink in `~/.local/bin`, and the menu entry |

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
  no backend, so `?fixture=empty` draws the launcher as a first run looks and `?fixture=game` draws
  the game screen with the panel full of sample messages (labelled *sample data*).
- **In the app**: `cargo run --release`, then edit `frontend/` and restart. (`cargo run` embeds the
  folder at build time.)

Everything visual is decided at the top of `frontend/style.css`: the palette, the type steps, the
radii, the spacing, the widths, the shadow. No other rule holds a colour. Change `--accent`,
`--bg-top`/`--bg-bottom`, `--panel-width` or `--font` there and the whole window follows.

| file | what it holds |
| --- | --- |
| `index.html` | the two screens: `#launcher` and `#game` (canvas + `#panel`) |
| `style.css` | the theme variables, then the layout |
| `js/main.js` | boot, the screen switch, the query switches (`?fixture=`, `?bench=`, `?png=`) |
| `js/launcher.js` | the form, the native file dialog, Create room / Join, Play |
| `js/game.js` | the WebGL2 canvas, both transports, keys and touch, the numbers |
| `js/panel.js` | drawing the room: player cards, party rows, HP bars, chips |
| `js/messages.js` | the room's messages turned into that view model — pure, and tested |
| `js/api.js` | the only place the page calls the backend |
| `js/fixture.js` | the sample data those `?fixture=` screens use |

The panel's rules are tested without a window:

```sh
cd rust/ryu-desktop/frontend && node --test
```

## The messages the panel reads

The backend sends JSON text messages on the same local WebSocket that carries frames (`ws://`
messages are binary; text is JSON):

```jsonc
{"type":"me","party":[{key,species,name,nickname,level,hp,maxHp,item,isEgg,dead}],"zone":12,"place":"Pueblo Ocre","badges":3,"battle":false}
{"type":"snapshot","room":"boundless","players":{"Kesha":{…same fields…}}}
{"type":"presence","room":"boundless","online":["Kesha","Willow"]}
{"type":"status","paused":false,"speed":2,"pad":"DualSense"}
```

`status` is the whole status on every change; `snapshot` replaces the room's players, and
`presence` says who is connected.

## Layout

```
 Ryu frontend (WebKitGTK)                     Rust (one process)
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
  hands out XRGB8888 little-endian = B, G, R, X). Both DS screens are one 256×384 canvas, scaled to
  the biggest whole multiple that fits and drawn with `image-rendering: pixelated`.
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
