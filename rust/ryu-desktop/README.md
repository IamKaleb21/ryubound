# ryu-desktop — Tauri 2 spike

Boundless Black 2 inside a Tauri 2 window, drawn by the frontend on a WebGL2 canvas and fed by the
Rust backend, with the game and the numbers in the same web page. No Electron, no Node, no bundler:
`cargo build` compiles the backend and embeds this folder as the page.

This is the spike for `odd/tasks/ryu-tauri-spike.md` (S1–S5): prove that the emulator can run at the
core's own rate on its own thread while the webview only draws, and measure what that costs, over two
transports.

## How to run

```sh
cd rust/ryu-desktop

# a normal window (IPC transport by default)
cargo run --release -- \
  ../../tools/native/linux-x64/melondsds_libretro.so \
  "$HOME/Downloads/pokimon/Boundless Black 2.nds" \
  --sav "$SCRATCH/save.sav"

# the measured run: 20 s, one BENCH line, then it quits
cargo run --release -- <core.so> <rom.nds> --sav <copy.sav> --transport ipc --bench 20 --png <dir>/canvas.png
cargo run --release -- <core.so> <rom.nds> --sav <copy.sav> --transport ws  --bench 20 --png <dir>/canvas.png
```

Always point `--sav` at a **copy** of the battery save (`cp` it into a `mktemp -d` first): the backend
writes the file back as the game saves, as `ryu-frontend` does.

Options:

| flag | meaning |
| --- | --- |
| `--sav <file>` | battery save loaded at start, written back when it changes (use a copy) |
| `--transport ipc\|ws` | which video transport the page uses (default `ipc`) |
| `--bench <seconds>` | tap A every 90 frames, print a line a second, then one `BENCH` line and quit |
| `--png <file>` | let the page save its own canvas there once, ~10 s in |

Controls: arrows, X = A, Z = B, S = X, A = Y, Q = L, W = R, Enter = Start, Right Shift = Select (the
same map as `ryu-frontend`), and the mouse on the bottom screen is the touch screen.

`--png` is the only picture this spike takes, and it is the page's own game canvas
(`canvas.toDataURL`), never the desktop.

## Architecture

```
 Ryu frontend (WebKitGTK)                     Rust (one process)
 ┌──────────────────────────┐   invoke     ┌──────────────────────────────────────────┐
 │ app.js                   │ ───────────▶ │ next_frame    (IPC pull, raw bytes)      │
 │  WebGL2 canvas           │ ◀─────────── │ report_stats / set_key / set_touch       │
 │  rAF loop, 1 texture     │              │ save_png                                 │
 │  stats every 250 ms      │   binary WS  │                                          │
 │                          │ ◀─────────── │ ws.rs  ──┐                              │
 └──────────────────────────┘              │           ├─ hub: one-frame mailbox      │
                                           │ emu.rs ───┘   (Arc<Frame> + Condvar)     │
                                           │   retro-rs + melonDS DS, 59.826 fps      │
                                           │ audio: ryu-frontend's SDL queue (main)    │
                                           └──────────────────────────────────────────┘
```

- **The core owns a thread and a clock.** `emu.rs` creates the `retro-rs` emulator on its own thread
  (the crate keeps the core in a thread-local) and paces itself with the core's fps; it never looks at
  the webview. Frames go into `hub.rs`, a mailbox exactly one frame deep: publishing over a frame
  nobody took counts it as dropped, so a slow page can never make the backend queue or slow down.
- **The page only draws.** A single `requestAnimationFrame` loop counts the refresh, uploads the
  newest frame with `texSubImage2D` into one `RGBA8` texture and swaps R/B in the fragment shader
  (the core hands out XRGB8888 little-endian = B, G, R, X), so the backend does no per-frame colour
  work. Both DS screens are one 256×384 canvas, as the core draws them.
- **Transports.** `--transport` is a query switch read from the window URL:
  - `ipc` — the page calls `invoke('next_frame')`; the command returns the frame (24-byte header +
    pixels) as the raw body of its response, one round trip per frame. The `Channel` alternative is
    not used on purpose: in Tauri 2.13 a channel message over 1 KiB goes through
    `webview.eval(invoke('…fetch…'))` plus a second IPC fetch (`tauri/src/ipc/channel.rs`), i.e. an
    eval and two IPC hops per frame.
  - `ws` — `ws.rs` binds `127.0.0.1:0`, prints the URL and streams the same bytes as binary
    WebSocket messages to the first connection that presents the 128-bit token from the URL (souldew's
    shape: `web/lib/hoststream.mjs`). souldew also ACKs bytes to hold its host back; here the
    one-frame mailbox is that backpressure, and `dropped` is the number it produces.
