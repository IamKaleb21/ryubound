# Third-party notices

Ryubound is distributed under the GNU General Public License v3.0 or later (GPL-3.0-or-later);
see `LICENSE`. It is a derivative work of souldew and includes or depends on the following
third-party works.

## souldew

- Project: souldew — Nuzlocke and SoulLink tracker with built-in emulators
  (https://github.com/souldewapp/souldew)
- Copyright: Copyright (C) 2026 souldew contributors
- License: GNU General Public License v3.0 or later (GPL-3.0-or-later)

What came from souldew:

- `rust/ryu-core/src/port/` — Rust ports of souldew's Gen 5 party and battle readers (its
  JavaScript live parser, via rust-anything), and the game-state reading in `rust/ryu-core/`
  derived from souldew's code.
- `rust/ryu-core/tests/cases/` — cases recorded from souldew's original readers, replayed as
  regression tests.
- `rust/ryu-core/data/source/` — souldew's bundled move and PokéAPI data (see PokeAPI below).
- Earlier revisions of this repository (up to commit 377951e) also carried souldew's JavaScript
  and the TypeScript adapters the ports were checked against.
- Conventions adopted from souldew's player: the gamepad mapping defaults, turbo and pause steps,
  and the save-backup approach.

The full license text is in `LICENSE` (it carries souldew's copyright notice as the origin of
this work).

## melonDS DS libretro core

- Project: melonDS DS (JesseTG/melonds-ds on GitHub)
- License: GNU General Public License v3.0 (GPL-3)
- Distribution: **not included in this repository**. The core (`melondsds_libretro.so`) is
  installed beside the app by the user (or by `rust/packaging/linux/install.sh` from a path the
  user supplies). Get it from the project's GitHub releases or build it from that project.

## PokeAPI

- Project: PokeAPI (https://pokeapi.co)
- Data license: BSD-3-Clause; Pokémon sprites and names belong to their respective owners.
- Usage: move data is kept in `rust/ryu-core/data/source/` and embedded through
  `rust/ryu-core/data/*.txt`; sprites are **fetched at runtime** from PokeAPI's
  public sprite tree by National Dex number and are never bundled with or stored in the
  application.

## rust-anything

- Project: rust-anything
- License: MIT
- Usage: development tooling that generated the Rust ports in `rust/ryu-core/src/port/` and
  recorded the cases in `rust/ryu-core/tests/cases/`. It is not part of the build or the runtime.

## Trademarks and game data

- No ROMs, BIOS, firmware, saves or savestates are included or distributed.
- Pokémon and Nintendo DS are trademarks of their respective owners (Nintendo / Creatures Inc. /
  GAME FREAK inc.). Ryubound is an unofficial fan project and is not affiliated with, sponsored
  by or endorsed by them.
