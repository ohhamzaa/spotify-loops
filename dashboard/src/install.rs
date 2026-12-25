//! One-double-click setup: the first run copies the exe to %LOCALAPPDATA%\Programs\SpotifyLoops, adds a Start menu
//! entry and a normal Windows uninstall entry, and carries on from there. Running a newer download upgrades it.
use crate::util::*;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const NAME: &str = "Spotify Loops";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\SpotifyLoops";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn dir() -> Option<PathBuf> { Some(PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("Programs").join("SpotifyLoops")) }

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) { (Ok(a), Ok(b)) => a == b, _ => false }
}

fn parse_version(s: &str) -> Vec<u32> { s.trim().split('.').map(|p| p.parse().unwrap_or(0)).collect() }

/// Make sure the installed copy exists and is current, then start it.
/// True = the installed copy is taking over, so this process should exit.
pub fn hand_over() -> bool {
    let (Some(dir), Ok(me)) = (dir(), std::env::current_exe()) else { return false };
    let target = dir.join("SpotifyLoops.exe");
    if same_file(&me, &target) {
        // Left over from an upgrade (deletes once the old engine is gone).
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().ends_with(".old") { let _ = std::fs::remove_file(e.path()); }
        }
        return false;
    }
    let installed = std::fs::read_to_string(dir.join("version.txt")).unwrap_or_default();
    // An old download opened by accident must not downgrade the app.
    let newer_installed = target.exists() && parse_version(&installed) > parse_version(VERSION);
    if !newer_installed {
        if let Err(e) = install(&me, &dir, &target) {
            log(&format!("install failed, running from {} instead: {e}", me.display()));
            return false;
        }
    }
    Command::new(&target).creation_flags(0x8).spawn().is_ok()
}

fn install(me: &Path, dir: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let new = std::fs::read(me)?;
    if std::fs::read(target).ok().as_ref() != Some(&new) {
        close_dashboard();
        let tmp = dir.join("SpotifyLoops.new");
        std::fs::write(&tmp, &new)?;
        // A running exe can't be overwritten, but it can be renamed.
        if target.exists() { std::fs::rename(target, dir.join(format!("{}.old", now_ms())))?; }
        std::fs::rename(&tmp, target)?;
        log(&format!("installed v{VERSION}"));
    }
    let icon = dir.join("SpotifyLoops.ico");
    let _ = std::fs::write(&icon, ico());
    std::fs::write(dir.join("version.txt"), VERSION)?;
    add_uninstall_entry(dir, target, &icon)?;
    if let Some(l) = shortcut_path() { if !l.exists() { make_shortcut(&l, target, &icon); } }
    Ok(())
}

/// Ask an open dashboard to close (it saves its edits) and wait for it.
fn close_dashboard() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    if std::net::TcpListener::bind(GUI_LOCK).is_ok() { return; }
    let title: Vec<u16> = NAME.encode_utf16().chain([0]).collect();
    unsafe {
        let h = FindWindowW(std::ptr::null(), title.as_ptr());
        if !h.is_null() { PostMessageW(h, WM_CLOSE, 0, 0); }
    }
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        if std::net::TcpListener::bind(GUI_LOCK).is_ok() { return; }
    }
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

fn add_uninstall_entry(dir: &Path, target: &Path, icon: &Path) -> std::io::Result<()> {
    use winreg::{RegKey, enums::*};
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(UNINSTALL_KEY)?;
    k.set_value("DisplayName", &NAME)?;
    k.set_value("DisplayVersion", &VERSION)?;
    k.set_value("Publisher", &NAME)?;
    k.set_value("DisplayIcon", &icon.display().to_string())?;
    k.set_value("InstallLocation", &dir.display().to_string())?;
    k.set_value("UninstallString", &format!("\"{}\" --uninstall", target.display()))?;
    k.set_value("NoModify", &1u32)?;
    k.set_value("NoRepair", &1u32)
}

/// The app icon as a one-image .ico file (PNG inside).
fn ico() -> Vec<u8> {
    let i = crate::ui::app_icon();
    let mut png = std::io::Cursor::new(vec![]);
    if let Some(img) = image::RgbaImage::from_raw(i.width, i.height, i.rgba) { let _ = img.write_to(&mut png, image::ImageFormat::Png); }
    let png = png.into_inner();
    let mut out = vec![0, 0, 1, 0, 1, 0, i.width as u8, i.height as u8, 0, 0, 1, 0, 32, 0];
    out.extend((png.len() as u32).to_le_bytes());
    out.extend(22u32.to_le_bytes());
    out.extend(png);
    out
}

/// `--uninstall` (what Windows' "Uninstall" button runs). `--yes` skips the question.
pub fn uninstall() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDOK, MB_ICONQUESTION, MB_OKCANCEL, MessageBoxW};
    let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    if !std::env::args().any(|a| a == "--yes") {
        let msg = w("Remove Spotify Loops?\n\nSpotify goes back to normal (it restarts if it's open). Your saved loops are kept in case you reinstall.");
        if unsafe { MessageBoxW(std::ptr::null_mut(), msg.as_ptr(), w(NAME).as_ptr(), MB_OKCANCEL | MB_ICONQUESTION) } != IDOK { return; }
    }
    close_dashboard();
    let _ = crate::ui::api("/quit", Some(&serde_json::json!({})));
    std::thread::sleep(Duration::from_millis(500));
    if crate::patch::installed() {
        let was_running = spotify_running();
        if was_running { kill_spotify(); }
        if let Err(e) = crate::patch::remove() { log(&format!("uninstall: {e}")); }
        if was_running { open_spotify(); }
    }
    set_autostart(false);
    let _ = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
    if let Some(l) = shortcut_path() { let _ = std::fs::remove_file(l); }
    log("uninstalled");
    // This exe can't delete itself while running: a hidden cmd does it a moment later.
    if let Some(d) = dir().filter(|d| d.join("version.txt").exists()) {
        let _ = Command::new("cmd").raw_arg(format!("/c ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", d.display()))
            .current_dir(std::env::temp_dir()).creation_flags(CREATE_NO_WINDOW).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert!(parse_version("") < parse_version(VERSION));
    }
    #[test]
    fn icon_is_valid() {
        let i = ico();
        assert_eq!(u32::from_le_bytes(i[14..18].try_into().unwrap()) as usize, i.len() - 22);
        assert_eq!(&i[23..26], b"PNG");
    }
}
