#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

//! Ryubound: Boundless Black 2 in one Tauri window — the launcher, the game on a WebGL2 canvas and the
//! room's teams beside it, all of it one HTML page the user can restyle.
//!
//! ```text
//! ryubound                    # the launcher: ROM, save, name, room, Play
//! ryubound <core.so> <rom.nds> [--sav <file>] [--bench <secs>] [--png <path>]
//!     [--script <file>] [--speed <1|2|3|4>] [--load-state <file>]
//! ryubound --headless <core.so> <rom.nds> [--sav <file>] [--backup-dir <dir>]
//!     [--control <socket>] [--script <file>] [--load-state <file>]
//! ```
//!
//! Two paths open the window straight on the game with that core and ROM: that is the spike's mode
//! (and what `--bench` and `--png` use), and it skips the launcher entirely. With no paths the
//! window opens on the launcher, which starts and stops sessions through the page's commands.
//! `--headless` runs the emulator without a window, the webview or an audio device: the closed-loop
//! control driver (`--control <socket>` + `ryu-ctl`) and scripted runs (`--script <file>`).
//!
//! Frames reach the page over one binary WebSocket on loopback (`ws`), the same on every platform:
//! the spike's other transport, Tauri's IPC, measured the same on Linux and is the slower path on
//! Windows' WebView2 for raw payloads of this size.

mod battle;
mod dirs;
mod emu;
mod frame;
mod hub;
mod input;
mod launcher;
mod log;
mod pad;
mod png;
mod random;
mod shared;
mod stats;
mod trade;
mod ws;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{Manager, State};

use hub::{Controls, Hub};
use launcher::config::Config;
use stats::{BenchLine, Report};

/// The DS core's sample rate. SDL wants its audio opened on the main thread, before the core has
/// loaded and reported anything, so this opens it at the rate this core always reports.
const SAMPLE_RATE: f64 = 32728.0;

/// Seconds of stereo samples the audio thread may hold: slack for a busy webview before it plays
/// silence (0.5 s keeps the audio clock's target fill in the middle; a miss shows up as an
/// `audio_underruns` tick).
const AUDIO_QUEUE_SECS: f64 = 0.5;

/// The queue length in samples at [`SAMPLE_RATE`].
const AUDIO_QUEUE: f64 = SAMPLE_RATE * 2.0 * AUDIO_QUEUE_SECS;

/// Window title.
const TITLE: &str = "Ryubound";

/// The bench taps A every this many frames, as the old frontend's `--tap a:90` did.
const BENCH_TAP: (u32, u64) = (input::libretro_id::A, 90);

/// The page when a game is already running (`--bench`, `--png`, or two paths on the command line).
const GAME_SIZE: (f64, f64) = (780.0, 980.0);

/// The launcher's window: the centred form, and the game screen it opens into.
const APP_SIZE: (f64, f64) = (1180.0, 840.0);

