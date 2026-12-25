//! Background engine (`--daemon`): no window, a few MB of RAM.
//! Hosts the Spotify bridge, runs loops + schedules, pops the dashboard when Spotify opens,
//! and serves a tiny JSON API on 127.0.0.1:4790 for the dashboard.
use crate::bridge::Bridge;
use crate::model::*;
use crate::plan::{Edit, Run, due};
use crate::util::*;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{sleep, spawn};
use std::time::Duration;

/// Don't pop the dashboard when *we* launched Spotify (e.g. a 3am schedule).
static SUPPRESS_POP_UNTIL: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Clone)]
pub struct RunInfo {
    set_id: u64,
    set_name: String,
    pos: usize,
    total: usize,
    item_index: usize,
    item: Item,
    started_ms: u64,
    ends_at_ms: u64,
    stop_at_ms: Option<u64>,
    note: String,
    paused: bool,
}

struct Shared {
    cfg: Mutex<Config>,
    run: Mutex<Option<RunInfo>>,
    player: Mutex<Value>,
    bridge: Arc<Bridge>,
    patch: Mutex<PatchState>,
    /// One Spotify install/remove/restart at a time.
    patching: Mutex<()>,
    /// Start/Stop/Skip requests not handled yet: long waits give up early when this isn't 0.
    waiting: AtomicUsize,
    /// Last thing worth telling the user: (id, text). The dashboard shows each id once.
    alert: Mutex<(u64, String)>,
    /// When a dashboard last asked for status (poll Spotify faster while someone is looking).
    watched: AtomicU64,
}
impl Shared {
    fn interrupted(&self) -> bool { self.waiting.load(Ordering::SeqCst) > 0 }
    fn alert(&self, msg: &str) { log(msg); *self.alert.lock().unwrap() = (now_ms(), msg.to_string()); }
    /// Sleep that ends early if the user pressed something.
    fn nap(&self, ms: u64) { for _ in 0..ms / 50 { if self.interrupted() { return; } sleep(Duration::from_millis(50)); } }
}

/// Bridge-install state, shown in the dashboard.
#[derive(Serialize, Clone, Default)]
struct PatchState {
    status: &'static str,
    /// Installed, but Spotify is busy playing — it picks the bridge up on its next start.
    restart_needed: bool,
    running: bool,
    stuck: bool,
    /// Spotify's files are off limits until the user allows it.
    no_access: bool,
    error: Option<String>,
}

enum Req {
    Start { set_id: u64, from: Option<usize> },
    Stop,
    Skip,
    Extend(f64),
}

fn config_path() -> std::path::PathBuf { data_dir().join("config.json") }

pub fn load_config() -> Config {
    if let Ok(s) = std::fs::read_to_string(config_path()) {
        match serde_json::from_str::<Config>(&s) {
            Ok(c) => return c,
            // Unreadable: keep a copy instead of saving over someone's loops.
            Err(e) => { log(&format!("config.json is damaged ({e}), kept as config.damaged.json")); let _ = std::fs::copy(config_path(), data_dir().join("config.damaged.json")); }
        }
    }
    let mut c = Config::default();
    c.sets.push(LoopSet { id: 1, name: "Night".into(), ..Default::default() });
    c
}

fn save_config(c: &Config) {
    let tmp = data_dir().join("config.json.tmp");
    if std::fs::write(&tmp, serde_json::to_string_pretty(c).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, config_path());
    }
}

pub fn run() {
    // Binding the API port doubles as the single-instance lock.
    let Ok(server) = tiny_http::Server::http(API) else { return };
    let bridge = Bridge::start();
    let cfg = load_config();
    set_autostart(cfg.settings.start_with_windows);
    log(&format!("engine started (bridge port {})", bridge.port));
    let sh = Arc::new(Shared { cfg: Mutex::new(cfg), run: Mutex::new(None), player: Mutex::new(Value::Null), bridge, patch: Mutex::new(PatchState::default()),
        patching: Mutex::new(()), waiting: AtomicUsize::new(0), alert: Mutex::new((0, String::new())), watched: AtomicU64::new(0) });
    let (tx, rx) = mpsc::channel::<Req>();

    { let sh = sh.clone(); spawn(move || poll_player(sh)); }
    { let sh = sh.clone(); spawn(move || watch_spotify(sh)); }
    { let sh = sh.clone(); spawn(move || runner(sh, rx)); }
    { let sh = sh.clone(); spawn(move || keep_patched(sh)); }

    for req in server.incoming_requests() {
        let (sh, tx) = (sh.clone(), tx.clone());
        spawn(move || handle(sh, tx, req));
    }
}

