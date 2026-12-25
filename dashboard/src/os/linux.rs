//! Linux: Spotify from the .deb/.rpm/AUR packages or Flatpak. (Snap files are read-only, so Snap can't be connected.)
use super::{Face, Fonts, home, spawn_detached};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const COMPUTER: &str = "computer";
pub const AUTOSTART_LABEL: &str = "Start when you log in";
pub const SPOTIFY_DOWNLOAD: &str = "https://www.spotify.com/download/linux/";
pub const UNSUPPORTED: &str = "Snap Spotify can't be connected";
pub const NO_ACCESS: &str = "Click to finish setup";
pub const NO_ACCESS_HELP: &str = "Asks for your password once, so Spotify Loops can add its script to Spotify's folder. Spotify restarts.";
pub const OPENER: &str = "xdg-open";

fn xdg(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(default))
}
pub fn config_base() -> PathBuf { xdg("XDG_CONFIG_HOME", ".config") }

pub fn awake_command(pid: u32) -> Command {
    let mut c = Command::new("systemd-inhibit");
    c.args(["--what=idle:sleep", "--who=Spotify Loops", "--why=A loop is playing", "tail", "-f", "/dev/null", &format!("--pid={pid}")]);
    c
}

pub fn spotify_pids() -> Vec<u32> {
    let Ok(rd) = std::fs::read_dir("/proc") else { return vec![] };
    rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).filter(|pid| {
        std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "spotify")
            // Exited but not collected yet: no command line left.
            && std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| !c.is_empty())
    }).collect()
}

/// Ask Spotify over D-Bus (what media keys use). Can't tell = say yes, so music is never cut off by surprise.
pub fn spotify_playing() -> bool {
    if spotify_pids().is_empty() { return false; }
    let out = Command::new("dbus-send").args(["--print-reply", "--reply-timeout=1000", "--dest=org.mpris.MediaPlayer2.spotify", "/org/mpris/MediaPlayer2",
        "org.freedesktop.DBus.Properties.Get", "string:org.mpris.MediaPlayer2.Player", "string:PlaybackStatus"]).output();
    match out { Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).contains("\"Playing\""), _ => true }
}

const FLATPAK: &str = "app/com.spotify.Client/current/active/files/extra/share/spotify";

fn spotify_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["/usr/share/spotify", "/opt/spotify", "/usr/lib/spotify", "/usr/lib64/spotify", "/usr/lib64/spotify-client"].iter().map(PathBuf::from).collect();
    // Wherever the `spotify` command really lives.
    for d in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        if let Some(p) = d.join("spotify").canonicalize().ok().and_then(|p| p.parent().map(Path::to_path_buf)) { if !v.contains(&p) { v.push(p); } }
    }
    v.push(xdg("XDG_DATA_HOME", ".local/share").join("flatpak").join(FLATPAK));
    v.push(Path::new("/var/lib/flatpak").join(FLATPAK));
    v
}

pub fn spotify_apps() -> Option<PathBuf> {
    spotify_dirs().into_iter().map(|d| d.join("Apps")).find(|a| a.join("xpui.spa").exists() || a.join("xpui").join("index.html").exists())
}

pub fn unsupported_spotify() -> bool { Path::new("/snap/spotify").exists() }

/// System packages belong to root: ask for the password (graphical prompt) to hand Spotify's `Apps` folder to this user.
pub fn request_access(apps: &Path) -> Result<(), String> {
    let owner = unsafe { format!("{}:{}", libc::getuid(), libc::getgid()) };
    let done = Command::new("pkexec").args(["chown", "-R", &owner]).arg(apps).status().is_ok_and(|s| s.success());
    if done { Ok(()) } else { Err(format!("No access. You can also run this in a terminal: sudo chown -R $USER \"{}\"", apps.display())) }
}

pub fn open_spotify() -> bool {
    match spotify_apps() {
        Some(a) if a.to_string_lossy().contains("com.spotify.Client") => spawn_detached(Command::new("flatpak").args(["run", "com.spotify.Client"])),
        Some(a) => spawn_detached(&mut Command::new(a.with_file_name("spotify"))),
        None => false,
    }
}
/// Spotify for Linux has no "start hidden" option.
pub fn launch_spotify() -> bool { open_spotify() }