fn main() -> Result<(), String> {
    // Started from the app menu, nothing printed here reaches a terminal: every line of stderr also
    // goes to the state directory's `ryubound/ryubound.log`, so a session's problem can be read
    // afterwards.
    match log::install() {
        Ok(path) => eprintln!("ryubound: logging to {}", path.display()),
        Err(err) => eprintln!("ryubound: no log file ({err}); stderr only"),
    }
    let args = parse_args(std::env::args().skip(1))?;
    if args.headless {
        return run_headless(&args);
    }

    // SDL audio lives on the main thread; an emulator thread only ever holds a queue writer.
    let player = match emu::audio::AudioPlayer::open(SAMPLE_RATE, AUDIO_QUEUE as usize) {
        Ok(player) => Some(player),
        Err(err) => {
            eprintln!("audio disabled: {err}");
            None
        }
    };
    let audio = player.as_ref().map(emu::audio::AudioPlayer::pusher);

    let app = Arc::new(App {
        audio,
        session: Mutex::new(None),
        hosted: Mutex::new(None),
        report: Mutex::new(None),
        summary: Mutex::new(None),
        png: args.png.clone(),
        started: Instant::now(),
        started_ticks: proc_ticks().unwrap_or(0),
    });

    // The spike's mode: two paths name a core and a ROM to run at once, so the page opens on the
    // game and the launcher never appears.
    let session = match &args.game {
        Some(game) => Some(Session::start(
            &app,
            emu::Config {
                core: game.core.clone(),
                rom: game.rom.clone(),
                sav: game.sav.clone(),
                // A script brings its own presses: the bench's periodic tap would walk over them.
                tap: args.bench.filter(|_| args.script.is_none()).map(|_| BENCH_TAP),
                script: script_steps(&args)?,
                speed: args.speed,
                load_state: args.load_state.clone(),
                backup_dir: None,
                player: direct_player(),
                relay: None,
                trade: None,
                battle: None,
                shared_world: true,
            },
        )?),
        None => None,
    };
    let player = args.game.is_some().then(direct_player);
    let url = window_url(
        &args,
        session.as_ref().map(|session| &session.server),
        player.as_deref(),
    );
    let straight_to_the_game = session.is_some();
    if let Ok(mut current) = app.session.lock() {
        *current = session;
    }

    let bench = args.bench;
    let setup_state = Arc::clone(&app);
    let exit_state = Arc::clone(&app);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            report_stats,
            set_key,
            set_touch,
            save_png,
            launcher_info,
            remember,
            check_rom,
            host_address,
            generate_room,
            start_game,
            stop_game,
            trade_offer,
            trade_answer,
            trade_confirm,
            trade_cancel,
            battle_accept,
            battle_decline,
            battle_cancel,
            set_shared_world
        ])
        .setup(move |tauri_app| {
            tauri_app.manage(Arc::clone(&setup_state));
            quit_on_signals(tauri_app.handle().clone())?;
            if let Some(seconds) = bench {
                let handle = tauri_app.handle().clone();
                let state = Arc::clone(&setup_state);
                std::thread::Builder::new()
                    .name("ryu-report".into())
                    .spawn(move || report(state, handle, seconds))?;
            }
            let (width, height) = if straight_to_the_game {
                GAME_SIZE
            } else {
                APP_SIZE
            };
            tauri::WebviewWindowBuilder::new(tauri_app, "main", tauri::WebviewUrl::App(url.into()))
                .title(TITLE)
                .inner_size(width, height)
                .min_inner_size(680.0, 560.0)
                .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .map_err(|err| format!("tauri: {err}"))?
        // `run` never returns (the event loop ends the process), so the save is written on
        // `Exit`: closing the window, the bench's `exit` and a SIGTERM/SIGINT/SIGHUP all get here.
        .run(move |_handle, event| {
            if let tauri::RunEvent::Exit = event {
                exit_state.stop_session();
            }
        });
    Ok(())
}

/// Everything the commands and the reporter share.
struct App {
    /// The audio queue of this process: a clone goes to whichever emulator thread runs.
    audio: Option<emu::audio::Pusher>,
    /// The game that is running, if any (the launcher starts and stops these).
    session: Mutex<Option<Session>>,
    /// The port of the relay this process hosts, once a room was created. The relay thread lives
    /// as long as the process, so a second session joins the same room instead of rebinding.
    hosted: Mutex<Option<u16>>,
    /// The page's last cumulative report.
    report: Mutex<Option<Report>>,
    /// The last summary line, for the bench's exit.
    summary: Mutex<Option<BenchLine>>,
    /// Where `save_png` writes; `None` when the run was not told to keep a picture.
    png: Option<PathBuf>,
    started: Instant,
    /// `/proc/self/stat` CPU ticks when the app started (the mean CPU% of the run).
    started_ticks: u64,
}

/// One running game: the mailbox, the page's controls, the socket the page reads and the thread.
struct Session {
    hub: Arc<Hub>,
    controls: Arc<Controls>,
    running: Arc<AtomicBool>,
    server: ws::Server,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Page trade commands queued for the emulator thread.
    trade: trade::Handle,
    /// Page battle commands queued for the emulator thread.
    battle: battle::Handle,
}

impl Session {
    /// Start the core on its own thread and the socket that carries its frames and messages.
    fn start(app: &App, mut config: emu::Config) -> Result<Session, String> {
        let hub = Hub::new();
        let controls = Arc::new(Controls::default());
        let running = Arc::new(AtomicBool::new(true));
        let server = ws::start(Arc::clone(&hub), Arc::clone(&running))
            .map_err(|err| format!("ws: {err}"))?;
        eprintln!("ws: frames and messages on {}", server.url());
        let (trade, inbox) = trade::channel();
        config.trade = Some(inbox);
        let (battle, battle_inbox) = battle::channel();
        config.battle = Some(battle_inbox);
        controls.set_shared_world(config.shared_world);
        let thread = emu::spawn(
            config,
            Arc::clone(&hub),
            Arc::clone(&controls),
            app.audio.clone(),
            Arc::clone(&running),
        );
        Ok(Session {
            hub,
            controls,
            running,
            server,
            thread: Some(thread),
            trade,
            battle,
        })
    }

    /// Stop the core and wait for it: the battery save is written on the way out.
    fn stop(mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.hub.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl App {
    fn trade_handle(&self) -> Result<trade::Handle, String> {
        self.session
            .lock()
            .map_err(|_| "the game is in an unknown state".to_string())?
            .as_ref()
            .map(|session| session.trade.clone())
            .ok_or_else(|| "No game is running.".to_string())
    }

    fn battle_handle(&self) -> Result<battle::Handle, String> {
        self.session
            .lock()
            .map_err(|_| "the game is in an unknown state".to_string())?
            .as_ref()
            .map(|session| session.battle.clone())
            .ok_or_else(|| "No game is running.".to_string())
    }

    fn controls(&self) -> Option<Arc<Controls>> {
        self.session.lock().ok().and_then(|session| {
            session
                .as_ref()
                .map(|session| Arc::clone(&session.controls))
        })
    }
}

/// The two paths of the spike's mode.
#[derive(Debug, PartialEq, Eq)]
struct GameArgs {
    core: PathBuf,
    rom: PathBuf,
    /// Battery save read at start and written back as it changes (a scratch copy).
    sav: Option<PathBuf>,
}

/// Arguments of the app, which are also the arguments of the spike.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    /// A core and a ROM to run at once (the spike's mode); `None` opens the launcher.
    game: Option<GameArgs>,
    /// Run this many seconds, print one summary line and quit.
    bench: Option<u64>,
    /// Let the page save its canvas here once (a PNG in the run's scratch directory).
    png: Option<PathBuf>,
    /// A scripted session's input, as `--headless --script` reads it (a walk into the grass).
    script: Option<PathBuf>,
    /// The speed the session starts at: 1× by default, 4× for a turbo run.
    speed: u8,
    /// Start from this savestate instead of the game's save (a driver's `battle-start.state`).
    load_state: Option<PathBuf>,
    /// Run without a window: the closed-loop driver or a scripted headless run.
    headless: bool,
    /// Headless only: where timestamped backups of `--sav` go before the session.
    backup_dir: Option<PathBuf>,
    /// Headless only: answer control commands on this Unix socket.
    control: Option<PathBuf>,
}

fn parse_args(mut argv: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional: Vec<String> = Vec::new();
    let mut sav = None;
    let mut bench = None;
    let mut png = None;
    let mut script = None;
    let mut speed = 1;
    let mut speed_given = false;
    let mut load_state = None;
    let mut headless = false;
    let mut backup_dir = None;
    let mut control = None;
    while let Some(arg) = argv.next() {
        match arg.as_str() {
            "--sav" => {
                sav = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--sav needs a path".to_string())?,
                ));
            }
            "--headless" => headless = true,
            "--backup-dir" => {
                backup_dir = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--backup-dir needs a path".to_string())?,
                ));
            }
            "--control" => {
                control = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--control needs a socket path".to_string())?,
                ));
            }
            "--png" => {
                png = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--png needs a path".to_string())?,
                ));
            }
            "--script" => {
                script = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--script needs a path".to_string())?,
                ));
            }
            "--speed" => {
                speed_given = true;
                let value = argv
                    .next()
                    .ok_or_else(|| "--speed needs 1, 2, 3 or 4".to_string())?;
                speed = match value.as_str() {
                    "1" => 1,
                    "2" => 2,
                    "3" => 3,
                    "4" => 4,
                    other => return Err(format!("--speed: unknown {other:?}")),
                };
            }
            "--load-state" => {
                load_state = Some(PathBuf::from(
                    argv.next()
                        .ok_or_else(|| "--load-state needs a path".to_string())?,
                ));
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
    let game = match positional.len() {
        0 => None,
        2 => Some(GameArgs {
            core: PathBuf::from(&positional[0]),
            rom: PathBuf::from(&positional[1]),
            sav: sav.clone(),
        }),
        count => {
            return Err(format!(
                "usage: ryubound [<core.so> <rom.nds> [--sav <file>] \
[--bench <seconds>] [--png <path>] [--script <file>] [--speed <1|2|3|4>] [--load-state <file>]] \
[--headless <core.so> <rom.nds> [--sav <file>] [--backup-dir <dir>] [--control <socket>] \
[--script <file>] [--load-state <file>]] (got {count} paths)"
            ));
        }
    };
    if game.is_none() {
        if headless {
            return Err(
                "--headless needs the core and the ROM: ryubound --headless <core.so> <rom.nds>"
                    .into(),
            );
        }
        if bench.is_some() {
            return Err(
                "--bench needs the core and the ROM: ryubound <core.so> <rom.nds> --bench 20".into(),
            );
        }
        if sav.is_some() {
            return Err(
                "--sav needs the core and the ROM: ryubound <core.so> <rom.nds> --sav <file>".into(),
            );
        }
        if script.is_some() {
            return Err(
                "--script needs the core and the ROM: ryubound <core.so> <rom.nds> --script <file>".into(),
            );
        }
        if load_state.is_some() {
            return Err(
                "--load-state needs the core and the ROM: ryubound <core.so> <rom.nds> --load-state <file>"
                    .into(),
            );
        }
        if backup_dir.is_some() {
            return Err(
                "--backup-dir needs --headless and the core and the ROM: ryubound --headless <core.so> <rom.nds> --backup-dir <dir>"
                    .into(),
            );
        }
        if control.is_some() {
            return Err(
                "--control needs --headless and the core and the ROM: ryubound --headless <core.so> <rom.nds> --control <socket>"
                    .into(),
            );
        }
    } else {
        if headless && bench.is_some() {
            return Err("--bench needs the window and cannot run with --headless".into());
        }
        if headless && png.is_some() {
            return Err("--png saves the window's canvas and cannot run with --headless".into());
        }
        if headless && speed_given {
            return Err("--speed paces the window's game and cannot run with --headless".into());
        }
        if !headless && backup_dir.is_some() {
            return Err(
                "--backup-dir is a --headless option: ryubound --headless <core.so> <rom.nds> --backup-dir <dir>"
                    .into(),
            );
        }
        if !headless && control.is_some() {
            return Err(
                "--control is a --headless option: ryubound --headless <core.so> <rom.nds> --control <socket>"
                    .into(),
            );
        }
    }
    Ok(Args {
        game,
        bench,
        png,
        script,
        speed,
        load_state,
        headless,
        backup_dir,
        control,
    })
}

