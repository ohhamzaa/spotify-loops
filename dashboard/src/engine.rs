//! Background engine (`--daemon`): no window, a few MB of RAM.
//! Hosts the Spotify bridge, runs loops + schedules, pops the dashboard when Spotify opens,
//! and serves a tiny JSON API on 127.0.0.1:4790 for the dashboard.
use crate::bridge::Bridge;
use crate::model::*;
use crate::util::*;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

use std::sync::atomic::{AtomicU64, Ordering};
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
}

struct Shared {
    cfg: Mutex<Config>,
    run: Mutex<Option<RunInfo>>,
    player: Mutex<Value>,
    bridge: Arc<Bridge>,
    patch: Mutex<PatchState>,
}

/// Bridge-install state, shown in the dashboard.
#[derive(Serialize, Clone, Default)]
struct PatchState {
    status: &'static str,
    /// Installed, but Spotify is busy playing — it picks the bridge up on its next start.
    restart_needed: bool,
    error: Option<String>,
}

enum Req {
    Start { set_id: u64, from: usize },
    Stop,
    Skip,
    Extend(f64),
}

struct Run {
    set: LoopSet,
    order: Vec<usize>,
    pos: usize,
    started: u64,
    ends_at: u64,
    stop_at: Option<u64>,
    last_check: u64,
    note: String,
}

fn config_path() -> std::path::PathBuf { data_dir().join("config.json") }

