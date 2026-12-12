//! ryu-desktop, the spike: Boundless Black 2 on a WebGL2 canvas inside a Tauri 2 window, fed by the
//! Rust backend, with the game and the numbers in the same web page.
//!
//! ```text
//! ryu-desktop <core.so> <rom.nds> [--sav <file>] [--transport ipc|ws] [--bench <secs>] [--png <path>]
//! ```
//!
//! The window opens at `--transport` (a query switch: `ipc` = a per-frame custom-protocol pull,
//! `ws` = a binary WebSocket on loopback). `--bench` taps A every 90 frames, prints a line every
//! second, and after `<secs>` prints one `BENCH` summary line and quits. `--png` lets the page save
//! its own canvas to that file once, instead of any desktop screenshot.

mod emu;
mod frame;
mod hub;
mod input;
mod png;
mod stats;
mod ws;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::ipc::Response;
use tauri::{Manager, State};

use hub::{Controls, Hub};
use stats::{BenchLine, Report};

/// The DS core's sample rate. SDL wants its audio opened on the main thread, before the core has
/// loaded and reported anything, so the spike opens it at the rate this core always reports.
const SAMPLE_RATE: f64 = 32728.0;

/// Seconds of stereo samples the audio thread may hold: slack for a busy webview before it plays
/// silence (0.5 s is what `ryu-frontend` keeps; a miss shows up as an `audio_underruns` tick).
const AUDIO_QUEUE_SECS: f64 = 0.5;

/// The queue length in samples at [`SAMPLE_RATE`].
const AUDIO_QUEUE: f64 = SAMPLE_RATE * 2.0 * AUDIO_QUEUE_SECS;

/// Window title.
const TITLE: &str = "ryu — spike";

/// The bench taps A every this many frames, as `ryu-frontend --tap a:90` does.
const BENCH_TAP: (u32, u64) = (ryu_frontend::input::libretro_id::A, 90);

fn main() -> Result<(), String> {
    let args = parse_args(std::env::args().skip(1))?;

    // SDL audio lives on the main thread; the emulator thread only holds the queue writer.
    let player = match ryu_frontend::AudioPlayer::open(SAMPLE_RATE) {
        Ok(player) => Some(player),
        Err(err) => {
            eprintln!("audio disabled: {err}");
            None
        }
    };
    let pusher = player
        .as_ref()
        .map(|player| player.pusher(AUDIO_QUEUE as usize));

    let hub = Hub::new();
    let controls = Arc::new(Controls::default());
    let running = Arc::new(AtomicBool::new(true));

    let server = if args.transport == Transport::Ws {
        let server = ws::start(Arc::clone(&hub), Arc::clone(&running))
            .map_err(|err| format!("ws: {err}"))?;
        println!("ws: listening on {}", server.url());
        Some(server)
    } else {
        None
    };

    let thread = emu::spawn(
        emu::Config {
            core: args.core.clone(),
            rom: args.rom.clone(),
            sav: args.sav.clone(),
            tap: args.bench.map(|_| BENCH_TAP),
            backup_dir: None,
            player: std::env::var("USER").unwrap_or_else(|_| "player".into()),
            relay: None,
        },
        Arc::clone(&hub),
        Arc::clone(&controls),
        pusher.clone(),
        Arc::clone(&running),
    );

    let state = Arc::new(App {
        hub: Arc::clone(&hub),
        controls: Arc::clone(&controls),
        transport: args.transport,
        audio: pusher,
        report: Mutex::new(None),
        summary: Mutex::new(None),
        png: args.png.clone(),
        thread: Mutex::new(Some(thread)),
        started: Instant::now(),
        started_ticks: proc_ticks().unwrap_or(0),
        running: Arc::clone(&running),
    });
    let url = window_url(&args, server.as_ref());

    let bench = args.bench;
    let setup_state = Arc::clone(&state);
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            next_frame,
            report_stats,
            set_key,
            set_touch,
            save_png
        ])
        .setup(move |app| {
            app.manage(Arc::clone(&setup_state));
            let handle = app.handle().clone();
            let state = Arc::clone(&setup_state);
            std::thread::Builder::new()
                .name("ryu-report".into())
                .spawn(move || report(state, handle, bench))?;
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App(url.into()))
                .title(TITLE)
                .inner_size(760.0, 960.0)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .map_err(|err| format!("tauri: {err}"))?;

    running.store(false, Ordering::Relaxed);
    hub.stop();
    join_emulator(&state);
    Ok(())
}