/// Run the emulator without a window: the closed-loop driver or a scripted headless run.
fn run_headless(args: &Args) -> Result<(), String> {
    let game = args
        .game
        .as_ref()
        .ok_or("--headless needs the core and the ROM: ryubound --headless <core.so> <rom.nds>")?;
    let config = emu::headless::Config {
        core: game.core.clone(),
        rom: game.rom.clone(),
        sav: game.sav.clone(),
        backup_dir: args.backup_dir.clone(),
        load_state: args.load_state.clone(),
        script: script_steps(args)?,
        control: args.control.clone(),
    };
    emu::headless::run(&config)
}

/// The scripted presses of this run, parsed once at start so a bad line is refused before the core
/// loads.
fn script_steps(args: &Args) -> Result<Vec<emu::script::Step>, String> {
    let Some(path) = &args.script else {
        return Ok(Vec::new());
    };
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    emu::script::parse(&text)
        .map_err(|err| format!("{}: {err}", path.display()))
        .inspect(|steps| eprintln!("script: {} steps from {}", steps.len(), path.display()))
}

/// The page's URL: the screen to open on, the socket to open, and what the run wants back.
fn window_url(args: &Args, server: Option<&ws::Server>, player: Option<&str>) -> String {
    let mut url = String::from("index.html");
    let mut query = String::new();
    if args.game.is_some() {
        query.push_str("mode=game&");
    }
    if let Some(player) = player {
        query.push_str(&format!("name={}&", percent_encode(player)));
    }
    if let Some(server) = server {
        query.push_str(&format!(
            "ws_port={}&ws_token={}&",
            server.port, server.token
        ));
    }
    if args.png.is_some() {
        query.push_str("png=1&");
    }
    if args.bench.is_some() {
        query.push_str("bench=1&");
    }
    query.pop();
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query);
    }
    url
}

