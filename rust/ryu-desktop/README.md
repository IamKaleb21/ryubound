# Ryubound

Boundless Black 2 in one Tauri 2 window: the launcher, the game on a WebGL2 canvas and the binder
beside it — your trainer card, your party as sleeves, the fight on screen and the room's pages. No Electron, no Node, no bundler — `cargo build` compiles the backend and embeds
`frontend/` as the page, and that folder is the whole front end.

```
 ┌──────────────────────────────┐        ┌── Ryubound (one process) ──────────────────────────────┐
 │ frontend/index.html          │ invoke │ start_game → emu/: the core on its own thread      │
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
cargo run --release -- <core.so> <rom.nds> --sav <copy.sav> --bench 20 --png <dir>/canvas.png
```

| flag | meaning |
| --- | --- |
| `--sav <file>` | battery save loaded at start, written back when it changes (use a copy) |
| `--bench <seconds>` | tap A every 90 frames, print a line a second, then one `BENCH` line and quit |
| `--png <file>` | let the page save its own canvas there once, ~10 s in |
| `--script <file>` | hold buttons over frame ranges (see [Headless and control](#headless-and-control)) |
| `--load-state <file>` | start from this savestate instead of the game's save |

Controls: arrows move, X = A, Z = B, S = X, A = Y, Q = L, W = R, Enter = Start, Right Shift =
Select, the mouse on the bottom screen is the touch screen, and a gamepad uses souldew's defaults
(A right, B bottom, X top, Y left; LT/ZL pauses, RT/ZR steps the speed).

Layout: F2 opens the screens menu, F3 steps through the layouts, F4 swaps the two screens,
F1 (or Tab) shows and hides the binder. See [Screen layouts](#screen-layouts).

## Headless and control

`--headless` runs the emulator without a window, the webview or an audio device. It keeps the old
command-line frontend's shape (`<core.so> <rom.nds>` followed by options) and adds `--headless`:

```sh
cargo run --release -- --headless <core.so> <rom.nds> [--sav <file>] [--backup-dir <dir>] \
  [--control <socket>] [--script <file>] [--load-state <file>]
```

| flag | meaning |
| --- | --- |
| `--headless` | run without a window; needs the core and the ROM |
| `--sav <file>` | load this battery save before the first frame and write it back while it changes and on exit (use a copy) |
| `--backup-dir <dir>` | before loading, copy `--sav` to `<dir>/<save stem>-<YYYYmmdd-HHMMSS>.sav` (UTC), keeping the newest 10 backups per save; off when omitted |
| `--control <socket>` | answer control commands on this Unix socket instead of running free |
| `--script <file>` | hold buttons over frame ranges, one step per line (see below); without `--control` the run ends at the script's last frame (300 frames when there is no script) |
| `--load-state <file>` | load this savestate after the core starts |

### Closed-loop control driver

With `--control <socket>`, the session stays paused between commands, so a person or an agent can
look at the game (a PNG) and decide the next input from what it sees instead of replaying a blind
script. Each command is one line on the Unix socket and gets one JSON line back; `ryu-ctl` is the
small client (it prints the reply untouched and exits 1 when the reply says `"ok": false`):

```sh
ryu-desktop --headless <core.so> <rom.nds> --sav copy.sav --control /tmp/ryu.sock &
ryu-ctl /tmp/ryu.sock step 600 a
ryu-ctl /tmp/ryu.sock tap a
ryu-ctl /tmp/ryu.sock shot /tmp/frame.png
ryu-ctl /tmp/ryu.sock state
ryu-ctl /tmp/ryu.sock ram /tmp/ram.bin
ryu-ctl /tmp/ryu.sock quit
```

| command | effect |
| --- | --- |
| `step <frames> [buttons…]` | hold the buttons for N emulated frames (`step 30 left+a`); no button is a plain run |
| `tap <button>` | 6 frames held, 10 released |
| `shot <png path>` | the game frame as a PNG (never a desktop screenshot) |
| `state` | contract v2's `me` JSON, read now (see [The messages the binder reads](#the-messages-the-binder-reads)) |
| `ram <path>` | DS main RAM (4 MB from `0x02000000`) |
| `peek <addr> <len>` | `len` bytes (1–4096) of main RAM from a hex address, answered as `hex` |
| `poke <addr> <hex>` | write those bytes (up to 4096) into main RAM; both stay inside `0x02000000..0x02400000` |
| `save-state <path>` | `retro_serialize` the whole console |
| `load-state <path>` | `retro_unserialize` it back |
| `frame` | the frame count |
| `ghost <zone> <x> <y> <facing> <sprite>` | feed a fake friend position to the shared world's ghost driver (`sprite` 239/240, `facing` 0 up, 1 down, 2 left, 3 right) |
| `quit` | write the battery save and stop |

The control socket is a Unix socket: on Windows the `ryu-ctl` binary prints an error and exits
non-zero. `shot` writes its PNG with a dependency-free encoder, and `--script` takes the same lines
as the windowed mode:

```text
# get past the title screen, then walk down for a second
1-1500   a@90
1600-1660 down
```

`<button>@<n>` taps the button for 6 frames every `n` frames inside the range instead of holding
it; `a`, `b`, `x`, `y`, `l`, `r`, `start`, `select`, `up`, `down`, `left` and `right` are accepted,
`#` starts a comment and blank lines are ignored.

### Save safety

With `--sav`, the battery save is treated as the player's real save:

* **Backup first.** With `--backup-dir`, the file is copied to
  `<dir>/<stem>-<YYYYmmdd-HHMMSS>.sav` (UTC timestamp) before it is loaded, and only the newest 10
  backups of that save are kept. The copy is itself written atomically.
* **Written while playing.** Every ~5 s of emulated frames (the core's fps × 5) the emulator
  compares the core's save memory with what it last wrote and writes only if they differ.
* **Written on exit.** The same check runs at the end, so quitting a session that never saved
  leaves the file untouched.
* **Atomic writes.** The bytes go to `<save>.tmp` in the same directory, are flushed to disk
  (`fsync`), and the file is then renamed over the save, so a crash never leaves a half-written
  save. A failed write removes its `.tmp`.

The Ryubound app passes `~/.local/share/ryubound/backups` as the backup dir.

## Where things live

| what | where |
| --- | --- |
| the remembered form | `~/.config/ryubound/config.toml` (`$XDG_CONFIG_HOME`) |
| backups of the save, taken before each session | `~/.local/share/ryubound/backups` (`$XDG_DATA_HOME`) |
| the log | `~/.local/state/ryubound/ryubound.log` (`$XDG_STATE_HOME`) |
| the trade journal | `~/.local/share/ryubound/trades.jsonl` (`$XDG_DATA_HOME`) |
| the cached ghost-patched ROM | `~/.cache/ryubound/rom/<sha256 of the source ROM>-6.nds` (`$XDG_CACHE_HOME`) |
| the core, installed | next to the binary in `~/.local/share/ryubound/` (the old `~/.local/share/ryu/` is still checked) |
| the app itself, installed | `rust/packaging/linux/install.sh` puts `ryubound` in `~/.local/share/ryubound/ryubound`, a symlink in `~/.local/bin`, the menu entry `ryubound.desktop` and its icon |

On the first start with no Ryubound config, `~/.config/ryu/config.toml` (the old name) is copied
to `~/.config/ryubound/config.toml`; the old file is left in place and is no longer read after
that. Backups taken by the old name stay in `~/.local/share/ryu/backups` — they are never moved or
deleted; new backups go to `~/.local/share/ryubound/backups`.

`config.toml` is one `key = value` per line, unset paths left out:

```toml
rom = "/games/Boundless Black 2.nds"
sav = "/games/Boundless Black 2.sav"
name = "Kesha"
room = "K7Q2M9X4RT8P"
host = true
join = ""
```

`room` is the room code both players type; it is left out when it is the default `boundless`, so
older config files keep loading with that room. The launcher trims and validates it (3 to 32
letters, digits, `-` or `_`); **Generate** makes a random 12-character code from an unambiguous
alphabet, and the code is sent in `hello` and used in the room page URL.
`host = true` means "Create room": the app hosts the relay on `0.0.0.0:7878` and shows the address
friends type. `host = false` means "Join" and `join` holds their address (`192.168.1.5`,
`host:port`, a full `ws://…/ws`, or `wss://ryubound.imkaleb.dpdns.org` for the public relay, which
defaults to port 443). `shared_world = false` turns the shared world off for new
sessions (it is on by default; the key is left out when true, so older config files keep loading
with it on). The game always talks to the relay over `ws://127.0.0.1:7878/ws`
when it hosts, so a session is the same code either way. The relay's own page (a browser tab,
`http://<address>:7878/?room=<code>` or `https://ryubound.imkaleb.dpdns.org/?room=<code>`) shows
the same teams.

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
| `js/launcher.js`, `js/room.js` | the form, the native file dialog, room code, Create room / Join, Play |
| `js/game.js` | the WebGL2 canvas (one quad per screen), the frame socket, keys and touch, the numbers |
| `js/layout.js` | where each screen goes and what a click on it means — pure, and tested |
| `js/settings.js` | the layout menu: the popover, its controls, its keys |
| `js/panel.js` | drawing the binder: trainer card, sleeves, the battle spread, room pages |
| `js/messages.js` | the messages turned into that view model — pure, and tested |
| `js/trades.js`, `js/battle.js` | the Binder's trade and PvP battle reducers — pure, tested |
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
{"type":"world","on":true,"available":true,"shown":["ana"]}
{"type":"battle","battle":{"id":"b1","role":"inviter","partner":"ana","phase":"waiting",
  "error":"Your friend left.","hint":"Your friend left — choose a move to leave the battle"}}
{"type":"battles","battles":[...]}                             // once when the page connects
```

`status` is the whole status on every change; `snapshot` replaces the room's players, and
`presence` says who is connected. `world` is the shared world status on every change: `on` is
whether it is active for this session (the switch is on and the patched ROM loaded), `available`
whether the patched ROM could be built and loaded, and `shown` the friends currently rendered on
this map. A field the backend does not send is *unknown*: the page omits it
or prints **?** / **—**, and never fills it in. v1 messages (no `cap`, no `fight`, no per-mon v2
fields) still draw: the missing parts simply say nothing.

## Shared world

Every session patches a cached copy of the ROM so the game itself spawns six hidden ghost NPCs
(three friend slots, male and female protagonist sprites) in every zone; the source ROM is never
modified. The patched image is **for DS mode only**: it moves NTR content, so the DSi extended
header digests/hashes no longer match (the DSi data regions themselves are preserved). It lives at
`$XDG_CACHE_HOME/ryubound/rom/<sha256 of the source ROM>-6.nds` (written atomically with a SHA-256
sidecar; reused only when the sidecar matches the file's full hash and the ARM9/ARM7 bytes still
match the source). All reads of tables, names, places and trade validation still use the source
ROM. If patching fails, the session starts with the source ROM and the shared world is disabled
(`world` status `available:false`).

* **Positions.** While the in-field signal holds (the trade safe-state rule), the local player at
  `0x02280C40` and its object's sprite are read and sent over the relay as contract L15
  `pos` messages: changed positions at most every 8 frames, and an unchanged position is repeated
  as a heartbeat every ~2 seconds so stationary friends do not expire. Incoming relay `pos`
  broadcasts go to the ghost driver; a `pos` whose `player` equals this session's own relay name
  is ignored (the relay only excludes the sender's connection, so another window of the same name
  or a viewer can echo it back). A friend's ghost expires after ~10 s of silence, or immediately
  when relay `presence` no longer lists them.
* **Ghosts.** Recent friends get a stable slot 0–2 (sorted by name when free; a 4th is logged and
  not shown). Each slot uses the ghost entry whose sprite matches the friend's; a live ghost object
  is found by **uid AND the slot's sprite** (`+0x0C` and `+0x10`), never by uid alone (the follower
  shares the old `0xF0` id). In the field the driver writes only the live ghost object's facing
  words (`+0x1C/+0x1E/+0x20`) and 16.16 world position (`+0x48`/`+0x50`), never its grid
  (`+0x40/+0x42/+0x44`, which stays at the sentinel tile), and re-finds the array entry every
  frame. On the same zone the ghost glides toward the friend at one tile per 16 frames and snaps
  beyond ~4 tiles; otherwise and for unused slots it sits at the sentinel (off-screen). When the
  field gate fails nothing is written (ghosts stay at the sentinel until the next field/map load).
  **Known limits:** the first map after Continue shows no ghosts until a map change (Continue
  restores the saved object snapshot, which holds no ghost entries), and the data-only ghosts
  glide without leg animation (they face the friend's direction but do not cycle walking frames).
* **Save cleaning.** At session start, after a successful backup (and only when a backup directory
  is configured), the `.sav` is cleaned on a copy with `ryu_core::world::save::clean_ghosts` and
  written back atomically only when records were removed from either copy and the result
  validates; a failed backup, absent backup directory, or invalid save leaves the file untouched
  and is reported. After every in-game save, once the battery save settles (the same `SaveGate`
  window as the trade check), the core's save RAM is cleaned the same way and flushed through
  `sram::Saver`; every final flush (quit, session stop/exit, headless exit) cleans the core's save
  RAM first and flushes the game's bytes unchanged if the clean cannot validate. Cleaning runs
  before the trade settle check; it never touches the party/boxes regions the trade check reads.
* **Switch.** `set_shared_world {on: bool}` (Tauri command) flips the running session; `world`
  status messages report the change.

## Trades

Two players in the same room can trade one party Pokémon each from the Binder. The page queues the
commands below on the Tauri side; they reach the emulator thread, which owns the game's RAM and the
trade engine.

| Tauri command | arguments | answer |
| --- | --- | --- |
| `trade_offer` | `{to: String, slot: u8}` | `{id}`: offer party slot 0-5 to player `to` |
| `trade_answer` | `{id, slot: Option<u8>}` | `Some(slot)` accepts giving that slot back; `None` declines |
| `trade_confirm` | `{id}` | the proposer accepts the partner's answer |
| `trade_cancel` | `{id}` | cancels a trade that has not written to RAM yet |

The page gets JSON text messages on the frame socket (same path as `me`/`snapshot`):

```jsonc
{"type":"trade","trade":{"id":"t1","role":"proposer","partner":"ana",
  "phase":"answered","give":{...},"get":{...},"error":"...","via":"game"}}  // error/via optional
{"type":"trades","trades":[...]}                               // once when the page connects
```

Phases are `offered`, `answered`, `confirmed`, `written`, `saved`, `declined`, `cancelled` and
`failed`. `give` and `get` are viewer-relative for both roles: `give` is the Pokémon THIS player
gives and `get` is the one THIS player receives (proposer `offered`: own mon / `null`; partner
`offered`: `null` / proposer's mon; both set from `answered` on). A `<mon>` is the same object as an
entry of `me.party` plus `slot` (0-5). `via` is an optional field: `"game"` marks a trade started
in the field by talking to a friend's ghost (it is sent on the relay `offer` too, so both pages see
it); absent for a Binder trade, which keeps its old shape.

### In-game trades (talking to a friend's ghost)

The game's own trade screens drive the exchange; step 1's protocol, journal, two-phase commit and
executor are unchanged and remain the source of truth for the bytes.

* **Trigger.** While the shared world is on, in the field (the trade safe-state field gate and a
  named zone), with a friend's ghost drawn by the driver, pressing A facing the tile where that
  ghost is drawn (the ghost object's fixed world position rounded to its tile; exactly one ghost in
  front) pokes that ghost's grid (`+0x40/+0x44` `u32`) to the tile and its script id (`+0x18`
  `u16`) to `TRADE_SCRIPT_ID = 10250` **before that frame runs**. The next frame, once the active
  `ScriptWork` (found by magic `0x0003643F` and script id `10250`) is standing in RAM, the grid is
  put back to the sentinel `(200, 200)` (and if no `ScriptWork` appears within 30 frames, the grid
  is restored as a safety net). Nothing else is written: no other object, and never the grid except
  this one-frame poke + restore.
* **Script bridge.** The ROM script (L13) calls `CallPokemonSelect(0, VAR_PICKED=0x8010,
  VAR_SLOT=0x8020, 0)`, ends if `VAR_PICKED` is 0, then loops every 15 frames waiting for
  `VAR_GO = 0x8021`: `1` calls `FieldTradeStart(24, VAR_SLOT)` and ends, `2` ends. Local variables
  are read at `ScriptWork + 0x7C + 2*(id - 0x8000)`. When the player picks slot S for friend F:
  if F has an open in-game offer to us (`via: "game"`, role partner, `offered`) we answer it with
  S; otherwise we send our own offer with S. When both have picked, the proposer's confirm is
  automatic (both made an explicit choice on the game's screens), then step 1's data exchange,
  `prepared` and `committed` run unchanged. `VAR_GO=1` is written only after the durable journal
  record reaches `committed`. Declining, cancelling, a failed trade (including step 1's 30 s
  no-progress timeout), the friend leaving the room, or the in-game wait timeout
  (`WAIT_TIMEOUT_FRAMES = 7200`, ~120 s without progress) writes `VAR_GO=2` and cancels the trade
  before prepare through step 1's cancel path. While the script waits on `VAR_GO` the game locks
  input; the Binder's Cancel button is the only way out.
* **Received Pokémon.** After `VAR_GO=1`, main RAM is scanned every frame for 320-ish frames
  (`SCAN_FRAMES = 340`; the display latches at ~326 frames) for 220-byte windows that decrypt as
  Gen 5 PK5 with a valid checksum to the offer record's species and trainer-id low 16 bits (record
  24 from the **source** ROM's `/a/1/6/3` through `ryu_core::world::link`; patched ROM image
  cache format version 6). The primary party range (`ptr + 0x197F8`) and shadow party range
  (`ptr + 0x5FC1C`, six slots each) are excluded. Every match is overwritten with the friend's
  exact 220 committed bytes from the journal, but only once the same 220 bytes were seen on an
  earlier emulated frame (the game builds its copy over several frames; a repeated frame, e.g.
  while paused, does not count). The game's trade starts (`VAR_GO = 1`) only after
  the commit is durable on disk and acknowledged. The game keeps updating the party for a moment
  after its script ends, so the slot is judged only once it holds the received bytes or has stayed
  unchanged for `SLOT_SETTLE_FRAMES` = 120 emulated frames (~2 s; repeated frames do not advance
  the wait). Then, if the chosen party slot
  equals the received bytes the journal is marked `written` through the existing journal/engine
  path; otherwise the trade falls back to step 1's executor raw write of that slot behind the same
  safe-state gate, journal checks and read-back — but only over what this trade left there: the
  given Pokémon, or the game's own offer Pokémon with a PID the scan saw in this animation (or,
  when it saw none, a PID that was not in the party when the trade started). Any other Pokémon in
  the slot blocks the trade instead of being overwritten.
* **Page.** In-game trades use the existing `trade`/`trades` events plus `via: "game"` and show a
  hint instead of the Binder picker: `Talk to <friend> on the map to choose your Pokémon` for the
  partner of an open game offer, and `Waiting for <friend> to choose…` while waiting; Cancel is
  shown until `confirmed` and calls `trade_cancel` (which the bridge turns into `VAR_GO=2`).

App-to-app messages travel over the relay's addressed `to`/`from` messages in the body
`{"trade":{"kind":...}}`: `offer{give,pid}`, `answer{give,pid}` or `answer{decline:true}`,
`confirm`, `data{bytes}` (the 220-byte raw encrypted slot as 440 hex digits), `done`, `cancel`,
`ack{of}` (`of` is the kind being acknowledged), and `status{id}` with the answer
`status{id,state:"prepared"|"committed"|"aborted"|"unknown"}`. Every message is resent every 2 s until the next
step or an ack; duplicates are ignored by `(id, kind)`; a trade with no progress for 30 s fails.
`confirmed` means both raw slots crossed and were acknowledged; `done` is sent after the RAM write.
Received bytes must decrypt with a valid checksum (through `ryu-core`'s `party5` reader) and carry
the announced PID.

## Link battles (PvP)

Talk to a friend's ghost and choose `Combatir` in the game's own link menu (script `10250`):
the game's real IR battle runs byte-identically over Ryubound's relay.

* **Menu and script variables.** The patched script 10250 is the link menu (`Intercambiar` = 1,
  `Combatir` = 2, B cancels). Its local variables are `VAR_CHOICE 0x8022`, `VAR_PICKED 0x8010`,
  `VAR_SLOT 0x8020` and `VAR_GO 0x8021` at `ScriptWork + 0x7C + 2*(id - 0x8000)`. The trade
  bridge reads `VAR_CHOICE`: only `CHOICE_TRADE` (1) runs the trade flow; `CHOICE_BATTLE` (2)
  hands the waiting script to the battle runtime; B (`0xFFFE`) ends the script as before. The
  menu/wait texts are the extra entries appended to `/a/0/0/3` file 208 (ids from the patch
  report). The ROM cache format is version 6.
* **Invite and accept.** Choosing `Combatir` sends a relay battle `invite` to the friend and
  shows the game's waiting message. The friend accepts either with the Binder's invite card
  (`Accept` / `Decline`) or by talking to the inviter's ghost and choosing `Combatir` (talking +
  `Combatir` while that friend has an open invite to us = accept). Decline/cancel/B and a friend
  leaving the room close the waiting script with `VAR_GO=2`. Choosing `Combatir` on *another*
  friend's ghost while an invite is open releases that script (`VAR_GO=2`) and keeps the invite.
  A peer `Decline`/`Cancel` received in Preparing ends it like a local cancel (`VAR_GO=2` for a
  waiting script, MAC restore, page).
* **Start.** Both sides exchange `ready`; the script side sets `VAR_GO=1` (the script halts
  within a few frames) and, once `ScriptWork` is gone and the field gate (`safe_to_write`) holds,
  pushes the `CallIRC` event through the field TCB hook stub. A Binder-accepting side pushes the
  same event when its field gate opens. Pre-event writes happen only in the field: the mailbox
  stubs (`stub3`, vendored byte-pinned from the spike), data and rings, local/peer net ids
  (inviter = netId 0/server, accepter = 1), a distinct MAC derived from this player's name in
  both MAC words (`0x023FFCF4` and `0x02141A16`), and the event-push hook (`stub4d`) in the
  callback slot of the field-map task, found by walking the field TCB manager's list
  (`0x02234D50`) for the callback `0x02180955` — the field rebuilds its tasks after a battle, so
  the slot is never assumed. If the task is not found, nothing is written and the battle is
  cancelled. The slot is never restored. Preparing has a deadline (`PREPARE_TIMEOUT_FRAMES` = 1800
  frames, ~30 s): on expiry the app sends `cancel`, ends a waiting script with `VAR_GO=2`,
  restores the MAC and shows `failed` (`Could not start the battle in time.`); if the event was
  already pushed the card also hints to tap ATRÁS on the touch screen when the game still shows
  its infrared wait (B/A do nothing there).
* **Install.** When the L23 conditions hold (overlay manager entries 31 and 174 active, pNet
  with `pDevTable == 0x02176640`, `_pNetState` at `NetState_IrcConnect`, `NetIwSystem` state 0,
  `sNetSystem` non-null) the app writes the fake IR table `0x02176640` (callbacks/replies/voids
  as in the spike, `isEnded` TRUE and `setDisconnectError` void), pokes `NetIwSystem+0x109 = 0x0D`
  and patches overlay 12's `setPartyLv50` at `0x021503C0` to `70 47` so the battle keeps the
  players' real levels. Nothing is written outside those addresses and the script variables.
* **Packets and end.** Every frame new OUT-ring packets go to the friend as battle `pkt` relay
  messages (`seq` + 100-byte hex); received packets are delivered into the IN ring in sequence
  order (the stub's `IN_SEQ` protocol), never more than its 16 slots have room for (`IN_SEQ -
  IN_READ`); the rest waits for the game's next poll. If the game overwrites OUT packets before
  they are read, the link is ended as lost. When the game leaves the link (`isEnded` path back to the
  field — `pNet` and `sNetSystem` gone for 30 frames; `NetIwSystem` is freed right after
  negotiation and is not a signal) the app sends `end` and restores the original MAC bytes. Every
  terminal exit from Preparing and the link restores the MAC (a no-op when nothing was captured),
  and the runtime restores a captured MAC whenever a session becomes inactive as a safety net. A
  friend leaving the room (presence expires after ~10 s), a gap in the peer's packet sequence for
  ~5 s (a packet lost on a relay reconnect), no peer packet for ~3 min during the link (a last
  resort), or the page's `Cancel` raises the table's `isError` so the
  game shows its connection error and returns to the field. `isError` is written only while the
  fake table is still ours (overlay 31 active and its send entry still the stub), so the game's
  own table is never touched after overlay 31 unloads. The relay client writes at most 256 queued
  messages per turn so reads get a turn under a backlog, and after a failed write it stops
  draining the queue (the newest State stays for reconnect; a queued Direct waits for the offline
  drain).
* **App-to-app messages.** Over the relay's `to`/`from` envelopes the body is
  `{"battle":{"kind":...,"id":...}}` with kinds `invite`, `accept`, `decline`, `cancel`,
  `ready`, `pkt{seq,hex}` and `end`. The relay forwards the body unchanged.
* **Binder.** The new `battle`/`battles` page events carry one card: an incoming invite with
  `Accept` / `Decline`, a waiting or in-battle status with `Cancel`, and on a loss the exact hint
  `Your friend left — choose a move to leave the battle`. Tauri commands: `battle_accept {id}`,
  `battle_decline {id}`, `battle_cancel {id}`.
* **What changes in the save (L30).** The battle runs on copies of the parties, so party
  Pokémon, HP, status and exp are unchanged (the party block stays intact). Only RAM changes
  until a normal in-game save: JOIN_AVENUE gains the IR visitor, RECORDS gains battles played
  (and IR battles/wins/losses and faint counters only when the battle completes normally — a
  lost link never counts a win/loss), and MISC records the met trainer. The EventIRC path never
  starts a save itself; the save file is unchanged unless the player saves.
* **Limits.** Single battles only; real levels instead of the game's Lv50 rule; ATRÁS on the
  wait screen is touch-only (the app's `Cancel` uses `isError`); link battles have no command
  time limit, so when the friend is lost while the move menu is open the game only reacts after
  a move is chosen — the Binder shows the move-menu hint meanwhile; Windows is untested.

### Safety: journal, prepared trades, stable writes, enforcement

**Trust model.** The relay names players by the `hello` they choose: there is no account or
authentication, so a trade assumes trusted friends in the same room. Any client can claim any name
and send arbitrary trade bodies; the receiver still validates every raw slot (checksum, announced
PID), enforces its own safe-state gate, reservation and cancel rules, and refuses a received PID
that is already in its party.

**Reservations.** A Pokémon offered in an open trade cannot be offered or given in another one. The
journal keeps that promise across restarts: a journaled trade that is not saved or aborted still
reserves the Pokémon it gives (by PID), so it cannot be offered to a third player before the first
trade finishes.

Before any RAM write the trade is durably recorded in `$XDG_DATA_HOME/ryubound/trades.jsonl` (one
JSON line per event; the latest line per `id` wins), fsynced after every append. The journal is
read as bytes line by line: a non-newline-terminated final line that is invalid UTF-8 or
unparseable is dropped (a valid one gets its newline repaired) before the next append; any other
bad line is reported and skipped without blocking the rest.

```json
{"id":"t1","partner":"ana","slot":0,"given_pid":286331153,"given_bytes":"...",
 "received_pid":286331154,"received_bytes":"...","phase":"prepared",
 "received_slot":2,"role":"proposer",
 "save":{"path":"/games/copy.sav","tid":1264,"sid":21239,"name":"Kaehre"}}
```

Phases in the journal are `pending` (legacy), `prepared` (I durably hold the partner's data,
recorded before the data ack), `committed` (the partner acked my data, so it is prepared too; the
only phase a RAM write or enforcement may act on), `aborted` (the partner was not prepared),
`written` (RAM verified) and `saved` (the flushed battery save holds the trade and settled). Entries are bound to a save identity: the save file path plus the trainer
block's name, TID and SID (`ptr+0x19DF4`, `ptr+0x19E04`, `ptr+0x19E06`), and only entries of the
running save are enforced or restored. Legacy entries from the earlier stopgap (empty `name`) still
match by path and TID/SID. Trade ids are random 128-bit values; a replayed offer for an id already
terminal or journaled never enters as a new trade, and a journaled id with different contents is
refused.

**Two-phase commit.** On receiving the partner's valid `data`, a side first journals `prepared`
(both raw slots, both PIDs, both slots, partner, trade id and save identity) and fsyncs it, and
only then sends the data `ack`. When that side later receives the partner's ack of its own data
(which the partner sends only after preparing), it journals `committed` durably before anything is
written. Enforcement and every RAM write act only on `committed` (or already `written`) entries;
nothing writes while a trade is in doubt. While a `prepared` entry is not `committed` — after a
restart, or whenever the partner's ack is missing — the app sends `status{id}` until answered and
surfaces `Waiting for <partner> to finish the trade` in the trade's existing `error` field. The
partner answers from its engine/journal: `prepared` or `committed` makes the requester journal
`committed` and proceed; `aborted` or `unknown` makes it journal `aborted`, and a partner that has
the id aborts its own record too (it can only be unknown/not-prepared there, never committed).
Every side answers `status`, replays of `data` and `ack` for ids already in its journal from the
journal; replayed `data` for a committed id is answered with an ack and not processed again. After
`prepared`, `cancel` is refused by both the command and incoming messages. Before prepare, cancel
and timeout work as before. While a trade is open (`offered` through `prepared`), its offered
slot/PID cannot be offered or answered in another trade; incoming `data` for a PID already in the
receiver's party fails that trade before prepare. An `ack`, `status` or any trade message is
accepted only from the trade's partner.

A safe state is a **stable in-field state** (Boundless Black 2 / `IMWE` only; any other game code
refuses to write): the overlay-80 32-byte signature stands at `0x021EA860`, the battle flag is off,
the zone at `ptr+0x5232C+0x30` is named by the ROM's zone table, and no menu is open (X-menu byte at
`0x02233B0C` is not `0x16`, overlay-165 party-menu signature absent at `0x02199A00`, overlay-142
bag signature absent at `0x021998C0`). That state must hold continuously for `STABLE_FRAMES` = 180
emulated frames (~3 s at 59.8 fps; `trade/enforce.rs`). Both confirmed writes and enforcement use
the same gate. The executor writes only into the primary party slot (`ptr + slots_offset + slot *
220`, never the shadow copy), only if that slot still holds the offered PID, only when the durable
`committed` record matches, and verifies the bytes read back before marking the journal `written`;
the reporter is told to `forget` its cache so the page shows the new team. At write time the
received PID is checked again: if a Pokémon with that PID is already in the party, nothing is
written, the entry stays `committed` and the existing `error` field asks the player to resolve the
duplicate; enforcement retries later.

While any `committed` or `written` journal entry for this save is not `saved`, enforcement checks
every `ENFORCE_EVERY_FRAMES` = 120 emulated frames (~2 s) in a stable overworld (skipping a trade
the protocol is still finishing): if the party holds the given PID and not the received PID, it
re-applies the received bytes at the slot holding the given PID and marks the entry `written`. It
is idempotent and keeps running, so a later game load that overwrites the primary party is healed
again; a party that already holds the received PID, or holds neither PID, is never touched. After a
battery-save write, the app reads the `.sav` bytes `Saver` just flushed and checks the canonical
body against its mirror at `+0xC5000` on both the party region (capacity/count/slots at `0x18E00`)
and the boxes region (`0x400..0x18400`): disagreeing bodies mean the save is not settled yet and
are waited on. It looks for the received
PID (little-endian `u32` at offset 0) and the given PID in the canonical party (`count` at
`0x18E04`, slots `0x18E08 + i*220`) and boxes (`0x400 + box*0x1000 + slot*136`, 24×30), skipping
all-zero PID+checksum empty records. Entries with the received PID present and the given PID in
neither are candidates for `saved`; the save must then settle for `SAVE_SETTLE_FRAMES` = 360
emulated frames (~6 s, longer than `Saver`'s ~5 s periodic check) with no further battery-save
write, and the check is repeated against the flushed save at settle time. If another battery-save
write arrives the window restarts. On exit no settle frames remain, so an entry can stay `written`
until a later session.

At session start, once the game settles in the overworld, the Binder is sent a `trade` event for
the journal entries of this save: a committed/written entry shows the save reminder again (or
`failed` with an `error` asking the player to put the given Pokémon back when it is missing, or
asking to resolve a duplicate when the received PID is already in the party); a prepared entry in
doubt is published with the `Waiting for <partner> to finish the trade` error; saved, aborted and
pending entries are not shown. No page contract change is needed: these use the existing `trade`
event and its existing `error` field.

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
 └──────────────────────────┘   + JSON     │ emu/   ┘  retro-rs, melonDS DS, 59.826 fps│
                                           │ audio: emu's SDL queue (main)             │
                                           └──────────────────────────────────────────┘
```

- **The core owns a thread and a clock.** `emu/mod.rs` creates the `retro-rs` emulator on its own thread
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
- **Audio lives in Rust.** `emu::audio`'s SDL queue is opened on the main thread and the emulator
  thread only holds a `Pusher`; audio never shares the frame socket being measured and its underruns
  are counters instead of something to listen for.

## Measured

The spike measured two ways of moving frames on Linux, 20 s each, `cargo build --release`, audio
running, default WebKit settings. They tied on frame rate; `ws` used less CPU, and Tauri's raw IPC
is the slower path on Windows' WebView2 for payloads this size, so `ws` is the only transport left
(`--bench` still prints the numbers, to measure it on Windows):

| transport | received | drawn | frame age avg / max | mailbox drops | CPU (mean) |
| --- | --- | --- | --- | --- | --- |
| `ipc` (per-frame pull) | 59.8 /s | 58.9 /s | 8.3 / 18.3 ms | 0 | 56.8 % |
| `ws` (binary WebSocket) | 59.9 /s | 59.0 /s | 7.9 / 24.6 ms | 0 | 46.2 % |

Sound: 13 ms of inserted silence in 19 s after the boot second, no overflow. See
`odd/tasks/ryu-tauri-spike.md` for how each number is made.
