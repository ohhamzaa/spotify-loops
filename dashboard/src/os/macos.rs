//! macOS: Spotify.app from spotify.com or Homebrew.
use super::{Face, Fonts, home, spawn_detached};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const COMPUTER: &str = "Mac";
pub const AUTOSTART_LABEL: &str = "Start when you log in";
pub const SPOTIFY_DOWNLOAD: &str = "https://www.spotify.com/download/mac/";
pub const UNSUPPORTED: &str = "Needs Spotify from spotify.com";
pub const NO_ACCESS: &str = "Click to finish setup";
pub const NO_ACCESS_HELP: &str = "macOS asks before an app may change another app. In the settings page that opens, turn on Spotify Loops under App Management, then click here again.";
pub const OPENER: &str = "open";

pub fn config_base() -> PathBuf { home().join("Library/Application Support") }

pub fn awake_command(pid: u32) -> Command {
    let mut c = Command::new("caffeinate");
    c.args(["-i", "-w", &pid.to_string()]);
    c
}

pub fn spotify_pids() -> Vec<u32> {
    let mut pids = vec![0 as libc::pid_t; 8192];
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * size_of::<libc::pid_t>()) as i32) };
    pids.truncate(n.max(0) as usize);
    pids.into_iter().filter(|&p| {
        let mut name = [0u8; 64];
        let n = unsafe { libc::proc_name(p, name.as_mut_ptr().cast(), name.len() as u32) };
        n > 0 && &name[..n as usize] == b"Spotify" // its helpers are called "Spotify Helper..."
    }).map(|p| p as u32).collect()
}

/// Asking Spotify what it's doing would need another permission prompt, so assume it's playing:
/// it's then never restarted by surprise, the dashboard shows a "Restart Spotify" link instead.
pub fn spotify_playing() -> bool { !spotify_pids().is_empty() }

fn spotify_app() -> Option<PathBuf> {
    [PathBuf::from("/Applications/Spotify.app"), home().join("Applications/Spotify.app")].into_iter().find(|p| p.join("Contents/MacOS/Spotify").exists())
}
pub fn spotify_apps() -> Option<PathBuf> { spotify_app().map(|a| a.join("Contents/Resources/Apps")) }
pub fn unsupported_spotify() -> bool { false }

pub fn request_access(_apps: &Path) -> Result<(), String> {
    super::open_path("x-apple.systempreferences:com.apple.preference.security?Privacy_AppBundles");
    Err("Turn on Spotify Loops under App Management, then click “Click to finish setup” again".into())
}

pub fn open_spotify() -> bool { spotify_app().is_some_and(|a| spawn_detached(Command::new("open").arg("-a").arg(a))) }
/// In the background, without its window coming to the front.
pub fn launch_spotify() -> bool { spotify_app().is_some_and(|a| spawn_detached(Command::new("open").args(["-g", "-j", "-a"]).arg(a))) }

// ───────────── autostart + install ─────────────

const ID: &str = "io.github.ohhamzaa.spotify-loops";

fn xml(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

pub fn set_autostart(on: bool) {
    let file = home().join("Library/LaunchAgents").join(format!("{ID}.plist"));
    if !on { let _ = std::fs::remove_file(file); return; }
    let Ok(exe) = std::env::current_exe() else { return };
    let want = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>{ID}</string>\n<key>ProgramArguments</key><array><string>{}</string><string>--daemon</string></array>\n<key>RunAtLoad</key><true/>\n<key>AssociatedBundleIdentifiers</key><string>{ID}</string>\n</dict></plist>\n", xml(&exe.to_string_lossy()));
    if std::fs::read_to_string(&file).ok().as_deref() != Some(&want) {
        let _ = std::fs::create_dir_all(file.parent().unwrap());
        let _ = std::fs::write(file, want);
    }
}

pub fn install_root() -> Option<PathBuf> { Some(home().join("Applications/Spotify Loops.app")) }
pub fn installed_exe(root: &Path) -> PathBuf { root.join("Contents/MacOS/SpotifyLoops") }
pub fn version_file(root: &Path) -> PathBuf { root.join("Contents/Resources/version.txt") }
/// Dragged into /Applications by hand: run from there.
pub fn runs_in_place(exe: &Path) -> bool { exe.starts_with("/Applications") }
pub fn start_installed(root: &Path, _exe: &Path) -> bool { Command::new("open").arg("-n").arg(root).status().is_ok_and(|s| s.success()) }

/// Turn the folder into a proper app bundle.
pub fn register(root: &Path, _exe: &Path, version: &str) -> std::io::Result<()> {
    let c = root.join("Contents");
    std::fs::create_dir_all(c.join("Resources"))?;
    std::fs::write(c.join("Resources/icon.icns"), icns())?;
    std::fs::write(c.join("Info.plist"), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>CFBundleName</key><string>Spotify Loops</string>\n<key>CFBundleDisplayName</key><string>Spotify Loops</string>\n<key>CFBundleIdentifier</key><string>{ID}</string>\n<key>CFBundleExecutable</key><string>SpotifyLoops</string>\n<key>CFBundleIconFile</key><string>icon</string>\n<key>CFBundlePackageType</key><string>APPL</string>\n<key>CFBundleShortVersionString</key><string>{version}</string>\n<key>CFBundleVersion</key><string>{version}</string>\n<key>LSMinimumSystemVersion</key><string>11.0</string>\n<key>NSHighResolutionCapable</key><true/>\n</dict></plist>\n"))?;
    // Local signature (no Apple account): lets macOS remember the permission for this app.
    let _ = Command::new("codesign").args(["--force", "--sign", "-"]).arg(root).output();
    Ok(())
}

pub fn unregister(root: &Path) { if version_file(root).exists() { let _ = std::fs::remove_dir_all(root); } }

fn icns() -> Vec<u8> {
    let mut body = vec![];
    for (kind, px) in [(b"ic07", 128), (b"ic08", 256), (b"ic09", 512)] {
        let png = crate::ui::icon_png(px);
        body.extend(kind);
        body.extend((png.len() as u32 + 8).to_be_bytes());
        body.extend(png);
    }
    let mut out = b"icns".to_vec();
    out.extend((body.len() as u32 + 8).to_be_bytes());
    out.extend(body);
    out
}

pub fn fonts() -> Fonts {
    let sup = |n: &str| Face::file(format!("/System/Library/Fonts/Supplemental/{n}"));
    let sys = |n: &str, w: f32| Face { path: format!("/System/Library/Fonts/{n}").into(), index: 0, weight: Some(w) };
    Fonts {
        regular: vec![sys("SFNS.ttf", 400.0), sys("SFArabic.ttf", 400.0), sup("Arial.ttf")],
        bold: vec![sys("SFNS.ttf", 600.0), sys("SFArabic.ttf", 600.0), sup("Arial Bold.ttf")],
        black: vec![sys("SFNS.ttf", 900.0), sys("SFArabic.ttf", 900.0), sup("Arial Black.ttf")],
        fallback: vec![],
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_is_valid() {
        let i = super::icns();
        assert_eq!(u32::from_be_bytes(i[4..8].try_into().unwrap()) as usize, i.len());
    }
}