/// The player's name when the CLI starts the game directly: `$RYU_PLAYER`, else `$USER`/`%USERNAME%`.
fn direct_player() -> String {
    std::env::var("RYU_PLAYER")
        .or_else(|_| std::env::var("USER"))
        .or_else(|_| {
            if cfg!(windows) {
                std::env::var("USERNAME")
            } else {
                Err(std::env::VarError::NotPresent)
            }
        })
        .unwrap_or_else(|_| "player".into())
}

/// Percent-encode everything but unreserved URL characters (RFC 3986).
fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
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
    if let Some(controls) = state.controls() {
        controls.set_key(&key, down);
    }
}

/// The pointer pressed at a position in core-frame pixels, or released (`None`).
#[tauri::command]
fn set_touch(state: State<'_, Arc<App>>, x: Option<f32>, y: Option<f32>) {
    let point = x.zip(y);
    if let Some(controls) = state.controls() {
        controls.set_touch(point);
    }
}

/// Save the page's own canvas (a `data:image/png;base64,…` URL) to the run's PNG path.
#[tauri::command]
fn save_png(state: State<'_, Arc<App>>, data: String) -> Result<String, String> {
    let path = state
        .png
        .as_ref()
        .ok_or("no --png path configured for this run")?;
    let bytes = png::png_bytes(&data).ok_or("not a base64 PNG data URL")?;
    std::fs::write(path, &bytes)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    let shown = path.display().to_string();
    eprintln!("png: {} bytes to {shown}", bytes.len());
    Ok(shown)
}

/// What the launcher page fills itself in with: the remembered form, the paths it shows in the
/// footer, whether the core was found, and the address friends type for a room on this machine.
#[derive(Debug, Clone, serde::Serialize)]
struct LauncherInfo {
    config: Config,
    config_path: String,
    backup_dir: String,
    /// The core, when one was found.
    core: Option<String>,
    /// Why no core was found, in the words the page shows.
    core_error: Option<String>,
    /// `ws://<lan address>:7878/ws` (or `localhost` when this machine has no route).
    host_address: String,
    /// The relay's own page for this room: what a friend can open in a browser.
    room_page: String,
    rom_name: String,
    rom_code: String,
}

