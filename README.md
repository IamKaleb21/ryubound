# Ryubound

Play **Boundless Black 2** (a Black 2 / B2W2 hack) with friends.

Ryubound puts the game and the room in one window: the launcher, the emulated game on a WebGL2
canvas, and **the Binder** beside it — your trainer card, your party as sleeves, the fight on
screen, and the pages of everyone else in the room. It is a Tauri 2 desktop app whose backend is
Rust: no Electron, no Node, no bundler.

## Features

- **One window**: the launcher (ROM, save, name, room code, Create room / Join), the game, and the
  Binder panel around it. The front end is plain HTML, CSS and ES modules, so it can be restyled
  without a build step.
- **The Binder**: trainer card, party (level, HP, types, ability, nature, moves, held item,
  fainted marks), the current place and badges, the next level cap, and the battle spread with
  move effectiveness and catch odds.
- **Play together**: both players enter the same room code (Generate makes a random one) and either
  join a friend's room over the internet at `wss://ryubound.imkaleb.dpdns.org`, or one player picks
  Create room so the app hosts a small WebSocket relay (`rust/ryu-relay`) on the local network and
  shows the address friends type. Everyone's party, place, badges and battle state show up on the
  room's pages, and friends can watch in a browser too. The relay never lists rooms; without the
  code nobody can see or join a room (deploy notes: `rust/ryu-relay/deploy/README.md`).
- **Save safety**: a timestamped copy of the `.sav` is written before every session, and the save
  is written back atomically while playing and on exit.
- **Display options**: vertical, horizontal or hybrid screen layouts, integer scaling, filtering,
  rotation, and where the Binder sits; the choice is remembered.
- **Honest data**: everything shown is read from the ROM and the emulator's RAM. Anything that
  cannot be read stays unknown (shown as `?` or `—`, or left out) and is never filled with a guess.

## Install on Linux

Requirements: a Rust toolchain (edition 2024), Tauri 2's system dependencies (WebKitGTK and what it
needs), SDL3 (≥ 3.2), and the **melonDS DS libretro core**, `melondsds_libretro.so`.

