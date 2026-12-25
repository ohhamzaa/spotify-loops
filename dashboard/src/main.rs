#![windows_subsystem = "windows"]
//! Spotify Loops: put songs on repeat for N minutes each, rotate, schedule, sleep timer.
//!   spotify-loops.exe            → dashboard (starts the engine if needed)
//!   spotify-loops.exe --daemon   → background engine only (what Windows starts at login)
//!   spotify-loops.exe --portable → dashboard, without installing itself first
//!   spotify-loops.exe --uninstall
mod bidi;
mod bridge;
mod engine;
mod icons;
mod install;
mod model;
mod patch;
mod plan;
mod ui;
mod util;

fn main() {
    let has = |f: &str| std::env::args().any(|a| a == f);
    if has("--daemon") {
        engine::run();
    } else if has("--uninstall") {
        install::uninstall();
    } else if has("--tour") || has("--portable") || !install::hand_over() {
        ui::run();
    }
}
