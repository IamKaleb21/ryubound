//! `ryu`: the one-window launcher for Boundless Black 2.
//!
//! The window picks the ROM, the save and the session, remembers them in
//! `~/.config/ryu/config.toml`, and on Play closes itself and opens the game in
//! the same process. Hosting a room starts the relay on a background thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Align, Color32, CornerRadius, Layout, Margin, RichText, Stroke, StrokeKind, vec2};

use ryu_app::cli::{self, Run};
use ryu_app::config::{self, Config};
use ryu_app::launch::{self, Play};
use ryu_app::theme::{self, Waiting};
use ryu_app::{addr, corepath, netip, relay, rom};

const USAGE: &str = "\
usage: ryu [--smoke | --smoke-shot <file.png>]

  --smoke              open the launcher, log that the window works, close it again
  --smoke-shot <file>  save a PNG of this window alone, then close (for checks)
  -h, --help           print this help

Everything else happens in the window: choose the ROM and the save, then Play.";

fn main() {
    let run = match cli::parse(std::env::args().skip(1)) {
        Ok(run) => run,
        Err(err) => {
            eprintln!("ryu: {err}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if run == Run::Help {
        println!("{USAGE}");
        return;
    }

    let config = Config::load();
    let core = corepath::find();
    match &core {
        Ok(path) => eprintln!("ryu: core {}", path.display()),
        Err(message) => eprintln!("ryu: {message}"),
    }
    let out: Arc<Mutex<Option<Play>>> = Arc::new(Mutex::new(None));
    let shot_written = Arc::new(AtomicBool::new(false));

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
            let run = run.clone();
            let shot_written = Arc::clone(&shot_written);
            move |cc| {
                install_style(&cc.egui_ctx);
                Ok(Box::new(Launcher::new(config, core, out, run, shot_written)))
            }
        }),
    );
    if let Err(err) = result {
        fail(&format!("The window could not start: {err}"));
        return;
    }

    if let Run::SmokeShot(path) = &run
        && !shot_written.load(Ordering::Relaxed)
    {
        fail(&format!(
            "The screenshot could not be written: {}",
            path.display()
        ));
        return;
    }

    let play = out.lock().expect("launcher state").take();
    if let Some(play) = play {
        play_game(play);
    }
}

/// The palette and type scale the whole window uses.
fn install_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (egui::TextStyle::Heading, egui::FontId::proportional(24.0)),
            (egui::TextStyle::Body, egui::FontId::proportional(15.0)),
            (egui::TextStyle::Button, egui::FontId::proportional(13.5)),
            (egui::TextStyle::Small, egui::FontId::proportional(12.0)),
            (egui::TextStyle::Monospace, egui::FontId::monospace(14.0)),
        ]
        .into();
        style.spacing.item_spacing = vec2(9.0, 6.0);
        style.spacing.button_padding = vec2(12.0, 5.0);
        style.spacing.interact_size = vec2(0.0, 26.0);
        style.spacing.text_edit_width = 200.0;

        let visuals = &mut style.visuals;
        visuals.dark_mode = true;
        visuals.panel_fill = theme::BG_TOP;
        visuals.window_fill = theme::SURFACE;
        visuals.faint_bg_color = theme::SURFACE;
        visuals.extreme_bg_color = theme::BG_BOTTOM;
        visuals.hyperlink_color = theme::ACCENT;
        visuals.selection.bg_fill = theme::ACCENT.gamma_multiply(0.30);
        visuals.selection.stroke = Stroke::new(1.0, theme::TEXT);
        visuals.text_cursor.stroke = Stroke::new(2.0, theme::ACCENT);

        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_fill = theme::SURFACE;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, theme::BORDER);
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, theme::TEXT);
        widgets.noninteractive.corner_radius = CornerRadius::same(8);

        widgets.inactive.bg_fill = theme::SURFACE_RAISED;
        widgets.inactive.weak_bg_fill = theme::SURFACE_RAISED;
        widgets.inactive.bg_stroke = Stroke::new(1.0, theme::BORDER);
        widgets.inactive.fg_stroke = Stroke::new(1.0, theme::TEXT);
        widgets.inactive.corner_radius = CornerRadius::same(8);

        widgets.hovered.bg_fill = theme::SURFACE_HOVER;
        widgets.hovered.weak_bg_fill = theme::SURFACE_HOVER;
        widgets.hovered.bg_stroke = Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.55));
        widgets.hovered.fg_stroke = Stroke::new(1.0, theme::TEXT);
        widgets.hovered.corner_radius = CornerRadius::same(8);

        widgets.active.bg_fill = theme::ACCENT.gamma_multiply(0.22);
        widgets.active.weak_bg_fill = theme::ACCENT.gamma_multiply(0.22);
        widgets.active.bg_stroke = Stroke::new(1.0, theme::ACCENT);
        widgets.active.fg_stroke = Stroke::new(1.0, theme::ACCENT);
        widgets.active.corner_radius = CornerRadius::same(8);
        widgets.open.corner_radius = CornerRadius::same(8);
    });
}