/// The launcher's own state.
#[tauri::command]
fn launcher_info() -> LauncherInfo {
    let config = Config::load();
    let (core, core_error) = match launcher::corepath::find() {
        Ok(core) => (Some(core.display().to_string()), None),
        Err(err) => (None, Some(err)),
    };
    let room_page = if config.host {
        let host = launcher::netip::lan_ipv4()
            .map_or_else(|| "localhost".to_string(), |ip| ip.to_string());
        let room = launcher::room::validate(&config.room)
            .unwrap_or_else(|_| launcher::room::DEFAULT.to_string());
        launcher::addr::page(&host, launcher::addr::DEFAULT_PORT, &room)
    } else {
        // A joining player watches the friend's page; an unreadable address falls back to this one.
        launcher::launch::teams_page(&config)
    };
    LauncherInfo {
        config,
        config_path: Config::path().display().to_string(),
        backup_dir: launcher::config::backup_dir().display().to_string(),
        core,
        core_error,
        host_address: launcher::netip::host_url(
            launcher::netip::lan_ipv4(),
            launcher::addr::DEFAULT_PORT,
        ),
        room_page,
        rom_name: launcher::rom::NAME.to_string(),
        rom_code: String::from_utf8_lossy(&launcher::rom::GAME_CODE).to_string(),
    }
}

/// Remember the form without starting anything (the page saves as it goes).
#[tauri::command]
fn remember(form: Config) -> Result<(), String> {
    form.save()
}

/// Check a ROM the moment it is chosen, so the message arrives before Play.
#[tauri::command]
fn check_rom(path: String) -> Result<(), String> {
    launcher::rom::check(&PathBuf::from(path))
}

/// The address friends type for a room hosted here, read when the mode is switched.
#[tauri::command]
fn host_address() -> String {
    launcher::netip::host_url(launcher::netip::lan_ipv4(), launcher::addr::DEFAULT_PORT)
}

/// A fresh random room code for the launcher's Generate button.
#[tauri::command]
fn generate_room() -> String {
    launcher::room::generate()
}

/// What the page needs to open a game: the loopback socket its frames and messages arrive on.
#[derive(Debug, Clone, serde::Serialize)]
struct Started {
    ws_port: u16,
    ws_token: String,
}

/// Play: validate the form, host the relay when asked, then start the core.
#[tauri::command]
async fn start_game(state: State<'_, Arc<App>>, form: Config) -> Result<Started, String> {
    let app = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || begin(&app, form))
        .await
        .map_err(|err| format!("start: {err}"))?
}

/// Play, on the calling thread: the relay first (a busy port is reported before anything runs),
/// then the socket, then the core.
fn begin(app: &Arc<App>, form: Config) -> Result<Started, String> {
    if app
        .session
        .lock()
        .map_err(|_| "the game is in an unknown state".to_string())?
        .is_some()
    {
        return Err("A game is already running.".to_string());
    }
    if let Err(err) = form.save() {
        // A form that cannot be written is not a reason to refuse to play.
        eprintln!("config: {err}");
    }
    let core = launcher::corepath::find()?;
    let mut play = launcher::launch::plan(&form, &core, &launcher::config::backup_dir())?;
    if play.host {
        let port = host_relay(app)?;
        play.relay_url = launcher::launch::host_relay_url(port);
    }
    let session = Session::start(app, launcher::session::emu_config(&play))?;
    let started = Started {
        ws_port: session.server.port,
        ws_token: session.server.token.clone(),
    };
    *app.session
        .lock()
        .map_err(|_| "the game is in an unknown state".to_string())? = Some(session);
    Ok(started)
}

/// Host the relay on the default port once per process, and report the port it bound.
fn host_relay(app: &App) -> Result<u16, String> {
    if let Some(port) = app.hosted.lock().ok().and_then(|hosted| *hosted) {
        return Ok(port);
    }
    let port = launcher::relay::start(launcher::addr::DEFAULT_PORT)?;
    if let Ok(mut hosted) = app.hosted.lock() {
        *hosted = Some(port);
    }
    Ok(port)
}

/// Back to the launcher: stop the core and wait for it, so the save is written.
#[tauri::command]
async fn stop_game(state: State<'_, Arc<App>>) -> Result<(), String> {
    let app = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let session = app
            .session
            .lock()
            .map_err(|_| "the game is in an unknown state".to_string())?
            .take();
        if let Some(session) = session {
            session.stop();
        }
        Ok(())
    })
    .await
    .map_err(|err| format!("stop: {err}"))?
}

/// The new trade's id: what the page uses for answer, confirm and cancel.
#[derive(Debug, Clone, serde::Serialize)]
struct OfferedTrade {
    id: String,
}

/// Offer the Pokémon in one of this player's party slots to another player (`slot` 0-5).
#[tauri::command]
fn trade_offer(state: State<'_, Arc<App>>, to: String, slot: u8) -> Result<OfferedTrade, String> {
    let to = to.trim().to_string();
    if to.is_empty() {
        return Err("Choose a player to trade with.".to_string());
    }
    if usize::from(slot) >= trade::protocol::SLOT_COUNT {
        return Err(format!("slot {slot} is not a party slot (0-5)"));
    }
    let id = state.trade_handle()?.offer(to, slot)?;
    Ok(OfferedTrade { id })
}

