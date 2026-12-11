mod app;
mod desktop;
mod i18n;
mod mpris;
mod personal;
mod theme;
mod update;
mod worker;

use std::path::PathBuf;

use app::App;
use eframe::egui;

fn log_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("oxitune")
        .join("crash.log")
}

fn write_log(message: &str) {
    let path = log_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, message);
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        write_log(&format!("Oxitune {}\n{info}\n", env!("CARGO_PKG_VERSION")));
    }));
}

fn main() -> eframe::Result<()> {
    // Launching again only brings the running window forward.
    let restarted = std::env::args().any(|arg| arg == update::RESTARTED);
    let Some(instance) = desktop::claim(restarted) else {
        return Ok(());
    };
    install_panic_hook();
    update::remove_leftover();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Oxitune")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([720.0, 480.0])
            .with_icon(std::sync::Arc::new(egui::IconData {
                rgba: theme::mark_rgba(256).unwrap_or_default(),
                width: 256,
                height: 256,
            })),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Oxitune",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc, instance)))),
    );
    if let Err(err) = &result {
        write_log(&format!("Oxitune failed to start: {err}"));
    }
    result
}