fn load_config() -> Config {
    if let Ok(s) = std::fs::read_to_string(config_path()) {
        if let Ok(c) = serde_json::from_str::<Config>(&s) { return c; }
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
    let sh = Arc::new(Shared { cfg: Mutex::new(cfg), run: Mutex::new(None), player: Mutex::new(Value::Null), bridge, patch: Mutex::new(PatchState::default()) });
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
    loop {
        let v = if sh.bridge.connected() { sh.bridge.call("state", json!({}), Duration::from_secs(2)).unwrap_or(Value::Null) } else { Value::Null };
        *sh.player.lock().unwrap() = v;
        sleep(Duration::from_millis(400));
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
    loop {
        let st = crate::patch::status();
        let want = sh.cfg.lock().unwrap().settings.spotify_bridge;
        let mut restart_needed = false;
        if want && st == crate::patch::Status::Needed && !sh.bridge.connected() {
            if !spotify_running() {
                if let Err(e) = crate::patch::apply() { log(&format!("patch failed: {e}")); sh.patch.lock().unwrap().error = Some(e); }
            } else if !spotify_playing() {
                log("Spotify is open without the bridge -> restarting it once to install");
                let _ = patch_now(&sh);
            } else {
                restart_needed = true;
            }
        }
        {
            let mut p = sh.patch.lock().unwrap();
            p.status = crate::patch::status().as_str();
            p.restart_needed = restart_needed;
            if p.status == "ok" { p.error = None; }
        }
        sleep(Duration::from_secs(5));
    }
}

fn ensure_spotify(sh: &Shared) -> bool {
    if sh.bridge.connected() { return true; }
    if !spotify_running() { SUPPRESS_POP_UNTIL.store(now_ms() + 90_000, Ordering::SeqCst); }
    sh.bridge.wait_connected(45)
}

// ───────────── loop runner ─────────────

fn shuffled(n: usize, first: Option<usize>) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut x = now_ms() | 1; // xorshift, plenty random for song order
    for i in (1..n).rev() {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
    if let Some(f) = first { if let Some(p) = v.iter().position(|&i| i == f) { v.swap(0, p); } }
    v
}

fn start_item(sh: &Shared, it: &Item) -> Result<(), String> {
    sh.bridge.cmd("play", json!({ "uri": it.uri }))?;
    // Spotify can reset repeat while the new track loads, so confirm repeat-one stuck.
    for _ in 0..8 {
        sh.bridge.cmd("repeat", json!({ "mode": "track" }))?;
        sleep(Duration::from_millis(400));
        let st = sh.bridge.cmd("state", json!({}))?;
        if st["repeat"] == "track" && st["uri"] == it.uri.as_str() { return Ok(()); }
    }
    Err("repeat-one wouldn't stick".into())
}

fn play_current(sh: &Shared, r: &mut Run) {
    let it = r.set.items[r.order[r.pos]].clone();
    let now = now_ms();
    r.started = now;
    r.ends_at = now + (r.set.minutes_of(&it) * 60_000.0) as u64;
    r.last_check = now;
    log(&format!("▶ {} — {} ({} min)", it.name, it.artist, r.set.minutes_of(&it)));
    r.note.clear();
    for attempt in 0..6 {
        match start_item(sh, &it) {
            Ok(()) => { r.note.clear(); return; }
            Err(e) => {
                log(&format!("   play failed: {e}"));
                r.note = e;
                // Spotify may have only just opened: give it a moment instead of burning the retries.
                if attempt < 5 { sleep(Duration::from_secs(2)); ensure_spotify(sh); }
            }
        }
    }
}

fn begin(sh: &Shared, set_id: u64, from: usize) -> Option<Run> {
    let set = sh.cfg.lock().unwrap().sets.iter().find(|s| s.id == set_id).cloned()?;
    if set.items.is_empty() { return None; }
    if !ensure_spotify(sh) { log("couldn't reach Spotify to start a loop"); return None; }
    let from = from.min(set.items.len() - 1);
    let (order, pos) = if set.shuffle_order { (shuffled(set.items.len(), Some(from)), 0) } else { ((0..set.items.len()).collect(), from) };
    if let Some(v) = set.volume { let _ = sh.bridge.cmd("volume", json!({ "percent": v })); }
    let now = now_ms();
    let mut r = Run {
        stop_at: set.stop_after_hours.filter(|h| *h > 0.0).map(|h| now + (h * 3_600_000.0) as u64),
        set, order, pos, started: now, ends_at: now, last_check: now, note: String::new(),
    };
    log(&format!("loop started: {}", r.set.name));
    play_current(sh, &mut r);
    Some(r)
}

fn finish(sh: &Shared, r: &Run, reason: &str) {
    log(&format!("loop finished ({reason}): {}", r.set.name));
    let _ = sh.bridge.cmd("repeat", json!({ "mode": "off" }));
    if r.set.end_action == "continue" { return; }
    if r.set.fade_out {
        let vol = sh.player.lock().unwrap()["volume"].as_u64().unwrap_or(70);
        for step in (0..10).rev() {
            let _ = sh.bridge.cmd("volume", json!({ "percent": vol * step / 10 }));
            sleep(Duration::from_secs(2));
        }
        let _ = sh.bridge.cmd("pause", json!({}));
        sleep(Duration::from_millis(300));
        let _ = sh.bridge.cmd("volume", json!({ "percent": vol }));
    } else {
        let _ = sh.bridge.cmd("pause", json!({}));
    }
}

/// Returns false when the run is over.
fn tick(sh: &Shared, r: &mut Run) -> bool {
    let now = now_ms();
    if r.stop_at.is_some_and(|s| now >= s) {
        finish(sh, r, "sleep timer");
        return false;
    }
    if now >= r.ends_at {
        r.pos += 1;
        if r.pos >= r.order.len() {
            if !r.set.repeat_list { finish(sh, r, "end of list"); return false; }
            r.pos = 0;
            if r.set.shuffle_order { r.order = shuffled(r.order.len(), None); }
        }
        play_current(sh, r);
        return true;
    }
    if now - r.last_check >= 10_000 {
        r.last_check = now;
        let p = sh.player.lock().unwrap().clone();
        let it = &r.set.items[r.order[r.pos]];
        if p.is_null() {
            ensure_spotify(sh);
        } else if p["uri"] != it.uri.as_str() {
            // Something else took over (Spotify restarted, a skip...). Respect a manual pause.
            if p["playing"] == true {
                log(&format!("   drifted to {} — restoring", p["title"]));
                let _ = start_item(sh, it);
            }
        } else if p["repeat"] != "track" {
            let _ = sh.bridge.cmd("repeat", json!({ "mode": "track" }));
        }
    }
    true
}

fn publish(sh: &Shared, run: &Option<Run>) {
    *sh.run.lock().unwrap() = run.as_ref().map(|r| RunInfo {
        set_id: r.set.id,
        set_name: r.set.name.clone(),
        pos: r.pos,
        total: r.order.len(),
        item_index: r.order[r.pos],
        item: r.set.items[r.order[r.pos]].clone(),
        started_ms: r.started,
        ends_at_ms: r.ends_at,
        stop_at_ms: r.stop_at,
        note: r.note.clone(),
    });
}

fn runner(sh: Arc<Shared>, rx: mpsc::Receiver<Req>) {
    let mut run: Option<Run> = None;
    let mut last_minute = String::new();
    let mut fired: HashMap<u64, String> = HashMap::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Req::Start { set_id, from }) => {
                if let Some(old) = run.take() { log(&format!("replacing loop {}", old.set.name)); }
                run = begin(&sh, set_id, from);
            }
            Ok(Req::Stop) => {
                if let Some(r) = run.take() {
                    log(&format!("loop stopped by user: {}", r.set.name));
                    let _ = sh.bridge.cmd("repeat", json!({ "mode": "off" }));
                }
            }
            Ok(Req::Skip) => { if let Some(r) = run.as_mut() { r.ends_at = 0; } }
            Ok(Req::Extend(min)) => {
                if let Some(r) = run.as_mut() { r.ends_at = (r.ends_at as i64 + (min * 60_000.0) as i64).max(now_ms() as i64 + 5_000) as u64; }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }

        // Schedules: checked once per minute.
        let t = local_time();
        let minute = format!("{} {:02}:{:02}", t.date, t.hour, t.minute);
        if minute != last_minute {
            last_minute = minute;
            let sets = sh.cfg.lock().unwrap().sets.clone();
            for s in sets {
                let due = s.schedule.enabled && s.schedule.days[t.weekday_mon0] && parse_hhmm(&s.schedule.time) == Some((t.hour, t.minute));
                if due && fired.get(&s.id) != Some(&t.date) {
                    fired.insert(s.id, t.date.clone());
                    log(&format!("schedule fired: {}", s.name));
                    run = begin(&sh, s.id, 0);
                }
            }
        }

        if let Some(r) = run.as_mut() {
            if !tick(&sh, r) { run = None; }
        }
        publish(&sh, &run);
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
        ("GET", "/status") => Ok(json!({
            "connected": sh.bridge.connected(),
            "bridge_port": sh.bridge.port,
            "player": sh.player.lock().unwrap().clone(),
            "patch": sh.patch.lock().unwrap().clone(),
            "run": sh.run.lock().unwrap().clone(),
        })),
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
            if !sh.bridge.connected() && !ensure_spotify(&sh) { Err("Spotify isn't connected".into()) } else { sh.bridge.cmd(&cmd, arg["args"].clone()) }
        }
        ("POST", "/run") => {
            let r = match arg["action"].as_str() {
                Some("start") => Req::Start { set_id: arg["set_id"].as_u64().unwrap_or(0), from: arg["from"].as_u64().unwrap_or(0) as usize },
                Some("skip") => Req::Skip,
                Some("extend") => Req::Extend(arg["minutes"].as_f64().unwrap_or(10.0)),
                _ => Req::Stop,
            };
            let _ = tx.send(r);
            Ok(json!({}))
        }
        ("POST", "/patch") => match arg["action"].as_str() {
            Some("remove") => {
                sh.cfg.lock().unwrap().settings.spotify_bridge = false;
                save_config(&sh.cfg.lock().unwrap());
                let was_running = spotify_running();
                if was_running { SUPPRESS_POP_UNTIL.store(now_ms() + 30_000, Ordering::SeqCst); kill_spotify(); }
                let r = crate::patch::remove();
                if was_running { open_spotify(); }
                r.map(|_| json!({}))
            }
            _ => {
                sh.cfg.lock().unwrap().settings.spotify_bridge = true;
                save_config(&sh.cfg.lock().unwrap());
                patch_now(&sh).map(|_| json!({}))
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
        let _ = sh.bridge.cmd("repeat", json!({ "mode": "off" }));
        std::process::exit(0);
    }
}