/// Everything the commands and the reporter share.
struct App {
    hub: Arc<Hub>,
    controls: Arc<Controls>,
    transport: Transport,
    audio: Option<ryu_frontend::Pusher>,
    /// The page's last cumulative report.
    report: Mutex<Option<Report>>,
    /// The last summary line, for the bench's exit.
    summary: Mutex<Option<BenchLine>>,
    /// Where `save_png` writes; `None` when the run was not told to keep a picture.
    png: Option<PathBuf>,
    /// The emulator thread, joined once so that the battery save is always written on the way out.
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    started: Instant,
    /// `/proc/self/stat` CPU ticks when the app started (the mean CPU% of the run).
    started_ticks: u64,
    running: Arc<AtomicBool>,
}

/// The IPC transport the page uses (`?transport=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transport {
    /// One `invoke('next_frame')` per frame: the body is the raw bytes of the frame.
    Ipc,
    /// A binary WebSocket on loopback.
    Ws,
}

impl Transport {
    fn name(self) -> &'static str {
        match self {
            Transport::Ipc => "ipc",
            Transport::Ws => "ws",
        }
    }
}

/// Arguments of the spike.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    core: PathBuf,
    rom: PathBuf,
    /// Battery save read at start and written back as it changes (a scratch copy).
    sav: Option<PathBuf>,
    transport: Transport,
    /// Run this many seconds, print one summary line and quit.
    bench: Option<u64>,
    /// Let the page save its canvas here once (a PNG in the run's scratch directory).
    png: Option<PathBuf>,
}

fn parse_args(mut argv: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional: Vec<String> = Vec::new();
    let mut sav = None;
    let mut transport = Transport::Ipc;
    let mut bench = None;
    let mut png = None;
    while let Some(arg) = argv.next() {
        match arg.as_str() {
            "--sav" => {
                sav = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--sav needs a path".to_string())?,
                ));
            }
            "--png" => {
                png = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--png needs a path".to_string())?,
                ));
            }
            "--transport" => {
                let value = argv
                    .next()
                    .ok_or_else(|| "--transport needs ipc or ws".to_string())?;
                transport = match value.as_str() {
                    "ipc" => Transport::Ipc,
                    "ws" => Transport::Ws,
                    other => return Err(format!("--transport: unknown {other:?}")),
                };
            }
            "--bench" => {
                let value = argv
                    .next()
                    .ok_or_else(|| "--bench needs a number of seconds".to_string())?;
                let seconds = value
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("--bench: {value:?} is not a positive number"))?;
                bench = Some(seconds);
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other:?}")),
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return Err(format!(
            "usage: ryu-desktop <core.so> <rom.nds> [--sav <file>] [--transport ipc|ws] \
[--bench <seconds>] [--png <path>] (got {} paths)",
            positional.len()
        ));
    }
    Ok(Args {
        core: PathBuf::from(&positional[0]),
        rom: PathBuf::from(&positional[1]),
        sav,
        transport,
        bench,
        png,
    })
}

/// The page's URL: the transport switch, the socket to open, and what the run wants back.
fn window_url(args: &Args, server: Option<&ws::Server>) -> String {
    let mut url = format!("index.html?transport={}", args.transport.name());
    if let Some(server) = server {
        url.push_str(&format!("&ws_port={}&ws_token={}", server.port, server.token));
    }
    if args.png.is_some() {
        url.push_str("&png=1");
    }
    if args.bench.is_some() {
        url.push_str("&bench=1");
    }
    url
}

/// One frame for the IPC transport: the 24-byte header and the pixels, or nothing on a timeout.
#[tauri::command]
async fn next_frame(state: State<'_, Arc<App>>) -> Result<Response, String> {
    let hub = Arc::clone(&state.hub);
    let frame = tauri::async_runtime::spawn_blocking(move || hub.next(Duration::from_secs(1)))
        .await
        .map_err(|err| format!("frame task: {err}"))?;
    Ok(Response::new(
        frame.map(|frame| frame.encode()).unwrap_or_default(),
    ))
}

/// The page's numbers, cumulative since it started.
#[tauri::command]
fn report_stats(state: State<'_, Arc<App>>, report: Report) {
    if let Ok(mut last) = state.report.lock() {
        *last = Some(report);
    }
}

/// A key pressed or released on the page.
#[tauri::command]
fn set_key(state: State<'_, Arc<App>>, key: String, down: bool) {
    state.controls.set_key(&key, down);
}

