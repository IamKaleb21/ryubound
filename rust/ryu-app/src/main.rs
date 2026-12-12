//! `ryu`: the one-window launcher for Boundless Black 2.
//!
//! The window picks the ROM, the save and the session, remembers them in
//! `~/.config/ryu/config.toml`, and on Play closes itself and opens the game in
//! the same process. Hosting a room starts the relay on a background thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use ryu_app::addr;
use ryu_app::config::{self, Config};
use ryu_app::corepath;
use ryu_app::launch::{self, Play};
use ryu_app::netip;
use ryu_app::relay;

const USAGE: &str = "\
usage: ryu [--smoke]

  --smoke      open the launcher, log that the window works, close it again
  -h, --help   print this help

Everything else happens in the window: choose the ROM and the save, then Play.";

const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(220, 90, 80);

fn main() {
    let smoke = match parse_args(std::env::args().skip(1)) {
        Ok(smoke) => smoke,
        Err(err) => {
            eprintln!("ryu: {err}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    let config = Config::load();
    let core = corepath::find();
    match &core {
        Ok(path) => eprintln!("ryu: core {}", path.display()),
        Err(message) => eprintln!("ryu: {message}"),
    }
    let out: Arc<Mutex<Option<Play>>> = Arc::new(Mutex::new(None));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([520.0, 440.0])
            .with_min_inner_size([420.0, 400.0])
            .with_title("Ryu - Boundless Black 2"),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Ryu",
        options,
        Box::new({
            let out = Arc::clone(&out);
            move |_cc| Ok(Box::new(Launcher::new(config, core, out, smoke)))
        }),
    );
    if let Err(err) = result {
        fail(&format!("The window could not start: {err}"));
        return;
    }

    let play = out.lock().expect("launcher state").take();
    if let Some(play) = play {
        play_game(play);
    }
}

/// `Ok(true)` for `--smoke`; `--help` exits here.
fn parse_args(args: impl Iterator<Item = String>) -> Result<bool, String> {
    let mut smoke = false;
    for arg in args {
        match arg.as_str() {
            "--smoke" => smoke = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => return Err(format!("unexpected argument: {other}")),
        }
    }
    Ok(smoke)
}

struct Launcher {
    cfg: Config,
    /// Where the core was found, or why it was not.
    core: Result<PathBuf, String>,
    /// The ROM header check for the remembered ROM, until it is chosen again.
    rom_state: Option<Result<(), String>>,
    error: Option<String>,
    out: Arc<Mutex<Option<Play>>>,
    smoke: bool,
    started: Instant,
    /// `--smoke` bookkeeping: the open line is printed once, and so is the closing one.
    logged: bool,
    closing: bool,
    /// A file dialog open on its own thread (so the window keeps answering the compositor).
    picking: Option<(Pick, Receiver<Option<PathBuf>>)>,
}

/// Which field an open file dialog fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Rom,
    Sav,
}

impl Launcher {
    fn new(
        cfg: Config,
        core: Result<PathBuf, String>,
        out: Arc<Mutex<Option<Play>>>,
        smoke: bool,
    ) -> Launcher {
        let rom_state = cfg.rom.as_ref().map(|path| ryu_app::rom::check(path));
        Launcher {
            cfg,
            core,
            rom_state,
            error: None,
            out,
            smoke,
            started: Instant::now(),
            logged: false,
            closing: false,
            picking: None,
        }
    }

    /// Play is only offered once everything the game needs is in place.
    fn ready(&self) -> bool {
        self.core.is_ok()
            && self.rom_state.as_ref().is_some_and(Result::is_ok)
            && !self.cfg.name.trim().is_empty()
    }

    fn choose_rom(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Nintendo DS ROM", &["nds"])
            .set_title("Choose the Boundless Black 2 ROM");
        if let Some(dir) = self.cfg.rom.as_ref().and_then(|path| path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        self.open_dialog(Pick::Rom, dialog);
    }

    fn choose_sav(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Battery save", &["sav"])
            .set_title("Choose the save (or leave empty for a new game)");
        if let Some(dir) = self
            .cfg
            .sav
            .as_ref()
            .or(self.cfg.rom.as_ref())
            .and_then(|path| path.parent())
        {
            dialog = dialog.set_directory(dir);
        }
        self.open_dialog(Pick::Sav, dialog);
    }

    /// Run the (blocking) native dialog on its own thread; `poll_dialog` picks up the answer.
    fn open_dialog(&mut self, pick: Pick, dialog: rfd::FileDialog) {
        if self.picking.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(dialog.pick_file());
        });
        self.picking = Some((pick, rx));
    }

    /// Apply a finished dialog's choice; keep repainting while one is open.
    fn poll_dialog(&mut self, ctx: &egui::Context) {
        let Some((pick, rx)) = &self.picking else {
            return;
        };
        let pick = *pick;
        match rx.try_recv() {
            Ok(choice) => {
                self.picking = None;
                if let Some(path) = choice {
                    match pick {
                        Pick::Rom => {
                            self.rom_state = Some(ryu_app::rom::check(&path));
                            self.cfg.rom = Some(path);
                        }
                        Pick::Sav => self.cfg.sav = Some(path),
                    }
                }
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => self.picking = None,
        }
    }

    /// Validate, start the relay when hosting, remember the form, close the window.
    fn play(&mut self, ctx: &egui::Context) {
        self.error = None;
        let core = match &self.core {
            Ok(core) => core.clone(),
            Err(message) => {
                self.error = Some(message.clone());
                return;
            }
        };
        let play = match launch::plan(&self.cfg, &core, &config::backup_dir()) {
            Ok(play) => play,
            Err(message) => {
                self.error = Some(message);
                return;
            }
        };
        if play.host
            && let Err(message) = relay::start(addr::DEFAULT_PORT)
        {
            self.error = Some(message);
            return;
        }
        if let Err(err) = self.cfg.save() {
            eprintln!("ryu: could not save the form: {err}");
        }
        *self.out.lock().expect("launcher state") = Some(play);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn open_teams(&mut self) {
        let url = launch::teams_page(&self.cfg);
        if let Err(message) = open_url(&url) {
            self.error = Some(message);
        }
    }

    /// `--smoke`: prove the window opens on this display, then close it.
    fn tick_smoke(&mut self, ctx: &egui::Context) {
        if !self.logged {
            self.logged = true;
            eprintln!("smoke: launcher window open");
        }
        if self.started.elapsed() < Duration::from_millis(900) {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if !self.closing {
            self.closing = true;
            eprintln!("smoke: closing the launcher");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for Launcher {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.smoke {
            self.tick_smoke(ui.ctx());
        }
        self.poll_dialog(ui.ctx());
        let picking = self.picking.is_some();
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Boundless Black 2");
            ui.label("Play with friends from one window.");
            ui.add_space(10.0);

            egui::Grid::new("form")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label("ROM");
                    ui.horizontal(|ui| {
                        match &self.cfg.rom {
                            Some(path) => {
                                let label = file_label(path);
                                ui.add(egui::Label::new(label).truncate())
                                    .on_hover_text(path.display().to_string());
                            }
                            None => {
                                ui.add(egui::Label::new("No ROM chosen").truncate());
                            }
                        }
                        if ui
                            .add_enabled(!picking, egui::Button::new("Choose…"))
                            .clicked()
                        {
                            self.choose_rom();
                        }
                    });
                    ui.end_row();

                    ui.label("Save");
                    ui.horizontal(|ui| {
                        match &self.cfg.sav {
                            Some(path) => {
                                let label = file_label(path);
                                ui.add(egui::Label::new(label).truncate())
                                    .on_hover_text(path.display().to_string());
                            }
                            None => {
                                ui.add(egui::Label::new("New game (no save)").truncate());
                            }
                        }
                        if ui
                            .add_enabled(!picking, egui::Button::new("Choose…"))
                            .clicked()
                        {
                            self.choose_sav();
                        }
                        if self.cfg.sav.is_some() && ui.button("Clear").clicked() {
                            self.cfg.sav = None;
                        }
                    });
                    ui.end_row();

                    ui.label("Name");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cfg.name)
                            .desired_width(180.0)
                            .hint_text("Player"),
                    );
                    ui.end_row();
                });

            if let Some(Err(message)) = &self.rom_state {
                ui.add_space(4.0);
                ui.colored_label(ERROR_COLOR, message);
            }
            if let Err(message) = &self.core {
                ui.add_space(4.0);
                ui.colored_label(ERROR_COLOR, message);
            }
            ui.add_space(4.0);
            ui.label("A backup of the save is made before each session.");

            ui.add_space(10.0);
            ui.label("Mode");
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.cfg.host, true, "Create room");
                ui.radio_value(&mut self.cfg.host, false, "Join");
            });
            if self.cfg.host {
                let address = netip::host_url(netip::lan_ipv4(), addr::DEFAULT_PORT);
                ui.horizontal(|ui| {
                    ui.label("Friends type:");
                    ui.monospace(&address);
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(address.clone());
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label("Friend's address:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cfg.join)
                            .desired_width(240.0)
                            .hint_text("192.168.1.5 or ws://host:7878/ws"),
                    );
                });
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.ready(), egui::Button::new("Play"))
                    .clicked()
                {
                    self.play(ui.ctx());
                }
                if ui.button("Teams").clicked() {
                    self.open_teams();
                }
            });
            if let Some(error) = &self.error {
                ui.add_space(6.0);
                ui.colored_label(ERROR_COLOR, error);
            }

            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(format!("Remembered in {}", Config::path().display()))
                    .small()
                    .weak(),
            );
        });
    }

    /// Closing the window remembers the form even when Play was not pressed.
    ///
    /// eframe's default renderer is wgpu, so this is the non-`glow` signature.
    fn on_exit(&mut self) {
        if let Err(err) = self.cfg.save() {
            eprintln!("ryu: could not save the form: {err}");
        }
    }
}

/// Just the file name; the full path is on hover.
fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Open `url` in the default browser.
fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_child| ())
        .map_err(|err| format!("Could not open {url}: {err}"))
}

/// Run the game in this process, once the launcher window is gone.
fn play_game(play: Play) {
    eprintln!(
        "ryu: playing {} with {} (relay {})",
        play.rom.display(),
        play.core.display(),
        play.relay_url
    );
    let mut args = ryu_frontend::Args::new(&play.core, &play.rom);
    args.sav = play.sav.clone();
    args.relay = Some(ryu_frontend::net::RelayConfig {
        url: play.relay_url.clone(),
        room: addr::ROOM.to_string(),
        player: play.name.clone(),
    });
    args.backup_dir = Some(play.backup_dir.clone());
    if let Err(err) = ryu_frontend::run(args) {
        fail(&err);
    }
}

/// Show a startup or game error in a native dialog instead of only stderr.
fn fail(message: &str) {
    eprintln!("ryu: {message}");
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Ryu")
        .set_description(message)
        .show();
}