fn poll_player(sh: Arc<Shared>) {
    let mut misses = 0;
    loop {
        if !sh.bridge.connected() { *sh.player.lock().unwrap() = Value::Null; }
        else {
            match sh.bridge.call("state", json!({}), Duration::from_secs(2)) {
                Ok(v) => { misses = 0; *sh.player.lock().unwrap() = v; }
                // One slow answer isn't "nothing playing".
                Err(_) => { misses += 1; if misses >= 3 { *sh.player.lock().unwrap() = Value::Null; } }
            }
        }
        let watched = now_ms().saturating_sub(sh.watched.load(Ordering::SeqCst)) < 3_000;
        sleep(Duration::from_millis(if watched { 400 } else { 1_500 }));
    }
}

fn open_dashboard() {
    // If it's already open, connecting to its lock port tells it to come to the front.
    if std::net::TcpStream::connect(GUI_LOCK).is_err() { spawn_self(&[]); }
}

fn watch_spotify(sh: Arc<Shared>) {
    let mut was_running = false;
    loop {
        let running = spotify_running();
        if running && !was_running {
            let want = sh.cfg.lock().unwrap().settings.open_with_spotify;
            if want && now_ms() > SUPPRESS_POP_UNTIL.load(Ordering::SeqCst) {
                log("Spotify opened -> showing dashboard");
                open_dashboard();
            }
        }
        was_running = running;
        sleep(Duration::from_millis(1500));
    }
}

// ───────────── bridge install (see patch.rs) ─────────────

/// Close Spotify (if open), install the bridge, and reopen it.
fn patch_now(sh: &Shared) -> Result<(), String> {
    let _one = sh.patching.lock().unwrap();
    // Don't close Spotify for nothing.
    if !crate::patch::can_write() { return Err(crate::os::NO_ACCESS.into()); }
    let was_running = spotify_running();
    if was_running { SUPPRESS_POP_UNTIL.store(now_ms() + 30_000, Ordering::SeqCst); kill_spotify(); }
    let r = crate::patch::apply();
    if was_running { open_spotify(); }
    let mut p = sh.patch.lock().unwrap();
    p.status = crate::patch::status().as_str();
    p.restart_needed = false;
    p.error = r.as_ref().err().cloned();
    r
}

/// Keeps the bridge installed: first run, and again after every Spotify update.
/// Never interrupts music: if Spotify is playing, it waits (the dashboard offers a button).
fn keep_patched(sh: Arc<Shared>) {
    let mut stuck_since: Option<u64> = None;
    let mut retry_at = 0;
    loop {
        let st = crate::patch::status();
        let want = sh.cfg.lock().unwrap().settings.spotify_bridge;
        let mut restart_needed = false;
        let running = spotify_running();
        // Open for a while but never connected: offer a restart instead of waiting forever.
        if running && !sh.bridge.connected() { stuck_since.get_or_insert_with(now_ms); } else { stuck_since = None; }
        let needed = want && st == crate::patch::Status::Needed && !sh.bridge.connected();
        let no_access = needed && !crate::patch::can_write();
        // After a failure wait a minute, so Spotify isn't restarted over and over.
        if needed && !no_access && now_ms() >= retry_at {
            if !running {
                let _one = sh.patching.lock().unwrap();
                if let Err(e) = crate::patch::apply() { log(&format!("patch failed: {e}")); sh.patch.lock().unwrap().error = Some(e); retry_at = now_ms() + 60_000; }
            } else if !spotify_playing() {
                log("Spotify is open without the bridge -> restarting it once to install");
                if let Err(e) = patch_now(&sh) { log(&format!("patch failed: {e}")); retry_at = now_ms() + 60_000; }
            } else {
                restart_needed = true;
            }
        }
        {
            let mut p = sh.patch.lock().unwrap();
            p.status = crate::patch::status().as_str();
            p.restart_needed = restart_needed;
            p.running = running;
            p.no_access = no_access;
            p.stuck = want && stuck_since.is_some_and(|t| now_ms() - t > 40_000);
            if p.status == "ok" { p.error = None; }
        }
        sleep(Duration::from_secs(5));
    }
}

