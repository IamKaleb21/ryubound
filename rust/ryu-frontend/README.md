# ryu-frontend

A minimal libretro frontend for **Boundless Black 2** (a Black 2 / B2W2 hack).
It is the first spike of `ryu`: it proves that an unmodified melonDS DS core can
be driven from Rust, that the keyboard/touch/gamepad input mapping works, and that
the B2W2 party block can be read out of the emulator's RAM without any game-specific
hooks in the core.

Rust: `retro-rs` (libretro host) + `sdl3` (window, audio, input, gamepads).

## Build

```sh
cargo build --release
```

System SDL3 (≥ 3.2) must be installed; the crate links it dynamically.
The crate is a member of the `rust/` workspace, so the binary lands in `rust/target/` (gitignored).

## Run

```sh
../target/release/ryu-frontend <core.so> <rom.nds>
```

Example with the local core and a ROM kept outside the repo:

```sh
../target/release/ryu-frontend \
  ../../tools/native/linux-x64/melondsds_libretro.so \
  "$HOME/Downloads/Boundless Black 2.nds"
```

Headless (no window, no audio; useful in CI or over SSH):

```sh
../target/release/ryu-frontend <core.so> <rom.nds> --headless 600
```

If the window cannot be created the binary prints the SDL error and falls back
to 300 headless frames, so the RAM dump still gets exercised.

### Options

