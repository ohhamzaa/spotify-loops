//! Puts the Spotify Loops bridge script into the Spotify desktop app — the same idea Spicetify uses,
//! cut down to the one thing we need:
//!   1. Spotify's UI ships as Apps/xpui.spa in its folder (a zip). Unpack it to Apps/xpui/
//!      (Spotify loads the folder when the .spa is gone). Keep a copy of the .spa to undo.
//!   2. Drop our script in as Apps/xpui/spotify-loops.js and add one <script> tag to index.html.
//! Nothing in Spotify's own code is changed. Spotify updates put a fresh xpui.spa back, so the engine
//! simply checks again and re-applies.
use crate::util::{data_dir, log, spotify_apps, unsupported_spotify};
use std::path::{Path, PathBuf};

pub const SCRIPT: &str = include_str!("inject.js");
const SCRIPT_FILE: &str = "spotify-loops.js";
const TAG: &str = "<script defer src=\"/spotify-loops.js\"></script>";
/// Present when *we* unpacked xpui.spa (vs Spicetify having done it).
const MARKER: &str = ".unpacked-by-spotify-loops";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Status {
    /// No desktop Spotify from spotify.com found.
    NoSpotify,
    /// Microsoft Store or Snap Spotify: its files are read-only, can't be patched.
    Unsupported,
    /// Needs (re)applying — first run, or Spotify updated.
    Needed,
    Ok,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self { Status::NoSpotify => "no_spotify", Status::Unsupported => "unsupported", Status::Needed => "needed", Status::Ok => "ok" }
    }
}

fn backup_path() -> PathBuf { data_dir().join("xpui.spa.original") }

pub fn status() -> Status {
    let Some(apps) = spotify_apps() else { return if unsupported_spotify() { Status::Unsupported } else { Status::NoSpotify } };
    if apps.join("xpui.spa").exists() { return Status::Needed; }
    let x = apps.join("xpui");
    let tagged = std::fs::read_to_string(x.join("index.html")).is_ok_and(|h| h.contains(TAG));
    let current = std::fs::read_to_string(x.join(SCRIPT_FILE)).is_ok_and(|s| s == SCRIPT);
    if tagged && current { Status::Ok } else { Status::Needed }
}

/// Is our script in Spotify right now (any version of it)?
pub fn installed() -> bool { spotify_apps().is_some_and(|a| a.join("xpui").join(SCRIPT_FILE).exists()) }

/// May we change Spotify's files? (Linux packages belong to root, macOS protects other apps.)
pub fn can_write() -> bool {
    let Some(apps) = spotify_apps() else { return false };
    let probe = apps.join(".spotify-loops-test");
    if std::fs::write(&probe, "").is_err() { return false; }
    let _ = std::fs::remove_file(probe);
    // An already unpacked folder can have a different owner than the one around it.
    let index = apps.join("xpui").join("index.html");
    !index.exists() || std::fs::OpenOptions::new().append(true).open(index).is_ok()
}

/// Apply the patch. Spotify must not be running (it holds xpui.spa open).
pub fn apply() -> Result<(), String> {
    let apps = spotify_apps().ok_or("Spotify (desktop app from spotify.com) isn't installed")?;
    let spa = apps.join("xpui.spa");
    let x = apps.join("xpui");

    if spa.exists() {
        // Fresh Spotify files (first run or an update): keep a copy for "undo", then unpack.
        std::fs::copy(&spa, backup_path()).map_err(|e| format!("couldn't back up xpui.spa: {e}"))?;
        if x.exists() { std::fs::remove_dir_all(&x).map_err(|e| format!("couldn't clear old Apps/xpui: {e}"))?; }
        unzip(&spa, &x)?;
        std::fs::write(x.join(MARKER), "").map_err(|e| e.to_string())?;
        std::fs::remove_file(&spa).map_err(|e| format!("couldn't remove xpui.spa (is Spotify still open?): {e}"))?;
    }

    let index = x.join("index.html");
    let mut html = std::fs::read_to_string(&index).map_err(|e| format!("Spotify's index.html is missing: {e}"))?;
    std::fs::write(x.join(SCRIPT_FILE), SCRIPT).map_err(|e| e.to_string())?;
    if !html.contains(TAG) {
        let at = html.rfind("</body>").ok_or("Spotify's index.html looks different than expected")?;
        html.insert_str(at, TAG);
        std::fs::write(&index, html).map_err(|e| e.to_string())?;
    }
    log("patch: bridge installed into Spotify");
    Ok(())
}

/// Undo: put Spotify's original files back (or, if Spicetify owns the folder, just take our script out).
pub fn remove() -> Result<(), String> {
    let apps = spotify_apps().ok_or("Spotify isn't installed")?;
    let x = apps.join("xpui");
    if x.join(MARKER).exists() && backup_path().exists() {
        std::fs::copy(backup_path(), apps.join("xpui.spa")).map_err(|e| e.to_string())?;
        std::fs::remove_dir_all(&x).map_err(|e| e.to_string())?;
    } else if x.exists() {
        let index = x.join("index.html");
        if let Ok(h) = std::fs::read_to_string(&index) { let _ = std::fs::write(&index, h.replace(TAG, "")); }
        let _ = std::fs::remove_file(x.join(SCRIPT_FILE));
    }
    log("patch: bridge removed from Spotify");
    Ok(())
}

fn unzip(spa: &Path, to: &Path) -> Result<(), String> {
    let f = std::fs::File::open(spa).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("xpui.spa isn't a valid zip: {e}"))?;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        // enclosed_name() rejects "../" style paths.
        let Some(rel) = e.enclosed_name() else { continue };
        let out = to.join(rel);
        if e.is_dir() { std::fs::create_dir_all(&out).map_err(|e| e.to_string())?; continue; }
        if let Some(p) = out.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut e, &mut w).map_err(|e| e.to_string())?;
    }
    Ok(())
}
