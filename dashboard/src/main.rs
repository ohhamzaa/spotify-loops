#![windows_subsystem = "windows"]
//! Spotify Loops: put songs on repeat for N minutes each, rotate, schedule, sleep timer.
//!   spotify-loops            → dashboard (starts the engine if needed)
//!   spotify-loops --daemon   → background engine only (starts at login)
//!   spotify-loops --portable → dashboard, without installing itself first
//!   spotify-loops --uninstall
mod bidi;
mod bridge;
mod engine;
mod icons;
mod install;
mod model;
mod os;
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