struct Launcher {
    cfg: Config,
    /// Where the core was found, or why it was not.
    core: Result<PathBuf, String>,
    /// The ROM header check for the remembered ROM, until it is chosen again.
    rom_state: Option<Result<(), String>>,
    error: Option<String>,
    out: Arc<Mutex<Option<Play>>>,
    run: Run,
    started: Instant,
    /// `--smoke` bookkeeping: the open line is printed once, and so is the closing one.
    logged: bool,
    closing: bool,
    /// A file dialog open on its own thread (so the window keeps answering the compositor).
    picking: Option<(Pick, Receiver<Option<PathBuf>>)>,
    /// `--smoke-shot` bookkeeping, when this run is one.
    shot: Option<Shot>,
    /// The address friends type, looked up once when it is first shown.
    address: Option<String>,
    /// When Copy was last pressed, for its "Copied" feedback.
    copied: Option<Instant>,
    /// Last frame's column height, so a tall window can centre it.
    column_height: f32,
}

/// Which field an open file dialog fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Rom,
    Sav,
}

/// A `--smoke-shot` run: wait a few frames, ask egui for this window's pixels, save them.
struct Shot {
    path: PathBuf,
    frames: u32,
    requested: bool,
    written: Arc<AtomicBool>,
    closing: bool,
}

impl Launcher {
    fn new(
        cfg: Config,
        core: Result<PathBuf, String>,
        out: Arc<Mutex<Option<Play>>>,
        run: Run,
        shot_written: Arc<AtomicBool>,
    ) -> Launcher {
        let rom_state = cfg.rom.as_ref().map(|path| rom::check(path));
        let shot = match &run {
            Run::SmokeShot(path) => Some(Shot {
                path: path.clone(),
                frames: 0,
                requested: false,
                written: shot_written,
                closing: false,
            }),
            _ => None,
        };
        Launcher {
            cfg,
            core,
            rom_state,
            error: None,
            out,
            run,
            started: Instant::now(),
            logged: false,
            closing: false,
            picking: None,
            shot,
            address: None,
            copied: None,
            column_height: 0.0,
        }
    }

