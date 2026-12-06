// Hide the console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod builtin;
mod model;
mod plan;
mod runner;
mod settings;
mod ui;

#[cfg(all(test, windows))]
mod e2e_tests;
#[cfg(test)]
mod plan_tests;

fn main() -> eframe::Result<()> {
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Copy/Backup Manager")
        // Folder name for the saved window layout (%APPDATA%\CopyBackupManager\data).
        .with_app_id("CopyBackupManager")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([1024.0, 640.0]);
    // Title-bar / taskbar icon. The .exe file icon itself is embedded by build.rs.
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/app_icon.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        // Reopen at the last window size, position and maximized state.
        persist_window: true,
        ..Default::default()
    };
    eframe::run_native(
        "Copy/Backup Manager",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)))),
    )
}