// ───────────── autostart + install ─────────────

pub fn set_autostart(on: bool) {
    let file = config_base().join("autostart").join("spotify-loops.desktop");
    if !on { let _ = std::fs::remove_file(file); return; }
    let Ok(exe) = std::env::current_exe() else { return };
    let want = format!("[Desktop Entry]\nType=Application\nName=Spotify Loops\nComment=Runs your loops and schedules\nExec={} --daemon\nNoDisplay=true\n", quote(&exe));
    if std::fs::read_to_string(&file).ok().as_deref() != Some(&want) {
        let _ = std::fs::create_dir_all(file.parent().unwrap());
        let _ = std::fs::write(file, want);
    }
}

/// Quote a path for a .desktop file's Exec line.
fn quote(p: &Path) -> String {
    let mut s = String::from("\"");
    for c in p.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' => { s += "\\\\"; s.push(c); }
            '\\' => s += "\\\\\\\\",
            '%' => s += "%%",
            _ => s.push(c),
        }
    }
    s + "\""
}

pub fn install_root() -> Option<PathBuf> { Some(xdg("XDG_DATA_HOME", ".local/share").join("spotify-loops")) }
pub fn installed_exe(root: &Path) -> PathBuf { root.join("SpotifyLoops") }
pub fn version_file(root: &Path) -> PathBuf { root.join("version.txt") }
pub fn runs_in_place(_exe: &Path) -> bool { false }
pub fn start_installed(_root: &Path, exe: &Path) -> bool { spawn_detached(&mut Command::new(exe)) }

fn menu_entry() -> PathBuf { xdg("XDG_DATA_HOME", ".local/share").join("applications").join("spotify-loops.desktop") }

pub fn register(root: &Path, exe: &Path, _version: &str) -> std::io::Result<()> {
    let icon = root.join("spotify-loops.png");
    std::fs::write(&icon, crate::ui::icon_png(256))?;
    let entry = menu_entry();
    std::fs::create_dir_all(entry.parent().unwrap())?;
    let q = quote(exe);
    std::fs::write(entry, format!("[Desktop Entry]\nType=Application\nName=Spotify Loops\nComment=Put songs on repeat for a set time\nExec={q}\nIcon={}\nCategories=AudioVideo;Audio;\nStartupWMClass=spotify-loops\nActions=uninstall;\n\n[Desktop Action uninstall]\nName=Uninstall\nExec={q} --uninstall\n", icon.display()))
}

pub fn unregister(root: &Path) {
    let _ = std::fs::remove_file(menu_entry());
    if version_file(root).exists() { let _ = std::fs::remove_dir_all(root); }
}

// ───────────── fonts ─────────────

/// Ask fontconfig for the desktop's own fonts.
pub fn fonts() -> Fonts {
    let find = |pattern: &str, weight: f32| -> Option<Face> {
        let o = Command::new("fc-match").args(["-f", "%{file}\n%{index}\n%{variable}", pattern]).output().ok()?;
        let s = String::from_utf8_lossy(&o.stdout).into_owned();
        let mut l = s.lines();
        let path = PathBuf::from(l.next().filter(|p| p.ends_with(".ttf") || p.ends_with(".otf") || p.ends_with(".ttc"))?);
        let index = l.next().and_then(|i| i.parse::<u32>().ok()).unwrap_or(0) & 0xffff; // high bits pick a preset of a variable font
        Some(Face { path, index, weight: Some(weight) })
    };
    let all = |v: [Option<Face>; 2]| v.into_iter().flatten().collect::<Vec<_>>();
    Fonts {
        regular: all([find("sans", 400.0), find("sans:lang=ar", 400.0)]),
        bold: all([find("sans:bold", 600.0), find("sans:lang=ar:bold", 600.0)]),
        black: all([find("sans:black", 900.0), find("sans:lang=ar:bold", 800.0)]),
        fallback: vec![],
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn exec_quoting() {
        assert_eq!(super::quote(std::path::Path::new("/home/a b/100%/x")), "\"/home/a b/100%%/x\"");
        assert_eq!(super::quote(std::path::Path::new("/a$b")), "\"/a\\\\$b\"");
    }
    #[test]
    fn sees_processes() { assert!(super::spotify_pids().iter().all(|p| *p > 1)); }
}