- **Audio lives in Rust.** `ryu-frontend`'s SDL queue was opened as a reusable API
  (`AudioPlayer::open` on the main thread, with a `Send` `Pusher` for the emulator thread) instead of a
  page `AudioWorklet`: audio then never shares the transports being measured (no ~131 KB/s of PCM in
  the same channel as the frames), it plays even when the page is busy, and its underruns are counters
  instead of something someone has to listen for.
- **Input** goes back through two cheap commands: `set_key(code, down)` (the physical
  `KeyboardEvent.code` is mapped to the same SDL keycodes `ryu-frontend` maps, then through its own
  `button_mask`) and `set_touch(x, y)` in core-frame pixels, which reuses `ryu_frontend::input`'s
  screen split and ±0x7FFF scaling. Only the bottom screen produces a touch point.
- **Modules:** `frame.rs` (wire format, pure), `input.rs` (key/touch maps, pure), `stats.rs` (rates,
  CPU, the summary line, pure), `png.rs` (base64 data URL, pure), `hub.rs` (mailbox + controls),
  `emu.rs` (core thread), `ws.rs` (socket), `main.rs` (args, window, commands, once-a-second reporter).

## Measured results

Linux, Wayland, WebKitGTK 4.1 (2.54.2), i5-12450H (12 threads), `cargo build --release`, 20 s per
transport, default WebKit settings (no `WEBKIT_DISABLE_*`), audio running.

| transport | received | drawn | frame age avg / max | mailbox drops | page drops | CPU (mean) |
| --- | --- | --- | --- | --- | --- | --- |
| `ipc` (per-frame pull) | 59.8 /s | 58.9 /s | 8.3 / 18.3 ms | 0 | 18 of 1225 | 56.8 % |
| `ws` (binary WebSocket) | 59.9 /s | 59.0 /s | 7.9 / 24.6 ms | 0 | 15 of 1222 | 46.2 % |

```
BENCH transport=ipc seconds=20.4 emu_fps=60.0 received_fps=59.8 drawn_fps=58.9 age_avg_ms=8.3 age_max_ms=18.3 dropped=0 cpu_pct=56.8 audio_underruns=38 audio_silent_ms=675.4 audio_dropped=0 gl_renderer="Apple GPU"
BENCH transport=ws  seconds=20.3 emu_fps=59.0 received_fps=59.9 drawn_fps=59.0 age_avg_ms=7.9 age_max_ms=24.6 dropped=0 cpu_pct=46.2 audio_underruns=35 audio_silent_ms=696.8 audio_dropped=0 gl_renderer="Apple GPU"
```

Run-to-run spread over five 20 s runs per transport: `received` 59.8–59.9, `drawn` 58.8–59.6, mean age
7.9–9.0 ms, worst age 16.4–27.5 ms, CPU 46–59 %, `audio_silent_ms` 675–715 (see below: almost all of it
is the boot second). The WebSocket transport was cheaper than the IPC pull in every pair of runs.

How the numbers are made, and what they do and do not say:

- `received` / `drawn` / `page-dropped` are counted in the page from its first frame (the core's
  ~1.3 s boot would otherwise dilute every rate); `emu_fps` is the backend's own pacing over the last
  second; `dropped` is the mailbox replacing a frame nobody took; `cpu_pct` is the whole process from
  `/proc/self/stat` (`utime + stime`, `USER_HZ` = 100), averaged over the run.
- Frame age is the wall-clock distance from the backend's publish timestamp to the moment the page
  drew it, measured on the same machine; it includes waiting for the next `rAF`, which is why the mean
  sits at half a refresh (~8 ms) and never below it.