| Option | Effect |
| --- | --- |
| `--sav <file>` | Load this battery save into the core before the first frame and write it back while it changes and on exit (like RetroArch's `.srm`). A missing file starts without a save. |
| `--backup-dir <dir>` | Before loading, copy `--sav` to `<dir>/<save stem>-<YYYYmmdd-HHMMSS>.sav` (UTC), keeping the newest 10 backups per save. Off when omitted. |
| `--headless <frames>` | Run that many frames with no window or audio. |
| `--tap <button>:<frames>` | Headless only: press `a`, `b`, `x`, `y`, `l`, `r`, `start`, `select`, `up`, `down`, `left` or `right` for 6 frames every N frames, to get past the title screen and menus. |
| `--shot <file.ppm>` | Write the last frame as a binary PPM at the end. |
| `--dump-ram <file>` | Write DS main RAM (4 MB from `0x02000000`) at the end. |
| `--relay <url>` | Send the team, zone and badges to a `ryu-relay` (`ws://host:7878/ws`, or `wss://` behind a TLS proxy such as a Cloudflare tunnel) from a background thread; reconnects on its own. |
| `--room <id>` | Room on the relay (default `boundless`). |
| `--player <name>` | Name shown on the page (default `$USER`). |
| `--hex` | Also print the raw 220-byte party slots in hex. |
| `--script <file>` | Headless only: hold buttons over frame ranges, one step per line: `<from>-<to> <button>[+<button>...]`, `<button>@<n>` taps every n frames, `#` comments. Example: `1-2600 a@90` then `3000-3400 down` walks out of a Pokémon Center. |

Play together: one player runs `ryu-relay`, everyone starts the frontend with
`--relay ws://<that host>:7878/ws --player <name>`, and the page at
`http://<that host>:7878/?room=boundless` shows every team live.

Smoke test against a real save (use a copy: the save is written back on exit):

```sh
cp "my game.sav" /tmp/test.sav
../target/release/ryu-frontend <core.so> <rom.nds> --sav /tmp/test.sav \
  --headless 3000 --tap a:90 --shot /tmp/last.ppm
```

### Save safety

With `--sav`, the battery save is treated as the player's real save:

* **Backup first.** With `--backup-dir`, the file is copied to
  `<dir>/<stem>-<YYYYmmdd-HHMMSS>.sav` (UTC timestamp) before it is loaded, and
  only the newest 10 backups of that save are kept. The copy is itself written
  atomically.
* **Written while playing.** Every ~5 s of emulated frames (the core's fps × 5)
  the frontend compares the core's save memory with what it last wrote and
  writes only if they differ.
* **Written on exit.** The same check runs at the end, so quitting a session
  that never saved leaves the file untouched.
* **Atomic writes.** The bytes go to `<save>.tmp` in the same directory, are
  flushed to disk (`fsync`), and the file is then renamed over the save, so a
  crash never leaves a half-written save. A failed write removes its `.tmp`.

The Ryubound app passes `~/.local/share/ryubound/backups` as the backup dir.

The build is a debug build by default; melonDS DS runs much slower unoptimized,
so use `--release` for playable speed.

## Key map

| DS button | Key          |
| --------- | ------------ |
| D-pad     | Arrow keys   |
| A         | `X`          |
| B         | `Z`          |
| X         | `S`          |
| Y         | `A`          |
| L         | `Q`          |
| R         | `W`          |
| Start     | `Enter`      |
| Select    | `Right Shift`|
| Turbo     | `T`          |
| Pause     | `P`          |

`Escape` quits. `T` and `P` are hotkeys, not DS buttons: `T` steps the
fast-forward speed 1× → 2× → 3× → 4× → 1×, and `P` stops and resumes emulation
(see [Controllers](#controllers) for why those two).

Holding the left mouse button over the **bottom screen** sends a
touch at that position (libretro pointer coordinates, `-0x7fff..0x7fff`).

Both DS screens are shown as the core lays them out (256×384, top over bottom),
scaled 2× into the window. Audio is streamed from the core's samples through a
bounded queue, and an audio clock (`clock::Clock`) steers the queue's fill to a
target by resampling the stream ±0.5%: the core's rate drifts a little from the
device's, and a queue left to drift either starves (a hole) or grows (a click).
A slow audio device never throttles emulation.

## Controllers

Plug a pad in and play: SDL gamepads are picked up at start and hot-plugged
while the game runs, and the first suitable one plays. A device that is not a
controller — a USB microphone with buttons, a headset — never takes the game
over (`pad::pick`, ported from souldew's `pickPad`).

Buttons are mapped **by position**, never by the letter printed on them, so a
Switch pad, an Xbox pad and a generic pad all put DS `A` under the right thumb.
This is souldew's default `nintendo` preset (`web/lib/controls.mjs`,
`PAD_PRESETS`): "where the buttons sit on a Game Boy Advance / DS: A right,
B bottom, X top, Y left".

| DS     | Pad button (SDL position)     | Printed as                |
| ------ | ----------------------------- | ------------------------- |
| A      | East (right face button)      | A (Xbox) / ○ / A (Switch) |
| B      | South (bottom face button)    | A (Xbox) / ✕ / B (Switch) |
| X      | North (top face button)       | Y (Xbox) / △ / X (Switch) |
| Y      | West (left face button)       | X (Xbox) / □ / Y (Switch) |
| L / R  | Left / right shoulder         | LB / RB, L1 / R1, L / R   |
| Start  | Start                         | Menu / Options / +        |
| Select | Back                          | View / Create / −         |
| D-pad  | D-pad, and the **left stick** |                           |

The left stick drives the d-pad past half its travel — the deadzone souldew
uses (`lx < -0.5` / `lx > 0.5`) — so both directions work and a diagonal holds
two of them.

Hotkeys, on the same defaults as souldew (`PAD_HOTKEY_DEFAULTS`):

| Action | Pad                     | Keyboard |
| ------ | ----------------------- | -------- |
| Turbo  | Right trigger (ZR / RT) | `T`      |
| Pause  | Left trigger (ZL / LT)  | `P`      |
| Pause  | Guide / Home — always   |          |

`turbo` is souldew's `turbo` action, not "fast-forward while held": each press
steps the speed 1× → 2× → 3× → 4× → 1× (`play.mjs`: "the next step up, after
the highest back to 1×"), and the emulator runs that many frames per displayed
one. Sound is muted while paused and while fast-forwarding, as RetroArch's
fast-forward is. Pause stops stepping frames while the window keeps drawing and
answering; `P` or the left trigger resumes. Both states show in the window
title. There is no rebinding UI: these are only the defaults souldew ships.

## Team read-out

At start the frontend reads the species table and names from the ROM
(`ryu-core::names`), so a hack's own numbering decodes. Every ~2 seconds it
reads the team through `ryu-core` (decryption, clones and confirmed faints
ported from souldew; a confirmed faint stays dead after healing) and prints:

```text
[team f240] zone 443 badges 0 | #1 Luke Lv11 33/33, #824 webito Lv7 22/22
```

With `--hex` it also prints the raw block:

```text
[ram f240] src=memory_map ptr=0x02239CC4 count=3
[ram f240] slot0=<440 hex chars>
... one line per slot, six slots
```

* `ptr` is the `u32` at `0x02000024` (the B2W2 save-block pointer).
* `count` is the `u32` at `ptr + 0x19724` (party count).
* `slotN` is the raw 220-byte party record at `ptr + 0x19728 + N * 220`,
  lowercase hex with no separators.
* Boundless Black 2 (ROM game code `IMWE`, read from the `.nds` header) keeps
  the party block 0xD0 bytes later: count at `ptr + 0x197F4`, slots at
  `ptr + 0x197F8`. The game code and the chosen offset are printed on stderr at
  start. Found by scanning a live RAM dump for checksummed party blocks.

The block is read through the core's libretro memory map (`memory_ref`), and the
printed `src=` says which path was used: `memory_map`, or `system_ram` when the
core does not expose DS main RAM in its map (index 0 of `system_ram_ref()` is
then treated as `0x02000000`).

A pointer outside `0x02000000..0x02400000`, or one whose whole party block does
not fit in main RAM, is printed and skipped instead of read.

## Layout

| File            | Contents                                                     |
| --------------- | ------------------------------------------------------------ |
| `src/lib.rs`    | `run(Args)`: window/audio/input loops, args                     |
| `src/main.rs`   | thin CLI: parse args, call `ryu_frontend::run`                 |
| `src/clock.rs`  | audio clock: queue-fill resampler (±0.5%) (unit-tested)        |
| `src/report.rs` | `Reporter`: team/zone/badges/battle read out of the game      |
| `src/sram.rs`   | battery save: backups, atomic periodic/exit writes (unit-tested) |
| `src/input.rs`  | keyboard → joypad map, mouse → pointer map (unit-tested)      |
| `src/pad.rs`    | gamepad → joypad map, left stick → d-pad, hotkeys, device choice (unit-tested) |
| `src/net.rs`    | relay client: sends the team, forwards the room's snapshot/presence (unit-tested) |
| `src/ram.rs`    | DS address math, pointer validation, party dump (unit-tested) |

```sh
cargo test
```

License: GPL-3.0-or-later.