/// The pointer pressed at a position in core-frame pixels, or released (`None`).
#[tauri::command]
fn set_touch(state: State<'_, Arc<App>>, x: Option<f32>, y: Option<f32>) {
    let point = x.zip(y);
    state.controls.set_touch(point);
}

/// Save the page's own canvas (a `data:image/png;base64,…` URL) to the run's PNG path.
#[tauri::command]
fn save_png(state: State<'_, Arc<App>>, data: String) -> Result<String, String> {
    let path = state
        .png
        .as_ref()
        .ok_or("no --png path configured for this run")?;
    let bytes = png::png_bytes(&data).ok_or("not a base64 PNG data URL")?;
    std::fs::write(path, &bytes).map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    let shown = path.display().to_string();
    eprintln!("png: {} bytes to {shown}", bytes.len());
    Ok(shown)
}

/// Print a line a second, keep the last summary line, and end the bench.
fn report(state: Arc<App>, handle: tauri::AppHandle, bench: Option<u64>) {
    let mut last_ticks = proc_ticks().unwrap_or(0);
    let mut last_sample = Instant::now();
    let mut last_produced = 0u64;
    let mut shown_renderer = false;
    let mut tick: u64 = 0;
    loop {
        std::thread::sleep(Duration::from_millis(1000));
        if !state.running.load(Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let spent = now.saturating_duration_since(last_sample);
        last_sample = now;
        let ticks = proc_ticks().unwrap_or(last_ticks);
        let cpu = stats::cpu_percent(ticks.saturating_sub(last_ticks), spent);
        last_ticks = ticks;
        let counters = state.hub.counters();
        let report = state.report.lock().ok().and_then(|last| last.clone());
        tick += 1;

        let audio = state.audio.as_ref().map(ryu_frontend::Pusher::counters);
        if let Some(report) = &report
            && !shown_renderer
        {
            shown_renderer = true;
            println!(
                "webgl: renderer={:?} vendor={:?} version={:?}",
                report.renderer, report.vendor, report.gl_version
            );
        }
        let page = match &report {
            Some(report) => format!(
                "rAF {:.1} recv {:.1} drawn {:.1} page-dropped {} age {:.1}/{:.1} ms",
                stats::rate(report.raf, report.elapsed()),
                stats::rate(report.received, report.elapsed()),
                stats::rate(report.drawn, report.elapsed()),
                report.dropped,
                report.age_avg_ms(),
                report.age_max_ms,
            ),
            None => "no page report yet".to_string(),
        };
        let emu_rate = stats::rate(counters.produced.saturating_sub(last_produced), spent);
        println!(
            "[{} {tick:>3}s] emu {emu_rate:.1} fps | {page} | keys 0x{:04x} | mailbox dropped {} | cpu {cpu:.0}% | audio underruns {} silent {:.1}ms dropped {}",
            state.transport.name(),
            state.controls.mask(),
            counters.dropped,
            audio.map_or(0, |counters| counters.underruns),
            audio.map_or(0.0, |counters| {
                counters.silent_samples as f64 / (SAMPLE_RATE * 2.0) * 1000.0
            }),
            audio.map_or(0, |counters| counters.dropped_samples),
        );
        last_produced = counters.produced;

        let ticks_now = ticks;
        let summary = summarize(&state, &counters, audio, report.as_ref(), ticks_now, emu_rate);
        if let Ok(mut last) = state.summary.lock() {
            *last = Some(summary);
        }
        if let Some(seconds) = bench
            && state.started.elapsed() >= Duration::from_secs(seconds) + Duration::from_millis(600)
        {
            let line = state
                .summary
                .lock()
                .ok()
                .and_then(|last| last.clone())
                .unwrap_or_default()
                .format();
            println!("{line}");
            // Stop the core and let it write the save before the process goes: `exit` does not run
            // the cleanup after `run` returns.
            state.running.store(false, Ordering::Relaxed);
            state.hub.stop();
            join_emulator(&state);
            handle.exit(0);
            return;
        }
    }
}

/// The cumulative numbers of this run, over the page's own measuring window.
fn summarize(
    state: &App,
    counters: &hub::Counters,
    audio: Option<ryu_frontend::AudioCounters>,
    report: Option<&Report>,
    ticks: u64,
    emu_rate: f64,
) -> BenchLine {
    let elapsed = state.started.elapsed();
    let window = report.map_or(elapsed, Report::elapsed);
    BenchLine {
        transport: state.transport.name().to_string(),
        seconds: window.as_secs_f64(),
        // The backend's own pacing, measured over the last second: the boot second would only
        // dilute a whole-run average.
        emu_fps: emu_rate,
        received_fps: report.map_or(0.0, |r| stats::rate(r.received, r.elapsed())),
        drawn_fps: report.map_or(0.0, |r| stats::rate(r.drawn, r.elapsed())),
        age_avg_ms: report.map_or(0.0, Report::age_avg_ms),
        age_max_ms: report.map_or(0.0, |r| r.age_max_ms),
        dropped: counters.dropped,
        cpu_pct: stats::cpu_percent(ticks.saturating_sub(state.started_ticks), elapsed),
        audio_underruns: audio.map_or(0, |counters| counters.underruns),
        audio_silent_ms: audio.map_or(0.0, |counters| {
            // Stereo i16: 2 samples per frame at the core's rate.
            counters.silent_samples as f64 / (SAMPLE_RATE * 2.0) * 1000.0
        }),
        audio_dropped: audio.map_or(0, |counters| counters.dropped_samples),
        renderer: report.map_or_else(String::new, |r| r.renderer.clone()),
    }
}

/// Wait for the emulator thread if it is still running (it writes the battery save on the way out).
fn join_emulator(state: &App) {
    let handle = state.thread.lock().ok().and_then(|mut thread| thread.take());
    if let Some(handle) = handle {
        let _ = handle.join();
    }
}

/// Wall-clock CPU ticks (`utime + stime`) of this process from `/proc/self/stat`.
fn proc_ticks() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The command name is the only field with spaces in it: everything after it is positional.
    let rest = stat.rsplit_once(')')?.1;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After `)`, index 0 is field 3 (state); utime is field 14, stime field 15.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime + stime)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(list.iter().map(|s| (*s).to_string()))
    }

    #[test]
    fn two_paths_and_the_defaults() {
        let parsed = args(&["c.so", "r.nds"]).expect("args");
        assert_eq!(parsed.core, PathBuf::from("c.so"));
        assert_eq!(parsed.rom, PathBuf::from("r.nds"));
        assert_eq!(parsed.transport, Transport::Ipc);
        assert_eq!(parsed.sav, None);
        assert_eq!(parsed.bench, None);
        assert_eq!(parsed.png, None);
    }

    #[test]
    fn the_transport_switch_is_a_query_switch() {
        assert_eq!(
            args(&["c.so", "r.nds", "--transport", "ws"]).expect("args").transport,
            Transport::Ws
        );
        assert!(args(&["c.so", "r.nds", "--transport", "http"]).is_err());
        assert!(args(&["c.so", "r.nds", "--transport"]).is_err(), "missing value");
    }

    #[test]
    fn the_bench_takes_positive_seconds() {
        assert_eq!(args(&["c.so", "r.nds", "--bench", "20"]).expect("args").bench, Some(20));
        assert!(args(&["c.so", "r.nds", "--bench", "0"]).is_err());
        assert!(args(&["c.so", "r.nds", "--bench", "x"]).is_err());
        assert!(args(&["c.so", "r.nds", "--bench"]).is_err());
    }

    #[test]
    fn the_save_and_the_png_take_paths() {
        let parsed = args(&["c.so", "r.nds", "--sav", "s.sav", "--png", "p.png"]).expect("args");
        assert_eq!(parsed.sav, Some(PathBuf::from("s.sav")));
        assert_eq!(parsed.png, Some(PathBuf::from("p.png")));
        assert!(args(&["c.so", "r.nds", "--png"]).is_err());
        assert!(args(&["c.so", "r.nds", "--sav"]).is_err());
    }

    #[test]
    fn bad_paths_and_options_are_refused() {
        assert!(args(&["c.so"]).is_err());
        assert!(args(&["a", "b", "c"]).is_err());
        assert!(args(&["a", "b", "--nope"]).is_err());
    }

    #[test]
    fn the_window_url_carries_the_switch_and_the_socket() {
        let args = Args {
            core: "c.so".into(),
            rom: "r.nds".into(),
            sav: None,
            transport: Transport::Ws,
            bench: Some(20),
            png: Some("p.png".into()),
        };
        let server = ws::Server {
            port: 4242,
            token: "abc".into(),
        };
        assert_eq!(
            window_url(&args, Some(&server)),
            "index.html?transport=ws&ws_port=4242&ws_token=abc&png=1&bench=1"
        );
        let ipc = Args {
            transport: Transport::Ipc,
            bench: None,
            png: None,
            ..args
        };
        assert_eq!(window_url(&ipc, None), "index.html?transport=ipc");
    }
}
