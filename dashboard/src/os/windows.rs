//! Windows.
use super::{Face, Fonts, LocalTime};
use std::ffi::OsStr;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const COMPUTER: &str = "PC";
pub const AUTOSTART_LABEL: &str = "Start with Windows";
pub const SPOTIFY_DOWNLOAD: &str = "https://www.spotify.com/download/windows/";
/// Sidebar text when Spotify is a kind that can't be connected.
pub const UNSUPPORTED: &str = "Needs Spotify from spotify.com";
pub const NO_ACCESS: &str = "Can't change Spotify's files";
pub const NO_ACCESS_HELP: &str = "Something is blocking changes to Spotify's folder, usually antivirus. Click to try again.";

pub fn config_base() -> PathBuf { std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(".")) }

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

/// Stop Windows from going to sleep while a loop runs (the screen can still turn off).
/// Tied to the calling thread, so always call it from the runner thread.
pub fn keep_awake(on: bool) {
    use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) };
}

/// Process ids of every running Spotify.exe.
pub fn spotify_pids() -> Vec<u32> {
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

/// `force`: Spotify on Windows only closes to the tray when asked nicely, so it's always forced.
pub fn end_processes(_pids: &[u32], _force: bool) {
    let _ = Command::new("taskkill").args(["/F", "/IM", "Spotify.exe"]).creation_flags(CREATE_NO_WINDOW).output();
}

fn spotify_exe() -> Option<PathBuf> { Some(config_base().join("Spotify").join("Spotify.exe")).filter(|p| p.exists()) }

/// The folder with Spotify's UI bundle (xpui.spa).
pub fn spotify_apps() -> Option<PathBuf> { spotify_exe().map(|_| config_base().join("Spotify").join("Apps")) }

/// Installed, but as a kind that can't be connected (Microsoft Store: read-only files).
pub fn unsupported_spotify() -> bool {
    let Ok(local) = std::env::var("LOCALAPPDATA") else { return false };
    std::fs::read_dir(PathBuf::from(local).join("Packages"))
        .map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().starts_with("SpotifyAB.SpotifyMusic")))
        .unwrap_or(false)
}

/// Nothing to ask for on Windows: Spotify lives in the user's own folder.
pub fn request_access(_apps: &Path) -> Result<(), String> { Ok(()) }

/// Start Spotify normally (window shown).
pub fn open_spotify() -> bool { spotify_exe().is_some_and(|e| spawn_detached(&mut Command::new(e))) }

/// Start Spotify hidden in the tray.
pub fn launch_spotify() -> bool { spotify_exe().is_some_and(|e| spawn_detached(Command::new(e).args(["--autostart", "--minimized"]))) }

pub fn spawn_detached(c: &mut Command) -> bool { c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn().is_ok() }

/// Open a web page or folder.
pub fn open_path(what: impl AsRef<OsStr>) { let _ = Command::new("explorer").arg(what).spawn(); }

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

// ───────────── window ─────────────

/// Paint the Windows title bar black so it blends into the app (Win 11). Returns false until the window exists.
pub fn style_title_bar(title: &str) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() { return false; }
        let set = |attr: i32, v: u32| { DwmSetWindowAttribute(hwnd, attr as _, &v as *const u32 as *const _, 4); };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE as i32, 1);
        set(DWMWA_CAPTION_COLOR as i32, 0x0000_0000);
        set(DWMWA_BORDER_COLOR as i32, 0x0020_2020);
        set(DWMWA_TEXT_COLOR as i32, 0x00B3_B3B3);
    }
    true
}

pub fn fonts() -> Fonts {
    let f = |n: &str| Face::file(format!(r"C:\Windows\Fonts\{n}"));
    // Semibold/Black have no Arabic letters; Bold does, so Arabic titles stay bold too.
    Fonts { regular: vec![f("segoeui.ttf")], bold: vec![f("seguisb.ttf"), f("segoeuib.ttf")], black: vec![f("seguibl.ttf"), f("segoeuib.ttf")], fallback: vec![f("seguisym.ttf")] }
}

