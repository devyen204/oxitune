// Release builds on Windows are GUI programs: no console window behind them.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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

/// Whether the title bar of a window at this position could be reached.
fn on_a_monitor(x: f32, y: f32) -> bool {
    #[cfg(windows)]
    {
        use winsafe::{self as w, co, prelude::*};
        let title_bar = w::RECT {
            left: x as i32 + 100,
            top: y as i32 + 10,
            right: x as i32 + 200,
            bottom: y as i32 + 30,
        };
        // Not `MonitorFromPoint`: winsafe 0.0.24 answers "none" for points on screen.
        w::HMONITOR::MonitorFromRect(title_bar, co::MONITOR::DEFAULTTONULL) != w::HMONITOR::NULL
    }
    // Window managers elsewhere keep windows reachable themselves.
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        true
    }
}

fn main() -> eframe::Result<()> {
    // Launching again only brings the running window forward.
    let restarted = std::env::args().any(|arg| arg == update::RESTARTED);
    let Some(instance) = desktop::claim(restarted) else {
        return Ok(());
    };
    install_panic_hook();
    update::remove_leftover();

    let mut options = eframe::NativeOptions {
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
    if let Some(window) = app::load_settings()
        .window
        .filter(|window| window.is_usable())
    {
        let mut viewport = options
            .viewport
            .with_inner_size([window.width, window.height])
            .with_maximized(window.maximized);
        // A monitor may have been unplugged since.
        if on_a_monitor(window.x, window.y) {
            viewport = viewport.with_position([window.x, window.y]);
        }
        options.viewport = viewport;
    }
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