/// Answer an offer: `Some(slot)` accepts giving that slot back, `None` declines.
#[tauri::command]
fn trade_answer(
    state: State<'_, Arc<App>>,
    id: String,
    slot: Option<u8>,
) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("A trade id is required.".to_string());
    }
    if let Some(slot) = slot
        && usize::from(slot) >= trade::protocol::SLOT_COUNT
    {
        return Err(format!("slot {slot} is not a party slot (0-5)"));
    }
    state.trade_handle()?.answer(id, slot)
}

/// The proposer confirms the partner's answer.
#[tauri::command]
fn trade_confirm(state: State<'_, Arc<App>>, id: String) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("A trade id is required.".to_string());
    }
    state.trade_handle()?.confirm(id)
}

/// Cancel a trade before it writes to the game.
#[tauri::command]
fn trade_cancel(state: State<'_, Arc<App>>, id: String) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("A trade id is required.".to_string());
    }
    state.trade_handle()?.cancel(id)
}

/// Accept a friend's open battle invite.
#[tauri::command]
fn battle_accept(state: State<'_, Arc<App>>, id: String) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("A battle id is required.".to_string());
    }
    state.battle_handle()?.accept(id)
}

/// Decline a friend's open battle invite.
#[tauri::command]
fn battle_decline(state: State<'_, Arc<App>>, id: String) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("A battle id is required.".to_string());
    }
    state.battle_handle()?.decline(id)
}

/// Cancel the waiting or running battle.
#[tauri::command]
fn battle_cancel(state: State<'_, Arc<App>>, id: String) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("A battle id is required.".to_string());
    }
    state.battle_handle()?.cancel(id)
}

/// Turn the shared world on or off for the running session (the `world` status message reports
/// the change).
#[tauri::command]
fn set_shared_world(state: State<'_, Arc<App>>, on: bool) -> Result<(), String> {
    if let Some(controls) = state.controls() {
        controls.set_shared_world(on);
        eprintln!("world: shared world {}", if on { "on" } else { "off" });
    }
    Ok(())
}

/// Quit like a closed window on SIGTERM, SIGINT and SIGHUP (logout, `kill`, Ctrl+C), so the
/// game's save is written first (see `RunEvent::Exit` in `main`).
#[cfg(unix)]
fn quit_on_signals(handle: tauri::AppHandle) -> std::io::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = signal_hook::iterator::Signals::new([SIGTERM, SIGINT, SIGHUP])?;
    std::thread::Builder::new()
        .name("ryu-signals".into())
        .spawn(move || {
            if let Some(signal) = signals.forever().next() {
                eprintln!("ryubound: signal {signal}, quitting");
                handle.exit(0);
            }
        })?;
    Ok(())
}

/// On Windows a console Ctrl+C raises SIGINT (and a service stop SIGTERM); poll the flag from a
/// small thread so the Tauri exit hook still writes the save first.
#[cfg(not(unix))]
fn quit_on_signals(handle: tauri::AppHandle) -> std::io::Result<()> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use signal_hook::consts::{SIGINT, SIGTERM};

    let quit = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGINT, Arc::clone(&quit))?;
    signal_hook::flag::register(SIGTERM, Arc::clone(&quit))?;
    std::thread::Builder::new()
        .name("ryu-signals".into())
        .spawn(move || {
            while !quit.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
            eprintln!("ryubound: interrupt, quitting");
            handle.exit(0);
        })?;
    Ok(())
}

/// Print a line a second, keep the last summary line, and end the bench.
fn report(state: Arc<App>, handle: tauri::AppHandle, bench: u64) {
    let mut last_ticks = proc_ticks().unwrap_or(0);
    let mut last_sample = Instant::now();
    let mut last_produced = 0u64;
    let mut shown_renderer = false;
    let mut tick: u64 = 0;
    loop {
        std::thread::sleep(Duration::from_millis(1000));
        let Some((hub, running, controls)) = state.session_parts() else {
            return;
        };
        if !running.load(Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let spent = now.saturating_duration_since(last_sample);
        last_sample = now;
        let ticks = proc_ticks().unwrap_or(last_ticks);
        let cpu = stats::cpu_percent(ticks.saturating_sub(last_ticks), spent);
        last_ticks = ticks;
        let counters = hub.counters();
        let report = state.report.lock().ok().and_then(|last| last.clone());
        tick += 1;

        let audio = state.audio.as_ref().map(emu::audio::Pusher::counters);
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
            "[ws {tick:>3}s] emu {emu_rate:.1} fps | {page} | keys 0x{:04x} | mailbox dropped {} | cpu {cpu:.0}% | audio underruns {} silent {:.1}ms dropped {} | panel {}",
            controls.mask(),
            counters.dropped,
            audio.map_or(0, |counters| counters.underruns),
            audio.map_or(0.0, |counters| {
                counters.silent_samples as f64 / (SAMPLE_RATE * 2.0) * 1000.0
            }),
            audio.map_or(0, |counters| counters.dropped_samples),
            report.as_ref().map_or("-", |report| report.panel.as_str()),
        );
        last_produced = counters.produced;

        let summary = summarize(&state, &counters, audio, report.as_ref(), ticks, emu_rate);
        if let Ok(mut last) = state.summary.lock() {
            *last = Some(summary);
        }
        if state.started.elapsed() >= Duration::from_secs(bench) + Duration::from_millis(600) {
            let line = state
                .summary
                .lock()
                .ok()
                .and_then(|last| last.clone())
                .unwrap_or_default()
                .format();
            println!("{line}");
            // `exit` raises `RunEvent::Exit`, which stops the core and writes the save.
            handle.exit(0);
            return;
        }
    }
}

