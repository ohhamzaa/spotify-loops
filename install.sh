#!/bin/sh
# Spotify Loops for Linux and macOS: download the latest release and run it. It installs itself in your home folder.
set -e
case "$(uname -s) $(uname -m)" in
  Darwin*) file=SpotifyLoops-macos ;;
  "Linux x86_64") file=SpotifyLoops-linux ;;
  *) echo "Sorry, there's no build for $(uname -s) $(uname -m) (Spotify has no app for it either)."; exit 1 ;;
esac
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
echo "Downloading Spotify Loops..."
curl -fsSL "https://github.com/ohhamzaa/spotify-loops/releases/latest/download/$file" -o "$dir/SpotifyLoops"
chmod +x "$dir/SpotifyLoops"
"$dir/SpotifyLoops"
echo "Done. Spotify Loops is opening; next time, find it in your apps."
