//! Small Windows helpers: paths, time, logging, process watching, autostart.
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const API: &str = "127.0.0.1:4790"; // engine control API (also the engine's single-instance lock)
pub const GUI_LOCK: &str = "127.0.0.1:4791"; // dashboard single-instance lock + "focus me" ping

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

pub fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

pub fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    let d = base.join("spotify-loops");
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

pub struct LocalTime { pub weekday_mon0: usize, pub hour: u16, pub minute: u16, pub second: u16, pub ms: u16, pub date: String }

pub fn local_time() -> LocalTime {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    LocalTime {
        weekday_mon0: (st.wDayOfWeek as usize + 6) % 7, // Windows: 0 = Sunday
        hour: st.wHour,
        minute: st.wMinute,
        second: st.wSecond,
        ms: st.wMilliseconds,
        date: format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay),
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

/// Stop Windows from going to sleep while a loop runs (the screen can still turn off).
/// Tied to the calling thread, so always call it from the runner thread.
pub fn keep_awake(on: bool) {
    use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) };
}

/// Parse "HH:MM" (also "H:MM").
pub fn parse_hhmm(s: &str) -> Option<(u16, u16)> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.trim().parse::<u16>().ok()?, m.trim().parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// Process ids of every running Spotify.exe.
fn spotify_pids() -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut pids = vec![];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE { return pids; }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case("Spotify.exe") { pids.push(e.th32ProcessID); }
                if Process32NextW(snap, &mut e) == 0 { break; }
            }
        }
        CloseHandle(snap);
    }
    pids
}

pub fn spotify_running() -> bool { !spotify_pids().is_empty() }

/// True while Spotify is playing something: its window title is then "Artist - Song"
/// (it's just "Spotify" / "Spotify Premium" when idle). Used so we never restart it mid-song.
pub fn spotify_playing() -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId};
    struct Ctx { pids: Vec<u32>, playing: bool }
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> i32 {
        let ctx = unsafe { &mut *(lp as *mut Ctx) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if ctx.pids.contains(&pid) {
            let mut buf = [0u16; 512];
            let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
            let t = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if t.contains(" - ") && !t.starts_with("Spotify") { ctx.playing = true; return 0; }
        }
        1
    }
    let mut ctx = Ctx { pids: spotify_pids(), playing: false };
    if ctx.pids.is_empty() { return false; }
    unsafe { EnumWindows(Some(each), &mut ctx as *mut Ctx as LPARAM) };
    ctx.playing
}

/// Close Spotify and wait (up to ~6s) until it's gone.
pub fn kill_spotify() {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("taskkill").args(["/F", "/IM", "Spotify.exe"]).creation_flags(CREATE_NO_WINDOW).output();
    for _ in 0..60 {
        if !spotify_running() { std::thread::sleep(std::time::Duration::from_millis(300)); return; }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Start Spotify normally (window shown).
pub fn open_spotify() -> bool {
    match crate::patch::spotify_dir() {
        Some(d) => Command::new(d.join("Spotify.exe")).creation_flags(DETACHED_PROCESS).spawn().is_ok(),
        None => false,
    }
}

/// Start Spotify hidden in the tray.
pub fn launch_spotify() -> bool {
    let exe = std::env::var("APPDATA").map(|a| PathBuf::from(a).join("Spotify").join("Spotify.exe"));
    match exe {
        Ok(p) if p.exists() => Command::new(p).args(["--autostart", "--minimized"]).creation_flags(DETACHED_PROCESS).spawn().is_ok(),
        _ => false,
    }
}

pub fn spawn_self(args: &[&str]) -> bool {
    match std::env::current_exe() {
        Ok(exe) => Command::new(exe).args(args).creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn().is_ok(),
        Err(_) => false,
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "SpotifyLoops";

pub fn set_autostart(on: bool) {
    use winreg::{RegKey, enums::*};
    let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY) else { return };
    if on {
        if let Ok(exe) = std::env::current_exe() {
            let want = format!("\"{}\" --daemon", exe.display());
            let have: Option<String> = key.get_value(RUN_NAME).ok();
            if have.as_deref() != Some(want.as_str()) { let _ = key.set_value(RUN_NAME, &want); }
        }
    } else {
        let _ = key.delete_value(RUN_NAME);
    }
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