impl App {
    /// Stop the running game, if any, and wait for its save to be written.
    fn stop_session(&self) {
        let session = self
            .session
            .lock()
            .ok()
            .and_then(|mut current| current.take());
        if let Some(session) = session {
            session.stop();
        }
    }

    /// The running session's parts the reporter reads.
    fn session_parts(&self) -> Option<(Arc<Hub>, Arc<AtomicBool>, Arc<Controls>)> {
        self.session.lock().ok().and_then(|session| {
            session.as_ref().map(|session| {
                (
                    Arc::clone(&session.hub),
                    Arc::clone(&session.running),
                    Arc::clone(&session.controls),
                )
            })
        })
    }
}

/// The cumulative numbers of this run, over the page's own measuring window.
fn summarize(
    state: &App,
    counters: &hub::Counters,
    audio: Option<emu::audio::AudioCounters>,
    report: Option<&Report>,
    ticks: u64,
    emu_rate: f64,
) -> BenchLine {
    let elapsed = state.started.elapsed();
    let window = report.map_or(elapsed, Report::elapsed);
    BenchLine {
        transport: "ws".to_string(),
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
        panel: report.map_or_else(String::new, |r| r.panel.clone()),
    }
}

/// Wall-clock CPU ticks (`utime + stime`) of this process from `/proc/self/stat`.
#[cfg(unix)]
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

