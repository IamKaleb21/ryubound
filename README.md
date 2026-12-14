# Ryubound

Play **Boundless Black 2** (a Black 2 / B2W2 hack) with friends.

Ryubound puts the game and the room in one window: the launcher, the emulated game on a WebGL2
canvas, and **the Binder** beside it — your trainer card, your party as sleeves, the fight on
screen, and the pages of everyone else in the room. It is a Tauri 2 desktop app whose backend is
Rust: no Electron, no Node, no bundler.

## Features

- **One window**: the launcher (ROM, save, name, Create room / Join), the game, and the Binder
  panel around it. The front end is plain HTML, CSS and ES modules, so it can be restyled without
  a build step.
- **The Binder**: trainer card, party (level, HP, types, ability, nature, moves, held item,
  fainted marks), the current place and badges, the next level cap, and the battle spread with
  move effectiveness and catch odds.
- **Play together**: one player creates a room; the app hosts a small WebSocket relay
  (`rust/ryu-relay`) and shows the address friends type. Everyone's party, place, badges and
  battle state show up on the room's pages, and friends can watch in a browser too.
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

## Build

```sh
cd rust
cargo build --release -p ryu-desktop
./target/release/ryu-desktop
```

`rust/` is a Cargo workspace (`ryu-core`, `ryu-frontend`, `ryu-relay`, `ryu-desktop`) with one
`Cargo.lock` and one `target/`; `cargo test --workspace` runs every member's tests. The
rust-anything ports (`pk5-rs`, `party5-rs`, `battle5-rs`, `battle-g5-rs`) stay outside it: each one
is built and gated on its own, and the app uses them as plain dependencies.

The core must be next to the binary, in `~/.local/share/ryubound/`, in the old
`~/.local/share/ryu/`, or — in the repository — at
`tools/native/linux-x64/melondsds_libretro.so`. The ROM must be Boundless Black 2 (game code
`IMWE`); anything else is refused with the code it found.

The relay and the front-end tests build and run on their own:

```sh
cd rust/ryu-relay && cargo run --release        # http://localhost:7878/?room=main
cd rust/ryu-desktop/frontend && node --test     # the panel and layout rules
```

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
  ryu-desktop/   the Tauri 2 app: launcher, game canvas, Binder, local WebSocket transport
  ryu-relay/     the WebSocket relay and the live teams page (embedded in the binary)
  ryu-frontend/  the libretro frontend library: SDL3 audio, input, gamepads, relay client, saves
  ryu-core/      game-state reading from the ROM and DS RAM: party, battle, progress, type chart
  pk5-rs/        Rust port of the Pokémon decryption (napi-rs)
  party5-rs/     Rust port of the Gen 5 party reader (napi-rs)
  battle5-rs/    Rust port of the Gen 5 battle-code reader (napi-rs)
  battle-g5-rs/  Rust port of the Gen 5 battle struct reader (napi-rs)
  adapter/       the TypeScript side of those ports, compared against the Rust ones
  packaging/     Linux install script, desktop entry and icon
  RULES.md       the behavior rules every Rust port must keep
shared/          souldew's JavaScript, used as the test oracle for the Rust ports
tools/           the local emulator core (gitignored, never versioned)
```

`rust/adapter/` holds the TypeScript reference for each port; `rust-anything` records the JS
oracle's behavior and diffs the Rust port against those recordings (see `rust/RULES.md` for the
rules the port must keep). `shared/` is souldew's original JavaScript (live save/RAM parsing and
game data) and is used as the oracle, not shipped as the app's code — the app runs the Rust
implementation.

## Credits

Ryubound descends from [souldew](https://github.com/souldewapp/souldew) (Nuzlocke and SoulLink
tracker with built-in emulators, GPL-3.0, Copyright (C) 2026 souldew contributors). From souldew
come:

- the JavaScript live parser and game data kept in `shared/` (Gen 5 party and battle reading,
  Gen 6/7 reading, Gen 4 saves, forms, stats, NDS helpers, move and PokéAPI data);
- the TypeScript reference in `rust/adapter/` and the Rust ports generated from it
  (`pk5-rs`, `party5-rs`, `battle5-rs`, `battle-g5-rs`, and the game-state reading in
  `ryu-core`);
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