fn ensure_spotify(sh: &Shared) -> bool {
    if sh.bridge.connected() { return true; }
    if !spotify_running() { SUPPRESS_POP_UNTIL.store(now_ms() + 90_000, Ordering::SeqCst); }
    sh.bridge.wait_connected(45, || sh.interrupted())
}

// ───────────── loop runner ─────────────

/// Ads can't be skipped or replaced: leave them alone.
fn is_ad(uri: &Value) -> bool { uri.as_str().is_some_and(|u| u.starts_with("spotify:ad")) }

fn start_item(sh: &Shared, it: &Item) -> Result<(), String> {
    sh.bridge.cmd("play", json!({ "uri": it.uri }))?;
    // Spotify can reset repeat while the new track loads, so confirm repeat-one stuck.
    let mut st = Value::Null;
    for _ in 0..8 {
        sh.bridge.cmd("repeat", json!({ "mode": "track" }))?;
        sh.nap(400);
        st = sh.bridge.cmd("state", json!({}))?;
        *sh.player.lock().unwrap() = st.clone();
        if is_ad(&st["uri"]) || (st["repeat"] == "track" && st["uri"] == it.uri.as_str() && st["playing"] == true) { return Ok(()); }
        if sh.interrupted() { return Err(String::new()); }
    }
    Err(if st["uri"] != it.uri.as_str() { "Spotify wouldn't play this song" } else if st["playing"] != true { "Spotify didn't start playing" } else { "Repeat wouldn't turn on" }.into())
}

/// Play the run's current song on repeat. Sets `r.ok`; gives up early if the user pressed something.
fn play_current(sh: &Shared, r: &mut Run) {
    let it = r.item().clone();
    r.ok = false;
    r.lost = false;
    r.paused = false;
    r.was_playing = true;
    r.reset_clock(now_ms());
    r.note = if sh.bridge.connected() { "Starting…" } else { "Opening Spotify…" }.into();
    publish(sh, Some(r));
    log(&format!("▶ {} — {} ({} min)", it.name, it.artist, r.set.minutes_of(&it)));
    for attempt in 0..5 {
        // Spotify may have only just opened: give it a moment instead of burning the retries.
        if attempt > 0 { sh.nap(2_000); }
        if sh.interrupted() { r.retry_at = 0; return; }
        let res = if ensure_spotify(sh) { start_item(sh, &it) } else { Err("Couldn't reach Spotify".into()) };
        match res {
            Ok(()) => { r.ok = true; r.fails = 0; r.note.clear(); r.reset_clock(now_ms()); return; }
            Err(e) if e.is_empty() => { r.retry_at = 0; return; }
            Err(e) => { log(&format!("   play failed: {e}")); r.note = e; publish(sh, Some(r)); }
        }
    }
    r.fails += 1;
    r.retry_at = now_ms() + 30_000;
}

fn begin(sh: &Shared, set_id: u64, from: Option<usize>) -> Option<Run> {
    let set = sh.cfg.lock().unwrap().sets.iter().find(|s| s.id == set_id).cloned()?;
    let Some(mut r) = Run::new(set, from, now_ms()) else { sh.alert("Add a song to this loop first"); return None };
    log(&format!("loop started: {}", r.set.name));
    r.note = if sh.bridge.connected() { "Starting…" } else { "Opening Spotify…" }.into();
    publish(sh, Some(&r));
    if !ensure_spotify(sh) {
        if !sh.interrupted() { sh.alert("Couldn't reach Spotify, still trying"); }
    } else if let Some(v) = r.set.volume {
        let _ = sh.bridge.cmd("volume", json!({ "percent": v }));
    }
    play_current(sh, &mut r);
    Some(r)
}

