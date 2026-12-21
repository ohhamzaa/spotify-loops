# Spotify Loops

Put a song on repeat for a set time (say, one hour), then move on to the next song and do the same.
Made for falling asleep to music: schedules, a sleep timer and fade-out included.

It drives the **real Spotify desktop app**: no Web API, no developer account, no browser player.

![Spotify Loops dashboard](docs/screenshot.png)

## What's in here

| Folder | What it is |
| --- | --- |
| [`dashboard/`](dashboard) | Rust + egui app. A tiny background engine (~2.5 MB RAM) runs loops and schedules; the dashboard is where you build loops. |
| [`mcp/`](mcp) | A Spicetify extension that runs inside Spotify (the bridge), plus an optional MCP server so an AI assistant can control Spotify too. |

## Features
- Loops: a list of songs, each repeated for its own time (default 60 min), then the next one
- Repeat the whole list, shuffle order, pause or keep playing when it's done
- Fade out at the end, set the volume when a loop starts, sleep timer
- Schedules: start a loop at a time on chosen days (it opens Spotify if it's closed)
- Search Spotify and add songs, or add whatever is playing right now
- Starts with Windows; the dashboard pops up when Spotify opens
- Arabic / Hebrew titles display correctly (right-to-left text)

## Install (Windows)

**1. Load the bridge into Spotify.** This installs [Spicetify](https://spicetify.app) and the extension:
```powershell
powershell -ExecutionPolicy Bypass -File mcp\setup.ps1
```

**2. Build and start the dashboard** (needs [Rust](https://rustup.rs)):
```powershell
cd dashboard
cargo build --release
mkdir bin -Force; Copy-Item target\release\spotify-loops.exe bin\SpotifyLoops.exe
Start-Process bin\SpotifyLoops.exe
```
The first start registers the engine to run with Windows (Settings → "Start with Windows" turns it off).

**After a Spotify update** Spotify drops the extension: run `mcp\setup.ps1` again.

## Optional: let an AI control Spotify (MCP)
`mcp/` also builds a stdio [MCP](https://modelcontextprotocol.io) server (needs the .NET 10 SDK) with these tools:
`now_playing`, `play`, `pause`, `toggle`, `next`, `previous`, `seek`, `volume`, `shuffle`, `repeat`,
`search`, `queue_add`, `queue`, `playlists`, `like`, `open`, `launch`.
```powershell
cd mcp
dotnet publish -c Release -o dist
claude mcp add spotify -- "$PWD\dist\spotify-mcp.exe"
```

## How it works
- The Spicetify extension connects out from Spotify to `ws://127.0.0.1:4774-4778` and runs commands on
  Spotify's own player. Everything stays on your machine.
- Engine API: `127.0.0.1:4790`. Dashboard single-instance lock: `127.0.0.1:4791`.
- Config and log: `%APPDATA%\spotify-loops\` (`config.json`, `engine.log`).

## Notes
- Windows only.
- Not affiliated with or endorsed by Spotify. Spicetify modifies the Spotify client; use it at your own risk.

## License
[MIT](LICENSE)
