#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod backend;
mod model;
mod util;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([860.0, 560.0])
            .with_title("rust-wa"),
        ..Default::default()
    };

    eframe::run_native(
        "rust-wa",
        options,
        Box::new(|cc| Ok(Box::new(app::RustWaApp::new(cc)))),
    )
}
