#![windows_subsystem = "windows"]

mod audio;
mod config;
mod engine;
mod ui;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use eframe::egui;

fn main() -> eframe::Result {
    let minimized = std::env::args().any(|a| a == "--minimized");
    let settings = config::Settings::load();
    let shared = Arc::new(audio::Shared::default());
    shared.enabled.store(settings.enabled, Relaxed);
    *shared.settings.lock().unwrap() = settings;

    let (rgba, size) = ui::icon_rgba(64);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Voice Isolation")
            .with_inner_size([340.0, 360.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(egui::IconData { rgba, width: size, height: size }),
        ..Default::default()
    };
    eframe::run_native(
        "Voice Isolation",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            audio::spawn(shared.clone(), move || ctx.request_repaint());
            Ok(Box::new(ui::App::new(cc, shared, minimized)))
        }),
    )
}
