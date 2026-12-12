# ryu-app

The one-window launcher for Boundless Black 2: pick the ROM, pick the save (or leave it empty for a new game),
type your name, choose **Create room** (this machine hosts the relay) or **Join** (a friend's address), then
**Play**. No terminal needed.

**Teams** opens the live team page in the default browser.

The launcher remembers the ROM, the save, the name and the mode in `~/.config/ryu/config.toml`
(`$XDG_CONFIG_HOME` is respected). A backup of the save is written to `~/.local/share/ryu/backups`
before every session.

## Build and run

```bash
cargo build --release
./target/release/ryu
```

`ryu --smoke` opens the launcher, logs that the window works and closes it again — useful without a click.

`ryu --smoke-shot <file.png>` does the same but saves a PNG of this window alone (egui's own
viewport screenshot, never the desktop), for checking the layout without a screen capture.

The ROM must be Boundless Black 2 (game code `IMWE`); any other ROM is refused with a clear message.

## The emulator core

`ryu` looks for `melondsds_libretro.so` in this order:

1. next to the `ryu` binary (the installed layout; see `rust/packaging`)
2. `~/.local/share/ryu/melondsds_libretro.so`
3. `tools/native/linux-x64/melondsds_libretro.so` in the repository (development)

When hosting, the relay runs on port 7878 inside the app; the window shows the address friends type
(this machine's LAN IPv4) and a copy button.
