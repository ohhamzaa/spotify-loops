//! One-step setup: the first run copies the app to its permanent place (see `install_root` for each system), adds a
//! menu entry and a way to uninstall, and carries on from there. Running a newer download upgrades it.
use crate::util::*;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) { (Ok(a), Ok(b)) => a == b, _ => false }
}

fn parse_version(s: &str) -> Vec<u32> { s.trim().split('.').map(|p| p.parse().unwrap_or(0)).collect() }

/// Make sure the installed copy exists and is current, then start it.
/// True = the installed copy is taking over, so this process should exit.
pub fn hand_over() -> bool {
    let (Some(root), Ok(me)) = (install_root(), std::env::current_exe()) else { return false };
    let target = installed_exe(&root);
    if same_file(&me, &target) {
        // Left over from an upgrade on Windows (deletes once the old engine is gone).
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().ends_with(".old") { let _ = std::fs::remove_file(e.path()); }
        }
        return false;
    }
    if runs_in_place(&me) { return false; }
    let installed = std::fs::read_to_string(version_file(&root)).unwrap_or_default();
    // An old download opened by accident must not downgrade the app.
    let newer_installed = target.exists() && parse_version(&installed) > parse_version(VERSION);
    if !newer_installed {
        if let Err(e) = install(&me, &root, &target) {
            log(&format!("install failed, running from {} instead: {e}", me.display()));
            return false;
        }
    }
    start_installed(&root, &target)
}

fn install(me: &Path, root: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(target.parent().unwrap_or(root))?;
    let new = std::fs::read(me)?;
    // Compare versions too: on a Mac the installed copy differs from the download, because it gets signed locally.
    let current = std::fs::read(target).ok().as_ref() == Some(&new)
        || (cfg!(target_os = "macos") && target.exists() && std::fs::read_to_string(version_file(root)).is_ok_and(|v| v.trim() == VERSION));
    if !current {
        close_dashboard();
        let tmp = target.with_extension("new");
        std::fs::write(&tmp, &new)?;
        std::fs::set_permissions(&tmp, std::fs::metadata(me)?.permissions())?;
        // Windows can't overwrite a running exe, but it can rename it.
        if cfg!(windows) && target.exists() { std::fs::rename(target, root.join(format!("{}.old", now_ms())))?; }
        std::fs::rename(&tmp, target)?;
        log(&format!("installed v{VERSION}"));
    }
    let v = version_file(root);
    std::fs::create_dir_all(v.parent().unwrap_or(root))?;
    std::fs::write(v, VERSION)?;
    register(root, target, VERSION)
}

/// Ask an open dashboard to close (it saves its edits) and wait for it.
fn close_dashboard() {
    if std::net::TcpListener::bind(GUI_LOCK).is_ok() { return; }
    if let Ok(mut s) = std::net::TcpStream::connect(GUI_LOCK) { let _ = s.write_all(CLOSE_PLEASE); }
    close_window(crate::ui::TITLE);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        if std::net::TcpListener::bind(GUI_LOCK).is_ok() { return; }
    }
}

/// `--uninstall`. `--yes` skips the question.
pub fn uninstall() {
    let sure = std::env::args().any(|a| a == "--yes");
    if !sure && !confirm("Remove Spotify Loops?\n\nSpotify goes back to normal (it restarts if it's open). Your saved loops are kept in case you reinstall.") { return; }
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
    if let Some(root) = install_root() { unregister(&root); }
    log("uninstalled");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert!(parse_version("") < parse_version(VERSION));
    }
}