fn finish(sh: &Shared, r: &Run, reason: &str) {
    log(&format!("loop finished ({reason}): {}", r.set.name));
    if !sh.bridge.connected() { return; }
    let _ = sh.bridge.cmd("repeat", json!({ "mode": "off" }));
    if r.set.end_action == "continue" { return; }
    let (vol, playing) = { let p = sh.player.lock().unwrap(); (p["volume"].as_u64(), p["playing"] == true) };
    if let (true, true, Some(vol)) = (r.set.fade_out, playing, vol) {
        if let Some(i) = sh.run.lock().unwrap().as_mut() { i.note = "Fading out…".into(); }
        for step in (0..40).rev() {
            let _ = sh.bridge.cmd("volume", json!({ "percent": vol * step / 40 }));
            sh.nap(500);
            if sh.interrupted() { break; }
        }
        let _ = sh.bridge.cmd("pause", json!({}));
        sleep(Duration::from_millis(300));
        if let Ok(v) = sh.bridge.cmd("volume", json!({ "percent": vol })) { *sh.player.lock().unwrap() = v; }
    } else {
        let _ = sh.bridge.cmd("pause", json!({}));
    }
}

/// Next song, or the end of the loop. Returns false when the run is over.
fn next_song(sh: &Shared, r: &mut Run) -> bool {
    if !r.advance() { finish(sh, r, "end of list"); return false; }
    play_current(sh, r);
    true
}

/// Returns false when the run is over.
fn tick(sh: &Shared, r: &mut Run) -> bool {
    let now = now_ms();
    let since = now.saturating_sub(r.last_tick);
    r.last_tick = now;

    // Pick up edits made in the dashboard.
    let set = sh.cfg.lock().unwrap().sets.iter().find(|s| s.id == r.set.id).cloned();
    match set.map(|s| r.resync(s, now)) {
        Some(Edit::Keep) => {}
        Some(Edit::Replay) => { play_current(sh, r); return true; }
        Some(Edit::Over) | None => { finish(sh, r, "its songs were removed"); return false; }
    }
    if r.stop_at().is_some_and(|s| now >= s) { finish(sh, r, "sleep timer"); return false; }

    // Spotify closed, crashed or reloaded.
    if !sh.bridge.connected() {
        r.started += since;
        if !r.lost { r.lost = true; r.last_check = now; }
        if now.saturating_sub(r.last_check) < 4_000 { return true; } // maybe just a reload
        if !r.was_playing { r.note = "Paused: Spotify is closed".into(); return true; }
        if r.reopened_at > 0 && now - r.reopened_at < 120_000 && !spotify_running() {
            sh.alert("Loop stopped because Spotify was closed");
            return false;
        }
        r.note = "Reconnecting to Spotify…".into();
        // Still there: reloading, or taking its time to close. Look again next tick instead of deciding now.
        if spotify_running() { return true; }
        r.reopened_at = now;
        log("   Spotify closed mid-loop, reopening it");
        publish(sh, Some(r));
        ensure_spotify(sh);
        r.last_tick = now_ms();
        return true;
    }
    if r.lost {
        r.lost = false;
        r.note.clear();
        let st = sh.bridge.cmd("state", json!({})).unwrap_or(Value::Null);
        *sh.player.lock().unwrap() = st.clone();
        // It comes back paused: carry on, unless the user had paused it.
        if r.ok && r.was_playing && !(st["playing"] == true && st["uri"] == r.item().uri.as_str()) {
            log("   Spotify is back, resuming the loop");
            r.ok = start_item(sh, &r.item().clone()).is_ok();
            r.retry_at = 0;
        }
        r.last_tick = now_ms();
        return true;
    }

    if !r.ok {
        r.started += since; // silence doesn't count as play time
        if now < r.retry_at { return true; }
        if r.fails > 0 && r.fails < r.order.len() && (r.set.repeat_list || r.pos + 1 < r.order.len()) {
            sh.alert(&format!("Couldn't play “{}”, skipped it", r.item().name));
            return next_song(sh, r);
        }
        play_current(sh, r);
        return true;
    }

    let p = sh.player.lock().unwrap().clone();
    if !p.is_null() {
        r.paused = p["playing"] != true;
        r.was_playing = !r.paused;
        if r.paused { r.started += since; r.last_check = now; return true; } // a paused song waits, it doesn't run out
    }
    if now >= r.ends_at() { return next_song(sh, r); }

    if now.saturating_sub(r.last_check) >= 5_000 && !p.is_null() {
        r.last_check = now;
        if p["uri"] != r.item().uri.as_str() && !is_ad(&p["uri"]) {
            log(&format!("   drifted to {} — restoring", p["title"]));
            let _ = start_item(sh, &r.item().clone());
        } else if p["repeat"] != "track" {
            let _ = sh.bridge.cmd("repeat", json!({ "mode": "track" }));
        }
    }
    true
}

