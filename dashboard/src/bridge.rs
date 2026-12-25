//! WebSocket server the script inside Spotify (inject.js) connects to (it tries ports 4774-4778).
//! `call()` sends a command to the Spotify app and waits for its reply.
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tungstenite::Message;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};

pub struct Bridge {
    out: Mutex<Option<mpsc::Sender<String>>>,
    pending: Mutex<HashMap<u64, mpsc::Sender<Result<Value, String>>>>,
    next_id: AtomicU64,
    generation: AtomicU64,
    pub port: u16,
}

impl Bridge {
    pub fn start() -> Arc<Bridge> {
        let (mut listener, mut port) = (None, 0);
        for p in 4774..=4778 {
            if let Ok(l) = TcpListener::bind(("127.0.0.1", p)) { listener = Some(l); port = p; break; }
        }
        let b = Arc::new(Bridge {
            out: Mutex::new(None), pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1), generation: AtomicU64::new(0), port,
        });
        if let Some(l) = listener {
            let b2 = b.clone();
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    let b3 = b2.clone();
                    std::thread::spawn(move || b3.serve(s));
                }
            });
        }
        b
    }

    pub fn connected(&self) -> bool { self.out.lock().unwrap().is_some() }

    fn serve(&self, stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        // Only the Spotify app may attach — blocks web pages from talking to this port.
        let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            let origin = req.headers().get("origin").and_then(|v| v.to_str().ok()).unwrap_or("");
            if origin.ends_with(".spotify.com") || origin.starts_with("https://xpui") {
                Ok(resp)
            } else {
                Err(tungstenite::http::Response::builder().status(403).body(None).unwrap())
            }
        };
        let Ok(mut ws) = tungstenite::accept_hdr(stream, check) else { return };
        let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(25)));

        let (tx, rx) = mpsc::channel::<String>();
        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *self.out.lock().unwrap() = Some(tx);
        crate::util::log("bridge: Spotify connected");

        'outer: loop {
            while let Ok(m) = rx.try_recv() {
                if ws.send(Message::text(m)).is_err() { break 'outer; }
            }
            match ws.read() {
                Ok(Message::Text(t)) => self.on_reply(t.as_str()),
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        if self.generation.load(Ordering::SeqCst) == my_gen {
            *self.out.lock().unwrap() = None;
            crate::util::log("bridge: Spotify disconnected");
        }
    }

    fn on_reply(&self, text: &str) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        let Some(id) = v["id"].as_u64() else { return };
        if let Some(tx) = self.pending.lock().unwrap().remove(&id) {
            let r = if v["ok"].as_bool() == Some(true) { Ok(v["result"].clone()) } else { Err(v["error"].as_str().unwrap_or("Spotify error").to_string()) };
            let _ = tx.send(r);
        }
    }

    pub fn call(&self, cmd: &str, args: Value, timeout: Duration) -> Result<Value, String> {
        let tx = self.out.lock().unwrap().clone().ok_or("Spotify isn't connected yet (open Spotify; Spotify Loops connects to it by itself)")?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (rtx, rrx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, rtx);
        let sent = tx.send(json!({ "id": id, "cmd": cmd, "args": args }).to_string());
        let r = match sent {
            Ok(()) => rrx.recv_timeout(timeout).unwrap_or_else(|_| Err(format!("Spotify didn't answer `{cmd}`"))),
            Err(_) => Err("Spotify connection dropped".into()),
        };
        self.pending.lock().unwrap().remove(&id);
        r
    }

    pub fn cmd(&self, cmd: &str, args: Value) -> Result<Value, String> { self.call(cmd, args, Duration::from_secs(8)) }

    /// Wait until the extension connects (launching Spotify if it isn't running).
    pub fn wait_connected(&self, secs: u64, cancel: impl Fn() -> bool) -> bool {
        if self.connected() { return true; }
        let mut launched = false;
        for i in 0..secs * 10 {
            // Checked more than once: right after closing, Spotify can still look like it's running.
            if !launched && i % 10 == 0 && !crate::util::spotify_running() { crate::util::launch_spotify(); launched = true; }
            std::thread::sleep(Duration::from_millis(100));
            if self.connected() { return true; }
            if cancel() { return false; }
        }
        false
    }
}
