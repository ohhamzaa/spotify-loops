"""End-to-end test of a running engine: starts real loops and checks what the player does.

    python tests/e2e.py            drives your own Spotify (quietly; puts your loops and volume back after)
    python tests/e2e.py --fake     uses fake_player.py instead of a signed-in Spotify (Linux, macOS)
"""
import json, os, signal, subprocess, sys, tempfile, time, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
fails = 0


def api(path, body=None):
    req = urllib.request.Request("http://127.0.0.1:4790" + path, json.dumps(body).encode() if body is not None else None)
    v = json.load(urllib.request.urlopen(req, timeout=60))
    if not v["ok"]:
        raise RuntimeError(v["error"])
    return v["result"]


def cmd(name, **args):
    return api("/cmd", {"cmd": name, "args": args})


def run(**kw):
    return api("/run", kw)


def until(test, secs, every=0.2):
    t = time.time()
    while time.time() - t < secs:
        s = api("/status")
        try:
            if test(s):
                return s, round(time.time() - t, 1)
        except TypeError:
            pass  # no player or no loop right now
        time.sleep(every)
    return None, secs


def check(name, ok, info=""):
    global fails
    fails += not ok
    print("PASS" if ok else "FAIL", name, info, flush=True)


def kill_spotify():
    c = ["taskkill", "/F", "/IM", "Spotify.exe"] if os.name == "nt" else ["pkill", "-9", "-x", "Spotify" if sys.platform == "darwin" else "spotify"]
    subprocess.run(c, capture_output=True)


fake = subprocess.Popen([sys.executable, os.path.join(HERE, "fake_player.py")]) if "--fake" in sys.argv else None
sys.stdout.reconfigure(encoding="utf8")
s, _ = until(lambda s: s["connected"] and s["player"], 40)
assert s, "not connected to Spotify"
if s["player"]["playing"] or s["run"]:
    sys.exit("Spotify is playing. Pause it (and stop any loop) first.")
print("version", s["version"])
saved, vol = api("/config"), s["player"]["volume"]
try:
    songs = [{"uri": h["uri"], "name": h["name"], "artist": h["by"], "duration_ms": h["duration_ms"]} for h in cmd("search", query="Daft Punk", type="track", limit=3)]
    T = {"id": 99, "name": "_test", "items": songs[:2], "default_minutes": 60, "volume": 5}

    def save(**kw):
        api("/config", {**saved, "sets": saved["sets"] + [{**T, **kw}]})

    def playing(i):
        return lambda s: s["run"]["note"] == "" and s["player"]["playing"] and s["player"]["uri"] == songs[i]["uri"] and s["player"]["repeat"] == "track"

    save(items=[]); run(action="start", set_id=99)
    s, t = until(lambda s: "Add a song" in s["alert"][1], 3); check("empty loop says what to do", s, t)
    save(); run(action="start", set_id=99)
    s, t = until(playing(0), 12); check("plays on repeat-one", s, t)
    before = api("/status")["run"]["ends_at_ms"]; save(default_minutes=30); time.sleep(1.2)
    check("edits apply while running", before - api("/status")["run"]["ends_at_ms"] == 1800000)
    cmd("pause"); time.sleep(1.5); a = api("/status")["run"]; time.sleep(4); b = api("/status")["run"]
    check("pausing pauses the timer", b["paused"] and 3000 < b["ends_at_ms"] - a["ends_at_ms"] < 5000)
    cmd("resume"); until(lambda s: not s["run"]["paused"], 4)
    save(items=songs[1:2]); s, t = until(playing(1), 12); check("removing the current song moves on", s, t)
    save(items=songs[1:3]); time.sleep(0.8); run(action="skip"); s, t = until(playing(2), 10); check("add a song, skip to it", s, t)
    save(default_minutes=0.1); run(action="start", set_id=99); until(playing(0), 12)
    s, t = until(playing(1), 12); check("time's up: next song", s, t)
    s, t = until(playing(0), 12); check("list starts over", s, t)

    save(); time.sleep(1); kill_spotify()
    s, t = until(lambda s: not s["connected"], 5); check("notices Spotify closing", s and s["player"] is None, t)
    s, t = until(lambda s: s["connected"] and playing(s["run"]["pos"])(s), 50); check("Spotify crash: loop comes back", s, t)
    kill_spotify(); s, t = until(lambda s: s["run"] is None, 20); check("closed twice: loop stops", s, t)
    if fake:  # a process called "spotify" that hangs around for 7 seconds after Spotify is gone
        until(lambda s: s["connected"] or run(action="start", set_id=99), 40); run(action="start", set_id=99); until(playing(0), 20)
        name = "Spotify" if sys.platform == "darwin" else "spotify"
        kill_spotify(); until(lambda s: not s["connected"], 5); fake.send_signal(signal.SIGSTOP)
        slow = os.path.join(tempfile.mkdtemp(), name); open(slow + ".c", "w").write("#include <unistd.h>\nint main(){sleep(7);}")
        subprocess.run(["cc", slow + ".c", "-o", slow], check=True); p = subprocess.Popen([slow]); p.wait(); fake.send_signal(signal.SIGCONT)
        s, t = until(lambda s: s["connected"] and playing(0)(s), 20); check("Spotify closes slowly: loop comes back", s, t)
        run(action="stop"); kill_spotify(); until(lambda s: not s["connected"], 5); time.sleep(1)
    run(action="start", set_id=99); time.sleep(0.6); run(action="stop")
    s, t = until(lambda s: s["run"] is None, 5, 0.05); check("stop while Spotify is opening", s, t)
    until(lambda s: s["connected"] and s["player"], 40); time.sleep(1)

    run(action="start", set_id=99); until(playing(0), 20); save(stop_after_hours=0.001)
    s, t = until(lambda s: s["run"] is None, 45); time.sleep(0.5); p = api("/status")["player"]
    check("sleep timer: fades, pauses, volume back", s and not p["playing"] and p["volume"] == 5, t)
    save(schedule={"enabled": True, "time": time.strftime("%H:%M", time.localtime(time.time() + 60)), "days": [True] * 7})
    s, t = until(playing(0), 75, 0.5); check("schedule starts by itself", s, t)
finally:
    run(action="stop"); api("/config", saved); time.sleep(1)
    cmd("volume", percent=vol); cmd("pause")
    if fake: fake.kill()
print("all good" if not fails else f"{fails} failed")
sys.exit(bool(fails))
