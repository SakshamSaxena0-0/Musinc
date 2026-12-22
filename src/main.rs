#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console window in release

mod adb;
mod app;
mod config;
mod history;
#[cfg(windows)]
mod mtp;
mod phone;
mod sync;
mod ui_kit;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Musinc - Music Sync")
            .with_inner_size([1080.0, 800.0])
            .with_min_inner_size([980.0, 660.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Musinc",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
