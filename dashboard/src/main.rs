#![windows_subsystem = "windows"]
//! Spotify Loops: put songs on repeat for N minutes each, rotate, schedule, sleep timer.
//!   spotify-loops.exe            → dashboard (starts the engine if needed)
//!   spotify-loops.exe --daemon   → background engine only (what Windows starts at login)
mod bidi;
mod bridge;
mod engine;
mod icons;
mod model;
mod patch;
mod ui;
mod util;

fn main() {
    if std::env::args().any(|a| a == "--daemon") {
        engine::run();
    } else {
        ui::run();
    }
}