// ───────────── install ─────────────

const NAME: &str = "Spotify Loops";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\SpotifyLoops";

pub fn install_root() -> Option<PathBuf> { Some(PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("Programs").join("SpotifyLoops")) }
pub fn installed_exe(root: &Path) -> PathBuf { root.join("SpotifyLoops.exe") }
pub fn version_file(root: &Path) -> PathBuf { root.join("version.txt") }
/// Already somewhere permanent? (Only happens with Mac app bundles.)
pub fn runs_in_place(_exe: &Path) -> bool { false }
pub fn start_installed(_root: &Path, exe: &Path) -> bool { spawn_detached(&mut Command::new(exe)) }

/// Start menu entry + "Installed apps" entry.
pub fn register(root: &Path, exe: &Path, version: &str) -> std::io::Result<()> {
    let icon = root.join("SpotifyLoops.ico");
    let _ = std::fs::write(&icon, ico());
    add_uninstall_entry(root, exe, &icon, version)?;
    if let Some(l) = shortcut_path() { if !l.exists() { make_shortcut(&l, exe, &icon); } }
    Ok(())
}

pub fn unregister(root: &Path) {
    let _ = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
    if let Some(l) = shortcut_path() { let _ = std::fs::remove_file(l); }
    // This exe can't delete itself while running: a hidden cmd does it a moment later.
    if version_file(root).exists() {
        let _ = Command::new("cmd").raw_arg(format!("/c ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", root.display()))
            .current_dir(std::env::temp_dir()).creation_flags(CREATE_NO_WINDOW).spawn();
    }
}

/// Versions before 0.4 don't understand the "please close" message, but do understand a closing window.
pub fn close_window(title: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    unsafe {
        let h = FindWindowW(std::ptr::null(), title.as_ptr());
        if !h.is_null() { PostMessageW(h, WM_CLOSE, 0, 0); }
    }
}

pub fn confirm(msg: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDOK, MB_ICONQUESTION, MB_OKCANCEL, MessageBoxW};
    let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    (unsafe { MessageBoxW(std::ptr::null_mut(), w(msg).as_ptr(), w(NAME).as_ptr(), MB_OKCANCEL | MB_ICONQUESTION) }) == IDOK
}

fn shortcut_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var("APPDATA").ok()?).join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{NAME}.lnk")))
}

fn make_shortcut(link: &Path, target: &Path, icon: &Path) {
    // Paths go through the environment, so odd characters in a user name can't break the script.
    let script = "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:SL_LINK);$s.TargetPath=$env:SL_EXE;$s.IconLocation=$env:SL_ICON;$s.Save()";
    let _ = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("SL_LINK", link).env("SL_EXE", target).env("SL_ICON", icon).creation_flags(CREATE_NO_WINDOW).spawn();
}

fn add_uninstall_entry(dir: &Path, target: &Path, icon: &Path, version: &str) -> std::io::Result<()> {
    use winreg::{RegKey, enums::*};
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(UNINSTALL_KEY)?;
    k.set_value("DisplayName", &NAME)?;
    k.set_value("DisplayVersion", &version)?;
    k.set_value("Publisher", &NAME)?;
    k.set_value("DisplayIcon", &icon.display().to_string())?;
    k.set_value("InstallLocation", &dir.display().to_string())?;
    k.set_value("UninstallString", &format!("\"{}\" --uninstall", target.display()))?;
    k.set_value("NoModify", &1u32)?;
    k.set_value("NoRepair", &1u32)
}

/// A one-image .ico file (PNG inside).
fn ico() -> Vec<u8> {
    let png = crate::ui::icon_png(64);
    let mut out = vec![0, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    out.extend((png.len() as u32).to_le_bytes());
    out.extend(22u32.to_le_bytes());
    out.extend(png);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_is_valid() {
        let i = super::ico();
        assert_eq!(u32::from_le_bytes(i[14..18].try_into().unwrap()) as usize, i.len() - 22);
        assert_eq!(&i[23..26], b"PNG");
    }
}