- The webview reports its own `rAF` at **62.9–63.5 /s** (WebKitGTK's frame clock; the first second
  reads higher because the page's `rAF` count starts before its measuring window), so `drawn` (59.x)
  tracks `received`, not `rAF`; the ~1 % of frames the page drops are two frames arriving inside
  one refresh.
- `gl.getParameter(gl.RENDERER)` and `WEBGL_debug_renderer_info` both report the masked strings
  `"Apple GPU"` / `"Apple Inc."` / `"WebGL 2.0"` — WebKit does not expose the real GPU here, so the
  renderer string is only evidence that it is a WebGL 2.0 implementation.
- Sound, judged without listening: `audio_underruns` counts callbacks that had fewer samples than
  the device asked for, and `audio_silent_ms` is how much silence they had to insert — the only thing
  that could be heard as a crackle. Both runs report ~675–697 ms, and 662–696 ms of that is the boot
  second (the window opens before the core has loaded); after it, **13 ms in 19 s** — two holes of
  ~7 ms, 0.07 % of the samples — at the 0.5 s buffer `ryu-frontend` uses. `audio_dropped` (samples
  thrown away because the queue was full) is 0 in every run, i.e. audio never ran ahead. A 1.0 s
  buffer measured one gap in 11 s, so the residue is a slow drain of the queue, not a burst.
- The default WebKit path was not slow, so the two env variants the task allows
  (`WEBKIT_DISABLE_DMABUF_RENDERER=1`, `WEBKIT_DISABLE_COMPOSITING_MODE=1`) were **not** run: there
  was nothing to rescue.
- `--png` produced a 256×384 PNG of the game canvas 10 s into each run. At that point the game is on
  its copyright screen. Decoded and compared pixel by pixel, that canvas is **identical in all
  98 304 pixels** to `ryu-frontend --headless 600 --tap a:90 --shot` (same core frame, same tap), and
  the two transports' captures are identical to each other: the page draws exactly the core's frame,
  with no colour or layout artefact of the pipeline.
- Input, end to end: a bench run presses `KeyX` from the page at 8 s; the backend's `keys 0x0100`
  column shows it reaching `Controls` one second later (`0x0100` = bit 8 = A, the same bit
  `ryu-frontend` maps `X` to) and back to `0x0000` on release. With the same tap path,
  `ryu-frontend --headless 1200 --tap a:90` reaches the "continue" screen of the save copy used here
  (Kesha, Pueblo Ocre, Medallas 0, Pokédex 20, 1:08), i.e. the taps do reach the core and the save
  was loaded.

## Verdict

**GO.** The core runs at its own 59.83 fps on its own thread and the page receives 59.8–59.9 frames a
second over both transports — nothing is lost in the pipe (0 mailbox drops in every run). The page
draws 58.8–59.6 of them: the few missing frames are frames that arrive twice inside one 63 Hz webview
refresh and overwrite each other, not frames the transport could not carry. Mean frame age is 8–9 ms
(worst 16–27 ms), far under the 50 ms bar, and sound inserts 13 ms of silence in 19 s after the boot
second with no overflow at all. Nothing here needs Electron, a Node build step or a native canvas.

The WebSocket transport is the cheaper one (46–49 % vs 56–59 % of a core, and the lower mean age) and
needs no per-frame round trip; the IPC pull is the simpler one (no port, no token, no extra
dependency) and is still comfortably at 60 fps. Either is a fine first transport for the real app.

## What the full app needs next

1. **A real page**: the stats panel and the canvas are the whole of `frontend/`; the actual app
   (souldew-style layout, themable everything, the team/zone/badges view) replaces it. The backend
   already only speaks: frames out, keys and touch in, numbers in.
2. **The state feed**: `ryu-frontend`'s `Reporter` (party, badges, zone, battle) is private and
   printed to stdout; it has to become a `Send` stream (a channel or a snapshot in `hub.rs`) so the
   page can render the team next to the game — that is the "game and stats in one window" part of S1
   the spike only proves for video.
3. **Gamepads and hotkeys**: the same map as `ryu-frontend::pad` (turbo, pause) has to come in over
   the page's key/command path, plus SDL gamepad polling behind a command.
4. **Save and ROM policy**: the spike takes `--sav`; the app needs the launcher's save/backup flow
   (`ryu_frontend::sram` is public now, `backup` included).
5. **Packaging**: `bundle.active` is off and `cargo build` is enough today; shipping needs
   `tauri-build` bundling, an icon set, and a decision on where `tools/native/*` lives.
6. **Audio latency**: the SDL queue is 0.5 s to stay robust; a real app wants a smaller queue with a
   jitter buffer, or the page route, decided by ear with the game running.

## Spike limits

- One page, one connection, one transport at a time: the mailbox is shared, so running both
  transports at once would halve each one's frames (and invalidate both numbers).
- The window is created from Rust with the transport in the URL; there is no settings UI.
- `--bench` taps A every 90 frames with the frontend's own `a:90` timing: at 10 s the game is still
  on its copyright screen (the reference frontend shows the same frame), and by 20 s the taps have
  reached the save's "continue" screen. A human at the keyboard is the only input link the bench
  cannot exercise; the page's own synthetic `KeyX` covers the rest.
- The ROM is never copied into the repository; `--sav` is always a scratch copy.

## Reused from `ryu-frontend`

Three things had to become public, and one bug was found (with a test that fails on the old code):

- `pub mod input` and `pub mod sram` — the key map, the touch mapping, the save loader/writer.
- `AudioPlayer` / `Pusher` / `AudioStats` / `AudioCounters` — the SDL queue split into an owner (main
  thread, as SDL requires) and a `Send` writer for the emulator thread, plus underrun counters.
- `push_into` used to let one push larger than the cap leave the queue over the cap; now it keeps the
  newest `max_queued` samples and counts the rest as dropped.
