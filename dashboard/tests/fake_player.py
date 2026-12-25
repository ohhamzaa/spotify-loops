"""Stands in for the script inside Spotify, so loops can be tested without a Spotify account.

Connects to the engine like inject.js does (same WebSocket ports and commands) and pretends to play songs.
It's only "there" while a real Spotify process runs, so closing Spotify looks the same as it does for real.
"""
import base64, json, os, socket, struct, subprocess, sys, threading, time

NAME = "Spotify" if sys.platform == "darwin" else "spotify"
SONGS = [{"type": "track", "uri": f"spotify:track:{'%022d' % i}", "name": f"Test song {i}", "by": "Nobody", "duration_ms": 180000} for i in range(1, 4)]
P = {"uri": SONGS[2]["uri"], "playing": False, "repeat": "off", "volume": 80, "shuffle": False}


def running():
    return subprocess.run(["pgrep", "-x", NAME], capture_output=True).returncode == 0


def state():
    s = next((s for s in SONGS if s["uri"] == P["uri"]), SONGS[0])
    return {**P, "title": s["name"], "artist": s["by"], "duration_ms": s["duration_ms"], "position_ms": 1000}


def do(cmd, a):
    if cmd == "search":
        return SONGS[: a.get("limit", 5)]
    if cmd == "play" and a.get("uri"):
        P.update(uri=a["uri"], playing=True)
    elif cmd in ("play", "resume"):
        P["playing"] = True
    elif cmd == "pause":
        P["playing"] = False
    elif cmd == "toggle":
        P["playing"] = not P["playing"]
    elif cmd == "repeat":
        P["repeat"] = a["mode"]
    elif cmd == "volume":
        P["volume"] = round(a["percent"])
    elif cmd != "state":
        raise ValueError(f"fake player can't {cmd}")
    return state()


def read(s, n):
    b = b""
    while len(b) < n:
        c = s.recv(n - len(b))
        if not c:
            raise ConnectionError
        b += c
    return b


def session(port):
    s = socket.create_connection(("127.0.0.1", port), 2)
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall(f"GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nOrigin: https://xpui.app.spotify.com\r\n\r\n".encode())
    head = b""
    while not head.endswith(b"\r\n\r\n"):
        head += read(s, 1)
    assert b" 101 " in head, head
    s.settimeout(None)
    threading.Thread(target=lambda: (wait_gone(), s.shutdown(socket.SHUT_RDWR)), daemon=True).start()
    P["playing"] = False  # Spotify always comes back paused
    while True:
        op, n = read(s, 2)
        n &= 127
        if n == 126:
            n = struct.unpack(">H", read(s, 2))[0]
        data = read(s, n)
        if op & 15 == 8:
            return
        m = json.loads(data)
        try:
            r = {"id": m["id"], "ok": True, "result": do(m["cmd"], m.get("args") or {})}
        except Exception as e:
            r = {"id": m["id"], "ok": False, "error": str(e)}
        out = json.dumps(r).encode()
        size = bytes([128 | len(out)]) if len(out) < 126 else bytes([128 | 126]) + struct.pack(">H", len(out))
        s.sendall(b"\x81" + size + b"\0\0\0\0" + out)


def wait_gone():
    while running():
        time.sleep(0.1)


if __name__ == "__main__":
    while True:
        if running():
            time.sleep(1.5)  # starting up
            try:
                session(4774)
            except (OSError, ConnectionError, AssertionError):
                pass
        time.sleep(0.3)