/// Windows has no `/proc`; the bench's CPU number stays zero there.
#[cfg(not(unix))]
fn proc_ticks() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(list.iter().map(|s| (*s).to_string()))
    }

    fn game() -> Args {
        Args {
            game: Some(GameArgs {
                core: "c.so".into(),
                rom: "r.nds".into(),
                sav: None,
            }),
            bench: None,
            png: None,
            script: None,
            speed: 1,
            load_state: None,
            headless: false,
            backup_dir: None,
            control: None,
        }
    }

    #[test]
    fn two_paths_name_a_game_and_the_defaults_follow() {
        let parsed = args(&["c.so", "r.nds"]).expect("args");
        assert_eq!(parsed, game());
    }

    #[test]
    fn no_paths_open_the_launcher() {
        let parsed = args(&[]).expect("args");
        assert_eq!(parsed.game, None);
        assert_eq!(parsed.png, None, "the launcher takes no picture of its own");
    }

    #[test]
    fn headless_rejects_window_only_options() {
        // The headless runner has no page to save a canvas from and no pacing switch: an option it
        // would ignore is refused, as the old frontend refused them.
        for (flag, value) in [("--png", "wanted.png"), ("--speed", "4")] {
            assert!(
                args(&["--headless", "c.so", "r.nds", flag, value]).is_err(),
                "{flag} must not be silently ignored"
            );
        }
    }

    #[test]
    fn the_old_transport_switch_is_refused() {
        // Frames only travel over the socket now: `--transport` went with the IPC transport.
        assert_eq!(
            args(&["c.so", "r.nds", "--transport", "ws"]),
            Err("unknown option \"--transport\"".to_string())
        );
    }

    #[test]
    fn the_bench_takes_positive_seconds_and_needs_a_game() {
        assert_eq!(
            args(&["c.so", "r.nds", "--bench", "20"])
                .expect("args")
                .bench,
            Some(20)
        );
        assert!(args(&["c.so", "r.nds", "--bench", "0"]).is_err());
        assert!(args(&["c.so", "r.nds", "--bench", "x"]).is_err());
        assert!(args(&["c.so", "r.nds", "--bench"]).is_err());
        assert!(
            args(&["--bench", "20"]).is_err(),
            "the launcher cannot be benchmarked"
        );
    }

    #[test]
    fn the_save_takes_a_path_and_needs_a_game() {
        let parsed = args(&["c.so", "r.nds", "--sav", "s.sav"]).expect("args");
        assert_eq!(
            parsed.game.expect("a game").sav,
            Some(PathBuf::from("s.sav"))
        );
        assert!(args(&["c.so", "r.nds", "--sav"]).is_err());
        assert!(args(&["--sav", "s.sav"]).is_err(), "no game to save");
    }

    #[test]
    fn the_png_target_is_kept_for_either_mode() {
        let parsed = args(&["c.so", "r.nds", "--png", "p.png"]).expect("args");
        assert_eq!(parsed.png, Some(PathBuf::from("p.png")));
        assert_eq!(
            args(&["--png", "p.png"]).expect("args").png,
            Some(PathBuf::from("p.png")),
            "the launcher keeps a picture of its own page"
        );
        assert!(args(&["c.so", "r.nds", "--png"]).is_err());
    }

    #[test]
    fn the_script_is_a_path_of_scripted_presses_for_a_game() {
        let parsed = args(&["c.so", "r.nds", "--script", "grass.txt"]).expect("args");
        assert_eq!(parsed.script, Some(PathBuf::from("grass.txt")));
        assert!(args(&["c.so", "r.nds", "--script"]).is_err(), "missing path");
        assert!(args(&["--script", "grass.txt"]).is_err(), "no game to script");
    }

    #[test]
    fn a_savestate_can_be_the_start_of_a_game() {
        let parsed = args(&["c.so", "r.nds", "--load-state", "b.state"]).expect("args");
        assert_eq!(parsed.load_state, Some(PathBuf::from("b.state")));
        assert!(args(&["c.so", "r.nds", "--load-state"]).is_err(), "missing path");
        assert!(args(&["--load-state", "b.state"]).is_err(), "no game to load");
    }

    #[test]
    fn the_speed_starts_the_session_at_turbo() {
        for speed in 1..=4u8 {
            assert_eq!(
                args(&["c.so", "r.nds", "--speed", &speed.to_string()])
                    .expect("args")
                    .speed,
                speed
            );
        }
        assert_eq!(args(&["c.so", "r.nds"]).expect("args").speed, 1, "1× by default");
        assert!(args(&["c.so", "r.nds", "--speed", "5"]).is_err());
        assert!(args(&["c.so", "r.nds", "--speed"]).is_err());
    }

    #[test]
    fn bad_paths_and_options_are_refused() {
        assert!(args(&["c.so"]).is_err(), "one path is neither mode");
        assert!(args(&["a", "b", "c"]).is_err());
        assert!(args(&["a", "b", "--nope"]).is_err());
    }

    #[test]
    fn headless_takes_the_old_frontend_command_shape() {
        let parsed = args(&[
            "--headless",
            "c.so",
            "r.nds",
            "--sav",
            "s.sav",
            "--backup-dir",
            "backups",
            "--control",
            "/tmp/s.sock",
            "--script",
            "grass.txt",
            "--load-state",
            "b.state",
        ])
        .expect("the headless command shape parses");
        let game = parsed.game.as_ref().expect("a game");
        assert_eq!(game.core, PathBuf::from("c.so"));
        assert_eq!(game.rom, PathBuf::from("r.nds"));
        assert_eq!(game.sav, Some(PathBuf::from("s.sav")));
        assert!(parsed.headless);
        assert_eq!(parsed.backup_dir, Some(PathBuf::from("backups")));
        assert_eq!(parsed.control, Some(PathBuf::from("/tmp/s.sock")));
        assert_eq!(parsed.script, Some(PathBuf::from("grass.txt")));
        assert_eq!(parsed.load_state, Some(PathBuf::from("b.state")));
        let plain = args(&["--headless", "c.so", "r.nds"]).expect("plain headless");
        assert!(plain.headless);
        assert_eq!(plain.backup_dir, None);
        assert_eq!(plain.control, None);
        assert!(args(&["--headless", "c.so"]).is_err(), "needs the ROM too");
        assert!(args(&["--headless"]).is_err(), "needs the core and the ROM");
        assert!(
            args(&["c.so", "r.nds", "--control", "/tmp/s.sock"]).is_err(),
            "--control is headless only"
        );
        assert!(
            args(&["c.so", "r.nds", "--backup-dir", "backups"]).is_err(),
            "--backup-dir is headless only"
        );
        assert!(
            args(&["c.so", "r.nds", "--headless", "--bench", "20"]).is_err(),
            "the bench needs the window"
        );
        assert!(
            args(&["--headless", "c.so", "r.nds", "--control"]).is_err(),
            "missing control socket"
        );
        assert!(
            args(&["--headless", "c.so", "r.nds", "--backup-dir"]).is_err(),
            "missing backup dir"
        );
    }

    #[test]
    fn the_window_url_carries_the_screen_and_the_socket() {
        let args = Args {
            bench: Some(20),
            png: Some("p.png".into()),
            ..game()
        };
        let server = ws::Server {
            port: 4242,
            token: "abc".into(),
        };
        assert_eq!(
            window_url(&args, Some(&server), None),
            "index.html?mode=game&ws_port=4242&ws_token=abc&png=1&bench=1"
        );
        assert_eq!(window_url(&game(), None, None), "index.html?mode=game");
        // The page needs the player's name to merge the relay's copy of them into their own card.
        assert_eq!(
            window_url(&game(), None, Some("Ana Ñ")),
            "index.html?mode=game&name=Ana%20%C3%91"
        );
    }

    #[test]
    fn the_launcher_opens_on_its_own_screen() {
        assert_eq!(
            window_url(&args(&[]).expect("args"), None, None),
            "index.html"
        );
        assert_eq!(
            window_url(&args(&["--png", "p.png"]).expect("args"), None, None),
            "index.html?png=1"
        );
    }
}
