#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let initial_files: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .filter(|arg| !arg.to_string_lossy().starts_with('-'))
        .map(PathBuf::from)
        .collect();

    if let Err(err) = gerber_ui::run_desktop_app(initial_files) {
        log::error!("Failed to launch Gerber Viewer: {err}");
        std::process::exit(1);
    }
}
