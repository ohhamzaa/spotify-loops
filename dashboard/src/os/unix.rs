//! Shared by Linux and macOS.
use super::LocalTime;
use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

pub fn home() -> PathBuf { std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| ".".into()) }

pub fn local_time() -> LocalTime {
    let now = crate::util::now_ms();
    let secs = (now / 1000) as libc::time_t;
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut t) };
    LocalTime {
        weekday_mon0: (t.tm_wday as usize + 6) % 7, // 0 = Sunday
        hour: t.tm_hour as u16,
        minute: t.tm_min as u16,
        second: t.tm_sec.min(59) as u16,
        ms: (now % 1000) as u16,
        date: format!("{:04}-{:02}-{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday),
    }
}

pub fn end_processes(pids: &[u32], force: bool) {
    for &p in pids { unsafe { libc::kill(p as libc::pid_t, if force { libc::SIGKILL } else { libc::SIGTERM }) }; }
}

/// Start something that outlives us and doesn't hold on to our terminal.
pub fn spawn_detached(c: &mut Command) -> bool {
    match c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn() {
        // Collect it when it exits, or it would linger as a "zombie" process.
        Ok(mut child) => { std::thread::spawn(move || child.wait()); true }
        Err(_) => false,
    }
}

pub fn open_path(what: impl AsRef<OsStr>) { spawn_detached(Command::new(super::imp::OPENER).arg(what)); }

/// Keep the computer awake while a loop runs (the screen can still turn off).
/// The helper watches our process, so it goes away even if we crash.
pub fn keep_awake(on: bool) {
    static HELPER: Mutex<Option<Child>> = Mutex::new(None);
    let mut h = HELPER.lock().unwrap();
    if let Some(mut c) = h.take() { let _ = c.kill(); let _ = c.wait(); }
    if on { *h = super::imp::awake_command(std::process::id()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok(); }
}

/// The window manager draws the title bar.
pub fn style_title_bar(_title: &str) -> bool { true }
pub fn close_window(_title: &str) {}
/// Uninstalling starts from a button that already asked.
pub fn confirm(_msg: &str) -> bool { true }
