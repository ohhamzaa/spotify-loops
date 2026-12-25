//! Small shared helpers: paths, time, logging.
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub use crate::os::*;

pub const API: &str = "127.0.0.1:4790"; // engine control API (also the engine's single-instance lock)
/// Sent to GUI_LOCK to close the dashboard (just connecting brings it to the front).
pub const CLOSE_PLEASE: &[u8] = b"Q";
pub const GUI_LOCK: &str = "127.0.0.1:4791"; // dashboard single-instance lock + "focus me" ping

pub fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

pub fn data_dir() -> PathBuf {
    let d = config_base().join("spotify-loops");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn log(msg: &str) {
    let path = data_dir().join("engine.log");
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&path, data_dir().join("engine.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let t = local_time();
        let _ = writeln!(f, "[{} {:02}:{:02}:{:02}] {msg}", t.date, t.hour, t.minute, t.second);
    }
}

/// Local wall-clock minutes since 1970-01-01.
pub fn local_minutes() -> i64 {
    let t = local_time();
    let n = |a: usize, b: usize| t.date[a..b].parse::<i64>().unwrap_or(0);
    days_from_civil(n(0, 4), n(5, 7), n(8, 10)) * 1440 + t.hour as i64 * 60 + t.minute as i64
}
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Parse "HH:MM" (also "H:MM").
pub fn parse_hhmm(s: &str) -> Option<(u16, u16)> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.trim().parse::<u16>().ok()?, m.trim().parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

pub fn spotify_running() -> bool { !spotify_pids().is_empty() }

/// Close Spotify and wait until it's gone.
pub fn kill_spotify() {
    for round in 0..2 {
        end_processes(&spotify_pids(), round == 1);
        for _ in 0..30 {
            if !spotify_running() { std::thread::sleep(std::time::Duration::from_millis(300)); return; }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

pub fn spawn_self(args: &[&str]) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut c = std::process::Command::new(exe);
    c.args(args);
    spawn_detached(&mut c)
}

pub fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_days() {
        assert_eq!(super::days_from_civil(1970, 1, 1), 0);
        assert_eq!(super::days_from_civil(2026, 12, 25), 20812);
        assert_eq!(super::days_from_civil(2028, 3, 1) - super::days_from_civil(2028, 2, 28), 2);
        assert_eq!((super::local_minutes().div_euclid(1440) + 3).rem_euclid(7) as usize, super::local_time().weekday_mon0);
    }
}