fn publish(sh: &Shared, run: Option<&Run>) {
    *sh.run.lock().unwrap() = run.map(|r| RunInfo {
        set_id: r.set.id,
        set_name: r.set.name.clone(),
        pos: r.pos,
        total: r.order.len(),
        item_index: r.index(),
        item: r.item().clone(),
        started_ms: r.started,
        ends_at_ms: r.ends_at(),
        stop_at_ms: r.stop_at(),
        note: r.note.clone(),
        paused: r.paused,
    });
}

fn runner(sh: Arc<Shared>, rx: mpsc::Receiver<Req>) {
    let mut run: Option<Run> = None;
    let mut awake = false;
    let mut last_min = local_minutes() - 1;
    loop {
        let req = rx.recv_timeout(Duration::from_millis(500));
        if matches!(req, Ok(Req::Start { .. } | Req::Stop | Req::Skip)) { sh.waiting.fetch_sub(1, Ordering::SeqCst); }
        match req {
            Ok(Req::Start { set_id, from }) => {
                if let Some(old) = run.take() { log(&format!("replacing loop {}", old.set.name)); }
                run = begin(&sh, set_id, from);
            }
            Ok(Req::Stop) => {
                if let Some(r) = run.take() {
                    log(&format!("loop stopped by user: {}", r.set.name));
                    publish(&sh, None);
                    if sh.bridge.connected() { let _ = sh.bridge.cmd("repeat", json!({ "mode": "off" })); }
                }
            }
            Ok(Req::Skip) => { if let Some(r) = run.as_mut() { if !next_song(&sh, r) { run = None; } } }
            Ok(Req::Extend(min)) => {
                if let Some(r) = run.as_mut() {
                    r.extra_ms += (min * 60_000.0) as i64;
                    if min < 0.0 { r.hold_until = now_ms() + 5_000; }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }

        // Schedules. Checking the whole gap since last time means a busy engine or a sleeping PC doesn't miss one.
        let min = local_minutes();
        if min != last_min {
            let sets = sh.cfg.lock().unwrap().sets.clone();
            for s in sets.iter().filter(|s| due(&s.schedule, last_min, min)) {
                if s.items.is_empty() { log(&format!("schedule skipped, no songs: {}", s.name)); continue; }
                if run.as_ref().is_some_and(|r| r.set.id == s.id) { log(&format!("schedule: {} is already running", s.name)); continue; }
                log(&format!("schedule fired: {}", s.name));
                run = begin(&sh, s.id, None);
            }
            last_min = min;
        }

        if let Some(r) = run.as_mut() {
            if !sh.interrupted() && !tick(&sh, r) { run = None; }
        }
        if awake != run.is_some() { awake = run.is_some(); keep_awake(awake); }
        publish(&sh, run.as_ref());
    }
}

// ───────────── JSON API for the dashboard ─────────────

fn handle(sh: Arc<Shared>, tx: mpsc::Sender<Req>, mut req: tiny_http::Request) {
    // Browsers always send Origin on cross-site requests: refuse them, so web pages can't drive this.
    if req.headers().iter().any(|h| h.field.equiv("Origin")) {
        let _ = req.respond(tiny_http::Response::from_string("forbidden").with_status_code(403));
        return;
    }
    let mut body = String::new();
    let _ = req.as_reader().read_to_string(&mut body);
    let arg: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let mut quit = false;

    let out: Result<Value, String> = match (req.method().as_str(), req.url()) {
        ("GET", "/status") => { sh.watched.store(now_ms(), Ordering::SeqCst); Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "exe": std::env::current_exe().unwrap_or_default().display().to_string(),
            "alert": sh.alert.lock().unwrap().clone(),
            "connected": sh.bridge.connected(),
            "bridge_port": sh.bridge.port,
            "player": if sh.bridge.connected() { sh.player.lock().unwrap().clone() } else { Value::Null },
            "patch": sh.patch.lock().unwrap().clone(),
            "run": sh.run.lock().unwrap().clone(),
        })) }
        ("GET", "/config") => Ok(serde_json::to_value(&*sh.cfg.lock().unwrap()).unwrap_or(Value::Null)),
        ("POST", "/config") => match serde_json::from_value::<Config>(arg) {
            Ok(c) => {
                let mut cur = sh.cfg.lock().unwrap();
                if cur.settings.start_with_windows != c.settings.start_with_windows { set_autostart(c.settings.start_with_windows); }
                save_config(&c);
                *cur = c;
                Ok(json!({}))
            }
            Err(e) => Err(format!("bad config: {e}")),
        },
        ("POST", "/cmd") => {
            let cmd = arg["cmd"].as_str().unwrap_or("").to_string();
            if !sh.bridge.connected() && !ensure_spotify(&sh) { Err("Spotify isn't connected".into()) } else {
                let r = sh.bridge.cmd(&cmd, arg["args"].clone());
                // Most commands answer with the new player state: use it right away instead of waiting for the next poll.
                if let Ok(v) = &r { if v["playing"].is_boolean() && v["uri"].is_string() { *sh.player.lock().unwrap() = v.clone(); } }
                r
            }
        }
        ("POST", "/run") => {
            let r = match arg["action"].as_str() {
                Some("start") => Req::Start { set_id: arg["set_id"].as_u64().unwrap_or(0), from: arg["from"].as_u64().map(|x| x as usize) },
                Some("skip") => Req::Skip,
                Some("extend") => Req::Extend(arg["minutes"].as_f64().unwrap_or(10.0)),
                _ => Req::Stop,
            };
            if !matches!(r, Req::Extend(_)) { sh.waiting.fetch_add(1, Ordering::SeqCst); }
            let _ = tx.send(r);
            Ok(json!({}))
        }
        ("POST", "/patch") => match arg["action"].as_str() {
            Some("remove") => {
                sh.cfg.lock().unwrap().settings.spotify_bridge = false;
                save_config(&sh.cfg.lock().unwrap());
                let _one = sh.patching.lock().unwrap();
                let was_running = spotify_running();
                if was_running { SUPPRESS_POP_UNTIL.store(now_ms() + 30_000, Ordering::SeqCst); kill_spotify(); }
                let r = crate::patch::remove();
                if was_running { open_spotify(); }
                r.map(|_| json!({}))
            }
            _ => {
                sh.cfg.lock().unwrap().settings.spotify_bridge = true;
                save_config(&sh.cfg.lock().unwrap());
                let access = match (arg["action"].as_str(), spotify_apps()) {
                    (Some("access"), Some(apps)) if !crate::patch::can_write() => request_access(&apps),
                    _ => Ok(()),
                };
                access.and_then(|_| patch_now(&sh)).map(|_| json!({}))
            }
        },
        ("POST", "/quit") => { quit = true; Ok(json!({})) }
        _ => Err("not found".into()),
    };

    let payload = match out { Ok(v) => json!({ "ok": true, "result": v }), Err(e) => json!({ "ok": false, "error": e }) };
    let header: tiny_http::Header = "Content-Type: application/json".parse().unwrap();
    let _ = req.respond(tiny_http::Response::from_string(payload.to_string()).with_header(header));
    if quit {
        log("engine quit from dashboard");
        if sh.run.lock().unwrap().is_some() && sh.bridge.connected() { let _ = sh.bridge.cmd("repeat", json!({ "mode": "off" })); }
        std::process::exit(0);
    }
}