    /// What still stands between the player and Play.
    fn waiting(&self) -> Waiting {
        theme::waiting(
            self.core.is_ok(),
            self.rom_state.as_ref(),
            &self.cfg.name,
            self.picking.is_some(),
        )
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
                            self.rom_state = Some(rom::check(&path));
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

    /// The room address friends type, looked up the first time hosting is shown.
    fn address(&mut self) -> String {
        self.address
            .get_or_insert_with(|| netip::host_url(netip::lan_ipv4(), addr::DEFAULT_PORT))
            .clone()
    }

    fn tick(&mut self, ctx: &egui::Context) {
        if matches!(self.run, Run::Smoke) {
            self.tick_smoke(ctx);
        } else if matches!(self.run, Run::SmokeShot(_)) {
            self.tick_shot(ctx);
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

    /// `--smoke-shot`: let the window settle, save its own pixels as a PNG, then close.
    fn tick_shot(&mut self, ctx: &egui::Context) {
        const SETTLE_FRAMES: u32 = 4;
        let Some(shot) = &mut self.shot else {
            return;
        };
        shot.frames += 1;
        if !shot.requested {
            if shot.frames < SETTLE_FRAMES {
                ctx.request_repaint();
                return;
            }
            shot.requested = true;
            eprintln!("smoke: launcher window open");
            let path = shot.path.clone();
            let written = Arc::clone(&shot.written);
            ctx.request_screenshot(move |pixels| match save_png(&path, &pixels) {
                Ok(()) => written.store(true, Ordering::Relaxed),
                Err(message) => eprintln!("ryu: {message}"),
            });
            ctx.request_repaint();
            return;
        }
        if shot.written.load(Ordering::Relaxed) && !shot.closing {
            shot.closing = true;
            eprintln!("smoke: saved {}", shot.path.display());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !shot.closing && self.started.elapsed() > Duration::from_secs(10) {
            shot.closing = true;
            eprintln!("ryu: the screenshot never arrived");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !shot.closing {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.add_space(11.0);
        ui.horizontal(|ui| {
            mark(ui, 28.0);
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                    RichText::new(rom::NAME)
                        .size(22.0)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.label(
                    RichText::new("Play with friends from one window.")
                        .size(12.5)
                        .color(theme::MUTED),
                );
            });
        });
        ui.add_space(9.0);
    }

    /// The choices: the game, then the room.
    fn setup(&mut self, ui: &mut egui::Ui) {
        let picking = self.picking.is_some();
        let rom_name = self.cfg.rom.as_ref().map(|path| file_label(path));
        let rom_path = self.cfg.rom.as_ref().map(|path| path.display().to_string());
        let rom_error = match &self.rom_state {
            Some(Err(message)) => Some(message.clone()),
            _ => None,
        };
        let rom_tone = if rom_error.is_some() {
            theme::ERROR
        } else {
            theme::READY
        };
        let sav_name = self.cfg.sav.as_ref().map(|path| file_label(path));
        let sav_path = self.cfg.sav.as_ref().map(|path| path.display().to_string());
        let has_sav = self.cfg.sav.is_some();
        let copied = self.copied.map(|at| at.elapsed());
        let copied_recently = copied.is_some_and(|age| age < theme::COPIED_FOR);
        let hosting = self.cfg.host;
        let address = if hosting {
            Some(self.address())
        } else {
            None
        };

        card(ui, |ui| {
            row(ui, "ROM", |ui| {
                if ui.add_enabled(!picking, button("Choose…")).clicked() {
                    self.choose_rom();
                }
                value(ui, |ui| match &rom_name {
                    Some(name) => {
                        dot(ui, rom_tone);
                        let label =
                            egui::Label::new(RichText::new(name).size(14.0).color(theme::TEXT))
                                .truncate();
                        let response = ui.add(label);
                        if let Some(full) = &rom_path {
                            response.on_hover_text(full);
                        }
                    }
                    None => {
                        ui.label(
                            RichText::new("No ROM chosen")
                                .size(14.0)
                                .color(theme::MUTED),
                        );
                    }
                });
            });
            if let Some(message) = &rom_error {
                inline_error(ui, message);
            }

            row(ui, "Save", |ui| {
                if ui.add_enabled(!picking, button("Choose…")).clicked() {
                    self.choose_sav();
                }
                if has_sav && ui.add_enabled(!picking, button("Clear")).clicked() {
                    self.cfg.sav = None;
                }
                value(ui, |ui| match &sav_name {
                    Some(name) => {
                        let label =
                            egui::Label::new(RichText::new(name).size(14.0).color(theme::TEXT))
                                .truncate();
                        let response = ui.add(label);
                        if let Some(full) = &sav_path {
                            response.on_hover_text(full);
                        }
                    }
                    None => {
                        ui.label(
                            RichText::new("New game (no save)")
                                .size(14.0)
                                .color(theme::MUTED),
                        );
                    }
                });
            });

            row(ui, "Name", |ui| {
                value(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cfg.name)
                            .desired_width(200.0)
                            .hint_text("Player"),
                    );
                });
            });

            ui.add_space(8.0);
            divider(ui);
            ui.add_space(8.0);

            row(ui, "Room", |ui| {
                value(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if segment(ui, hosting, "Create room").clicked() {
                        self.cfg.host = true;
                    }
                    if segment(ui, !hosting, "Join").clicked() {
                        self.cfg.host = false;
                    }
                });
            });

            match address {
                Some(address) => row(ui, "Friends", |ui| {
                    value(ui, |ui| {
                        egui::Frame::new()
                            .fill(theme::BG_BOTTOM)
                            .stroke(Stroke::new(1.0, theme::BORDER))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(9, 4))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&address)
                                        .monospace()
                                        .size(13.5)
                                        .color(theme::ACCENT),
                                );
                            });
                        if ui.add(button(theme::copy_label(copied))).clicked() {
                            ui.ctx().copy_text(address.clone());
                            self.copied = Some(Instant::now());
                        }
                    });
                }),
                None => row(ui, "Friend", |ui| {
                    value(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cfg.join)
                                .desired_width(ui.available_width())
                                .hint_text("192.168.1.5 or ws://host:7878/ws"),
                        );
                    });
                }),
            }

            if copied_recently {
                ui.ctx()
                    .request_repaint_after(theme::COPIED_FOR - copied.unwrap_or_default());
            }
        });
    }

    /// The one primary action beside the quiet one, then what is still missing.
    fn start(&mut self, ui: &mut egui::Ui) {
        let waiting = self.waiting();
        let ready = waiting == Waiting::Nothing;
        ui.add_space(9.0);
        if let Err(message) = &self.core.clone() {
            inline_error(ui, message);
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let teams = 78.0;
            let play_width = (ui.available_width() - teams - 8.0).max(140.0);
            let play = egui::Button::new((
                egui::Atom::grow(),
                RichText::new("Play").size(17.0).strong().color(if ready {
                    theme::ON_ACCENT
                } else {
                    theme::FAINT
                }),
                egui::Atom::grow(),
            ))
            .fill(if ready {
                theme::ACCENT
            } else {
                theme::SURFACE_RAISED
            })
            .corner_radius(CornerRadius::same(10))
            .min_size(vec2(play_width, 40.0));
            if ui.add_enabled(ready, play).clicked() {
                self.play(ui.ctx());
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("Teams").size(13.5).color(theme::TEXT))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0, theme::BORDER))
                        .corner_radius(CornerRadius::same(10))
                        .min_size(vec2(teams, 40.0)),
                )
                .clicked()
            {
                self.open_teams();
            }
        });
        if let Some(hint) = waiting.hint() {
            ui.add_space(6.0);
            ui.label(RichText::new(hint).size(12.0).color(theme::MUTED));
        }
        if let Some(error) = &self.error {
            inline_error(ui, error);
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new("A backup of the save is made before each session.")
                    .size(11.5)
                    .color(theme::FAINT),
            );
            let path = Config::path();
            let remembered = egui::Label::new(
                RichText::new(format!("Remembered in {}", path.display()))
                    .size(11.5)
                    .color(theme::FAINT),
            )
            .truncate();
            ui.add(remembered)
                .on_hover_text(path.display().to_string());
        });
    }

}

