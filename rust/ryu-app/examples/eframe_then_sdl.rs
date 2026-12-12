//! Check that an SDL window opens after eframe's event loop has returned in the same process — the
//! order `ryu` uses (launcher first, then the game window). Opens each window for about a second.
//! Run: `cargo run --release --example eframe_then_sdl`.

use std::time::{Duration, Instant};

struct CloseSoon(Instant);

impl eframe::App for CloseSoon {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        ui.label("launcher");
        if self.0.elapsed() > Duration::from_secs(1) {
            ui.ctx()
                .send_viewport_cmd(eframe::egui::ViewportCommand::Close);
        }
        ui.ctx().request_repaint();
    }
}

fn main() -> Result<(), String> {
    eframe::run_native(
        "eframe-then-sdl",
        eframe::NativeOptions::default(),
        Box::new(|_cc| Ok(Box::new(CloseSoon(Instant::now())))),
    )
    .map_err(|e| format!("eframe: {e}"))?;
    println!("eframe: closed");

    let sdl = sdl3::init().map_err(|e| format!("sdl init: {e}"))?;
    let video = sdl.video().map_err(|e| format!("sdl video: {e}"))?;
    let window = video
        .window("sdl after eframe", 512, 384)
        .build()
        .map_err(|e| format!("sdl window: {e}"))?;
    let mut canvas = window.into_canvas();
    let mut events = sdl.event_pump().map_err(|e| format!("sdl events: {e}"))?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(1) {
        for _ in events.poll_iter() {}
        canvas.set_draw_color(sdl3::pixels::Color::RGB(20, 120, 80));
        canvas.clear();
        canvas.present();
        std::thread::sleep(Duration::from_millis(16));
    }
    println!(
        "sdl: window opened and rendered after eframe (driver {})",
        video.current_video_driver()
    );
    Ok(())
}
