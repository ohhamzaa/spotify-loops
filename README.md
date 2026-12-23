# Spotify Loops

Put a song on repeat for a set time (say, one hour), then move on to the next song and do the same.
Made for falling asleep to music: schedules, a sleep timer and fade-out included.

It drives the **real Spotify desktop app**: no Web API, no developer account, no browser player,
no Spicetify. One exe, nothing else to install.

![Spotify Loops dashboard](docs/screenshot.png)

## What's in here

| Folder | What it is |
| --- | --- |
| [`dashboard/`](dashboard) | Rust + egui app. A tiny background engine (~2.5 MB RAM) runs loops and schedules; the dashboard is where you build loops. It also connects itself to Spotify. |
| [`mcp/`](mcp) | Optional MCP server so an AI assistant can control Spotify too (uses the same in-app bridge). |

## Features
- Loops: a list of songs, each repeated for its own time (default 60 min), then the next one
- Repeat the whole list, shuffle order, pause or keep playing when it's done
- Fade out at the end, set the volume when a loop starts, sleep timer
- Schedules: start a loop at a time on chosen days (it opens Spotify if it's closed)
- Search Spotify and add songs, or add whatever is playing right now
- Starts with Windows; the dashboard pops up when Spotify opens
- Arabic / Hebrew titles display correctly (right-to-left text)

## Install (Windows)

Use the desktop Spotify from [spotify.com](https://www.spotify.com/download/) (the Microsoft Store version can't be connected).

1. Download `SpotifyLoops.exe` from [Releases](../../releases/latest), put it anywhere, and run it.
2. That's it. It connects to Spotify by itself (Spotify restarts once, a few seconds), starts with
   Windows, and pops up when you open Spotify.

When Spotify updates, Spotify Loops reconnects by itself. It never restarts Spotify while music is playing:
if it needs to, the sidebar says **Restart Spotify to connect** and you click it when it suits you.
To undo everything, turn off Settings → **Connect to Spotify** (Spotify goes back to stock).

**Build from source instead** (needs [Rust](https://rustup.rs)):
```powershell
cd dashboard
cargo build --release
Start-Process target\release\spotify-loops.exe
```

## Optional: let an AI control Spotify (MCP)
`mcp/` also builds a stdio [MCP](https://modelcontextprotocol.io) server (needs the .NET 10 SDK) with these tools:
`now_playing`, `play`, `pause`, `toggle`, `next`, `previous`, `seek`, `volume`, `shuffle`, `repeat`,
`search`, `queue_add`, `queue`, `playlists`, `like`, `open`, `launch`.
It talks to the same script inside Spotify, so run Spotify Loops once first.
```powershell
cd mcp
dotnet publish -c Release -o dist
claude mcp add spotify -- "$PWD\dist\spotify-mcp.exe"
```

## How it works
- Spotify's UI is a web app shipped as `%APPDATA%\Spotify\Apps\xpui.spa` (a zip). Spotify Loops unpacks it
  to `Apps\xpui\` (Spotify loads the folder when the zip is gone), keeps a copy of the original, and adds one
  `<script>` tag for [`inject.js`](dashboard/src/inject.js). This is the same trick Spicetify uses, minus everything else:
  Spotify's own code isn't changed. See [`patch.rs`](dashboard/src/patch.rs).
- The script finds the app's internal player object through React, then connects out to
  `ws://127.0.0.1:4774-4778` and runs commands on Spotify's own player (play, repeat, volume, search...).
  Everything stays on your machine.
- Engine API: `127.0.0.1:4790`. Dashboard single-instance lock: `127.0.0.1:4791`.
- Config and log: `%APPDATA%\spotify-loops\` (`config.json`, `engine.log`).

## Notes
- Windows only.
- Not affiliated with or endorsed by Spotify. It modifies the Spotify client's UI files; use it at your own risk.
- Already use Spicetify? That's fine: Spotify Loops just adds its script next to it.

## License
[MIT](LICENSE)