impl eframe::App for Launcher {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let _ = self.window(ui);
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

impl Launcher {
    /// Paint the whole window and return the column's size, for the fit check.
    fn window(&mut self, ui: &mut egui::Ui) -> egui::Vec2 {
        let ctx = ui.ctx().clone();
        self.tick(&ctx);
        self.poll_dialog(&ctx);
        paint_background(ui);
        let mut measured = egui::Vec2::ZERO;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = theme::column_width(ui.available_width());
                let gutter = ((ui.available_width() - width) * 0.5).max(0.0);
                // A tall window (a tiled, full-screen one) centres the column instead of
                // leaving it stranded at the top; a short one scrolls.
                let spare = (ui.available_height() - self.column_height).max(0.0);
                ui.add_space(spare * 0.5);
                let column = ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(gutter);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        self.header(ui);
                        self.setup(ui);
                        self.start(ui);
                        ui.add_space(6.0);
                    })
                });
                measured = vec2(width, column.inner.response.rect.height());
            });
        self.column_height = measured.y;
        measured
    }
}

/// The icon's gradient behind the whole window, so a full-screen window is one page.
fn paint_background(ui: &egui::Ui) {
    let rect = ui.max_rect();
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), theme::BG_TOP);
    mesh.colored_vertex(rect.right_top(), theme::BG_TOP);
    mesh.colored_vertex(rect.left_bottom(), theme::BG_BOTTOM);
    mesh.colored_vertex(rect.right_bottom(), theme::BG_BOTTOM);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// The panel the fields sit in.
fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(15, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

/// One form row: a fixed label column, then the row's own content. Content adds its
/// trailing buttons first (they land on the right), then its value via [`value`].
fn row(ui: &mut egui::Ui, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.allocate_ui_with_layout(
            vec2(42.0, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(RichText::new(label).size(12.0).color(theme::MUTED));
            },
        );
        let rest = ui.available_width().max(60.0);
        ui.allocate_ui_with_layout(
            vec2(rest, 24.0),
            Layout::right_to_left(Align::Center),
            content,
        );
    });
}

/// The value part of a row: fills what is left, aligned left.
fn value(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().max(40.0);
    ui.allocate_ui_with_layout(
        vec2(width, 24.0),
        Layout::left_to_right(Align::Center),
        content,
    );
}

/// A quiet button for a row's trailing control.
fn button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).size(13.0).color(theme::TEXT))
        .min_size(vec2(70.0, 24.0))
        .corner_radius(CornerRadius::same(8))
}

/// One half of the room choice: the current one in the accent, the other at rest.
fn segment(ui: &mut egui::Ui, selected: bool, text: &str) -> egui::Response {
    let (label, fill) = if selected {
        (
            RichText::new(text).size(13.5).strong().color(theme::ON_ACCENT),
            theme::ACCENT,
        )
    } else {
        (
            RichText::new(text).size(13.5).color(theme::TEXT),
            theme::SURFACE_HOVER,
        )
    };
    ui.add(
        egui::Button::new(label)
            .fill(fill)
            .min_size(vec2(100.0, 24.0))
            .corner_radius(CornerRadius::same(8)),
    )
}

/// A hairline between the two groups in the panel.
fn divider(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), egui::Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, theme::BORDER));
}

/// A small state dot: green when the ROM is the right game, red when it is not.
fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 9.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// Something the player has to fix: one red line, where the problem is.
fn inline_error(ui: &mut egui::Ui, message: &str) {
    ui.add_space(3.0);
    ui.add(egui::Label::new(RichText::new(message).size(12.0).color(theme::ERROR)).wrap());
}

