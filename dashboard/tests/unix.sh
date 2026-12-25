#!/usr/bin/env bash
# Whole life of the app on Linux or macOS, with the real Spotify app: install, connect, loops, screens, uninstall.
#   tests/unix.sh path/to/spotify-loops screenshots-folder
# Meant for a test machine: it closes Spotify and uninstalls Spotify Loops at the end.
set -euo pipefail
bin=$1; shots=$2; here=$(cd "$(dirname "$0")" && pwd)
if [ "$(uname)" = Darwin ]; then
  apps=/Applications/Spotify.app/Contents/Resources/Apps; root="$HOME/Applications/Spotify Loops.app"; exe="$root/Contents/MacOS/SpotifyLoops"
  data="$HOME/Library/Application Support/spotify-loops"; auto="$HOME/Library/LaunchAgents/io.github.ohhamzaa.spotify-loops.plist"; name=Spotify
else
  apps=/usr/share/spotify/Apps; root="$HOME/.local/share/spotify-loops"; exe="$root/SpotifyLoops"
  data="$HOME/.config/spotify-loops"; auto="$HOME/.config/autostart/spotify-loops.desktop"; name=spotify
fi
trap 'code=$?; [ $code = 0 ] || { echo "FAILED"; tail -40 "$data/engine.log"; curl -sm 3 http://127.0.0.1:4790/status; }; pkill -f fake_player.py || true' EXIT
status() { curl -sm 3 http://127.0.0.1:4790/status || true; }
wait_for() { for _ in $(seq 1 "$2"); do status | grep -q "$1" && return; sleep 0.5; done; echo "never saw $1"; status; return 1; }

echo "== install"
mkdir -p "$shots"; tmp=$(mktemp -d); cp "$bin" "$tmp/SpotifyLoops"
"$tmp/SpotifyLoops"
wait_for '"version"' 40
test -x "$exe"; test -f "$auto"; status | grep -q "$root"
[ "$(uname)" = Linux ] || { codesign --verify --strict "$root"; plutil -lint "$auto" "$root/Contents/Info.plist"; }

echo "== connect"
wait_for '"status":"ok"' 30
grep -q spotify-loops.js "$apps/xpui/index.html"

echo "== loops"
if [ $name = Spotify ]; then open -a "${apps%/Contents*}"; else "${apps%/Apps}/spotify" >/dev/null 2>&1 & fi
python3 "$here/e2e.py" --fake

echo "== screens"
python3 "$here/fake_player.py" & sleep 3
"$exe" --tour "$shots" & t=$!
for _ in $(seq 1 90); do kill -0 $t 2>/dev/null || break; sleep 1; done
kill $t 2>/dev/null || true
echo "$(ls "$shots" | wc -l) screenshots"

echo "== uninstall"
"$exe" --uninstall --yes
sleep 1
test ! -e "$root"; test ! -e "$auto"; test -f "$data/config.json"; test -f "$apps/xpui.spa"; test ! -e "$apps/xpui"
[ -z "$(status)" ]
pkill -x "$name" || true
echo "ALL GOOD"