The core is the one used by [JesseTG/melonds-ds](https://github.com/JesseTG/melonds-ds) on GitHub
(GPL-3): take `melondsds_libretro.so` from its GitHub releases, or build it from that project. It
is not part of this repository.

From the repository root:

```sh
rust/packaging/linux/install.sh /path/to/melondsds_libretro.so
```

The installer builds the release app and installs, for the current user:

- `~/.local/share/ryubound/ryubound` (the app) and `melondsds_libretro.so` beside it
- `~/.local/bin/ryubound` (a symlink)
- the menu entry `~/.local/share/applications/ryubound.desktop` and its icon

Files from an old `ryu` install are removed only when they belong to it (the old `ryu` launcher
symlink, menu entry and icon); the old `~/.local/share/ryu/backups` are never touched.

## Install on Windows

A GitHub Actions workflow builds a Windows x64 zip (`.github/workflows/windows.yml`, on pushes
to `feat/windows` and from **Actions → Windows build → Run workflow**):

1. Open the repository's **Actions** tab, open the latest **Windows build** run and download the
   `ryubound-windows-x64` artifact (`ryubound-windows-x64.zip`).
2. Unzip it and keep `Ryubound.exe`, `SDL3.dll` and `melondsds_libretro.dll` together in the
   same folder.
3. Run `Ryubound.exe`. Windows 10 and 11 already include the WebView2 runtime the window uses; on
   older Windows, install it from
   <https://developer.microsoft.com/microsoft-edge/webview2/>.
4. On the launcher pick your Boundless Black 2 ROM (`.nds`) and your save (`.sav`), or **New
   game**; enter your name and the room code (Generate makes one to share), choose Create room or
   Join (the public relay is `wss://ryubound.imkaleb.dpdns.org`), and press **Play**.

The zip contains no ROM, BIOS, save or user data. The emulator core
(`melondsds_libretro.dll`, from the [JesseTG/melonds-ds](https://github.com/JesseTG/melonds-ds)
`v1.4.0` Windows x86_64 release) and `SDL3.dll` (SDL3 3.4.22) are downloaded by the workflow;
`LICENSE`, `THIRD_PARTY_NOTICES.md` and their license files ship beside them.

On Windows Ryubound stores its files under `%APPDATA%` and `%LOCALAPPDATA%`:

| what | where |
| --- | --- |
| the remembered form | `%APPDATA%\ryubound\config.toml` |
| backups of the save, taken before each session | `%LOCALAPPDATA%\ryubound\backups` |
| the trade journal | `%LOCALAPPDATA%\ryubound\trades.jsonl` |
| the cached patched ROM | `%LOCALAPPDATA%\ryubound\rom` |
| the log | `%LOCALAPPDATA%\ryubound\ryubound.log` |
| the core, if not beside the exe | `%LOCALAPPDATA%\ryubound\melondsds_libretro.dll` |

`XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_STATE_HOME` still override these
locations on every platform when set. The `ryu-ctl` client and the `--control` Unix socket are
Unix-only; on Windows they report that they are not supported. To build locally on Windows, put
the Rust toolchain in place, set `SDL3_LIB_DIR` to the `lib\x64` folder from
`SDL3-devel-3.4.22-VC.zip` and run `cargo build --release -p ryu-desktop` in `rust/`.

## Build

```sh
cd rust
cargo build --release -p ryu-desktop
./target/release/ryu-desktop
```

`rust/` is a Cargo workspace of three crates (`ryu-core`, `ryu-relay`, `ryu-desktop`) with one
`Cargo.lock` and one `target/`; `cargo test --workspace` runs every member's tests, including the
replay of the cases recorded from souldew's original readers.

The core must be next to the binary, in `~/.local/share/ryubound/`, in the old
`~/.local/share/ryu/`, or — in the repository — at
`tools/native/linux-x64/melondsds_libretro.so`. The ROM must be Boundless Black 2 (game code
`IMWE`); anything else is refused with the code it found.

The relay and the front-end tests build and run on their own:

```sh
cd rust/ryu-relay && cargo run --release        # http://localhost:7878/?room=main
cd rust/ryu-desktop/frontend && node --test     # the room code, panel and layout rules
```

The relay's limits and room-code behaviour are documented in `rust/ryu-relay/README.md`; the
Dockerfile, compose file and VPS notes are in `rust/ryu-relay/deploy/`.

The direct spike mode skips the launcher:

```sh
./target/release/ryu-desktop <core.so> <rom.nds> --sav <copy.sav> --bench 20
```

### Where things live

| what | where |
| --- | --- |
| the remembered form | `~/.config/ryubound/config.toml` (`$XDG_CONFIG_HOME`) |
| backups of the save, taken before each session | `~/.local/share/ryubound/backups` (`$XDG_DATA_HOME`) |
| the log | `~/.local/state/ryubound/ryubound.log` (`$XDG_STATE_HOME`) |
| the core, installed | next to the binary in `~/.local/share/ryubound/` (the old `~/.local/share/ryu/` is still checked) |

On the first start with no Ryubound config, `~/.config/ryu/config.toml` (from the old name) is
copied to `~/.config/ryubound/config.toml`. The old file is left in place and ignored after that.
Old backups stay where they were, in `~/.local/share/ryu/backups` — they are never moved or
deleted; new backups go to `~/.local/share/ryubound/backups`.

## Controls

| DS button | Keyboard |
| --- | --- |
| D-pad | Arrow keys |
| A | `X` |
| B | `Z` |
| X | `S` |
| Y | `A` |
| L | `Q` |
| R | `W` |
| Start | `Enter` |
| Select | `Right Shift` |
| Touch | click or drag the bottom screen |

A gamepad uses souldew's defaults (A on the right button, B bottom, X top, Y left).

Hotkeys:

- `T` steps the fast-forward speed 1× → 2× → 3× → 4× → 1×.
- `P` pauses and resumes the game.
- `F1` (or `Tab`) shows and hides the Binder.
- `F2` opens the Screens menu (layout, sizing, gap, swap, whole pixels, filtering, rotation,
  Binder side); `F3` cycles layouts and `F4` swaps the two screens. `Esc` closes the menu.

The screen-layout details and the panel's message contract are in
[`rust/ryu-desktop/README.md`](rust/ryu-desktop/README.md).

## Repository layout

```
rust/
  ryu-desktop/   the Tauri 2 app: launcher, game canvas, Binder, the libretro host (audio,
                 input, gamepads, saves, relay client) and the headless control driver
  ryu-relay/     the WebSocket relay and the live teams page (embedded in the binary)
  ryu-core/      game-state reading from the ROM and DS RAM: party, battle, progress, type chart;
                 no I/O. `src/port/` holds the Gen 5 readers ported from souldew, and
                 `tests/cases/` the cases recorded from the originals, replayed by `cargo test`
  packaging/     Linux install script, desktop entry and icon
  RULES.md       the behavior rules the ported readers must keep
tools/           the local emulator core (gitignored, never versioned)
```

The Gen 5 readers in `ryu-core/src/port/` were generated from souldew's JavaScript with
rust-anything and checked against recordings of the originals. Those recordings stay as the
regression suite; the JavaScript and the TypeScript adapters are in the history up to commit
377951e.

## Credits

Ryubound descends from [souldew](https://github.com/souldewapp/souldew) (Nuzlocke and SoulLink
tracker with built-in emulators, GPL-3.0, Copyright (C) 2026 souldew contributors). From souldew
come:

- the Gen 5 party and battle readers in `rust/ryu-core/src/port/`, ported from souldew's
  JavaScript live parser, and the rest of the game-state reading in `ryu-core` derived from it
  (ROM names, types, places, type chart, catch rate, level caps);
- the move and PokéAPI data in `rust/ryu-core/data/source/`;
- conventions adopted from its player: the gamepad mapping defaults, turbo and pause steps, and
  the save-backup approach.

Ryubound is a derivative work distributed under the same license.

See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) for third-party notices.

## License

Ryubound is free software: you can redistribute it and/or modify it under the terms of the GNU
General Public License as published by the Free Software Foundation, either version 3 of the
License, or (at your option) any later version. See [`LICENSE`](LICENSE) for the full text
(GPL-3.0).

## Legal

- **No ROMs or BIOS.** Ryubound does not include, download or distribute any game ROM, BIOS,
  firmware, save or savestate. You bring your own legally obtained Boundless Black 2 ROM and save.
- **Sprites are not bundled.** Pokémon sprites are fetched at runtime from PokeAPI's public
  sprite tree; nothing is stored in the repository or the binary.
- Pokémon and Nintendo DS are trademarks of their respective owners. Ryubound is an unofficial
  fan project and is not affiliated with, sponsored by or endorsed by them.