/// The app mark: the icon's two screens, drawn rather than shipped as a bitmap.
fn mark(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let painter = ui.painter();
    let radius = CornerRadius::same(10);
    painter.rect_filled(rect, radius, theme::SURFACE_RAISED);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, theme::BORDER),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(size * 0.21);
    let gap = size * 0.10;
    let screen = vec2(inner.width(), (inner.height() - gap) * 0.5);
    let top = egui::Rect::from_min_size(inner.min, screen);
    let bottom = egui::Rect::from_min_size(inner.min + vec2(0.0, screen.y + gap), screen);
    painter.rect_stroke(
        top,
        CornerRadius::same(3),
        Stroke::new(1.5, theme::ACCENT),
        StrokeKind::Inside,
    );
    painter.rect_filled(bottom, CornerRadius::same(3), theme::READY);
}

/// Just the file name; the full path is on hover.
fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Save egui's own window pixels (never the desktop) as a PNG.
fn save_png(path: &Path, shot: &egui::ColorImage) -> Result<(), String> {
    let [width, height] = shot.resolution();
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in shot.pixels() {
        rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
    }
    image::save_buffer(
        path,
        &rgba,
        width as u32,
        height as u32,
        image::ColorType::Rgba8,
    )
    .map_err(|err| format!("Cannot write {}: {err}", path.display()))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn launcher(core: Result<PathBuf, String>) -> Launcher {
        Launcher::new(
            Config::default(),
            core,
            Arc::new(Mutex::new(None)),
            Run::Window,
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// Lay the window out without a display, and return the column's size.
    fn lay_out(mut launcher: Launcher, size: egui::Vec2) -> egui::Vec2 {
        let ctx = egui::Context::default();
        install_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut measured = egui::Vec2::ZERO;
        // Two passes: a tall window centres the column using the previous frame's height.
        for _ in 0..2 {
            let mut output = ctx.run_ui(input.clone(), |ui| measured = launcher.window(ui));
            output.textures_delta.clear();
        }
        measured
    }

    #[test]
    fn the_launcher_fits_the_window_it_opens_with() {
        let mut launcher = launcher(Ok(PathBuf::from("/opt/ryu/melondsds_libretro.so")));
        launcher.cfg.rom = Some(PathBuf::from("/games/Boundless Black 2.nds"));
        launcher.cfg.sav = Some(PathBuf::from("/games/Boundless Black 2.sav"));
        launcher.rom_state = Some(Ok(()));
        launcher.cfg.host = true;
        let column = lay_out(launcher, vec2(520.0, 440.0));
        assert!(
            column.y <= 440.0,
            "the column needs {} of the 440 available",
            column.y
        );
        assert!(
            column.x <= 520.0,
            "the column needs {} of the 520 available",
            column.x
        );
    }

    #[test]
    fn the_launcher_fits_while_the_form_is_still_empty() {
        let mut launcher = launcher(Err("melondsds_libretro.so was not found".to_string()));
        launcher.cfg.name = String::new();
        let column = lay_out(launcher, vec2(520.0, 440.0));
        assert!(
            column.y <= 440.0,
            "the empty form needs {} of the 440 available",
            column.y
        );
    }

    #[test]
    fn the_launcher_fits_with_a_wrong_rom() {
        let mut launcher = launcher(Ok(PathBuf::from("/opt/ryu/melondsds_libretro.so")));
        launcher.cfg.rom = Some(PathBuf::from("/games/HeartGold.nds"));
        launcher.rom_state = Some(Err(
            "This is not Boundless Black 2 (game code IREO).".to_string()
        ));
        let column = lay_out(launcher, vec2(520.0, 440.0));
        assert!(
            column.y <= 440.0,
            "the refusal needs {} of the 440 available",
            column.y
        );
    }

    #[test]
    fn a_narrow_window_keeps_the_column_inside_its_margins() {
        let available = 430.0;
        let column = lay_out(launcher(Ok(PathBuf::from("/opt/ryu/core.so"))), vec2(available, 400.0));
        assert!(
            column.x <= available - 2.0 * theme::MARGIN,
            "the column is {} wide in {available}",
            column.x
        );
    }
}
