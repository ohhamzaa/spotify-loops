# Spotify Loops

**Put a song on repeat for an hour, then move on to the next one, all night.**

Spotify can repeat one song forever, or play a list once. This does the thing in between: each song repeats
for as long as you choose, then the next song takes over. Made for falling asleep to music.

Free, open source ([MIT](LICENSE)), for Windows and Linux, plus an **untested** Mac version. It controls the normal Spotify desktop app: no browser player,
no developer account, no Spicetify.

![Spotify Loops dashboard](docs/screenshot.png)

## Install

You need the Spotify desktop app from [spotify.com](https://www.spotify.com/download/).

### Windows
**[Download SpotifyLoops.exe](../../releases/latest/download/SpotifyLoops.exe)** and double-click it. That's the whole setup.

Windows says it "protected your PC"? The exe isn't code-signed. Click *More info*, then *Run anyway*.

Prefer a command? Paste this into PowerShell:
```powershell
irm https://raw.githubusercontent.com/ohhamzaa/spotify-loops/main/install.ps1 | iex
```

### Linux and Mac
> **The Mac version is untested.** We haven't tried it on a real Mac with Spotify playing, so expect rough edges.
> If you try it, please [tell us how it went](../../issues).

Paste this into a terminal:
```sh
curl -fsSL https://raw.githubusercontent.com/ohhamzaa/spotify-loops/main/install.sh | sh
```
If the sidebar says **Click to finish setup**, click it: your system wants your OK before an app may change Spotify.
- **Linux** asks for your password once.
- **Mac** opens a settings page. Turn on *Spotify Loops* under *App Management*, then click it again.

### On every system
It installs itself, connects to Spotify, and opens. Spotify restarts once, for a few seconds.
From then on it starts when you log in and pops up when you open Spotify.

- **Update:** install again the same way. Your loops are kept.
- **Uninstall:** Settings (the gear) → **Uninstall**. Spotify goes back to normal.
- **Can't be connected:** Spotify from the Microsoft Store or from Snap, because their files are read-only.
  On Linux use the deb, rpm, AUR or Flatpak version.

When Spotify updates, Spotify Loops reconnects by itself. It never restarts Spotify while music is playing:
if it needs to, the sidebar says **Restart Spotify to connect** and you click it when it suits you.

## How to use it

1. **Add songs.** Search on the right and press **+**, or play a song in Spotify and press **Add what's playing**.
2. **Choose how long each one repeats.** It's 60 minutes to start with. Click the time next to a song to change it.
3. **Press the green play button.** You can close the window; the loop keeps going.

Handy extras, further down the same page:

| I want to... | Use |
| --- | --- |
| Stop the music after I fall asleep | **Sleep timer** and **Fade out** |
| Start by itself every night | **Schedule** (the computer has to be on and awake at that time) |
| Keep going until I stop it | **Repeat the list** (on by default) |
| Mix up the order | **Shuffle order** |
| Always start quietly | **Volume** |

You can edit a loop while it plays. Pausing Spotify also pauses the timer, and if Spotify crashes the loop picks up
again by itself. **Stop** ends the loop but leaves the song playing. The computer won't go to sleep while a loop runs.

## If something's wrong

| What you see | What to do |
| --- | --- |
| *Restart Spotify to connect* | Click it. Music stops for a few seconds. |
| *Sign in to Spotify, or restart it* | Spotify is open but not ready. Sign in, or click it to restart Spotify. |
| *Click to finish setup* | Click it and allow the change (see [Install](#linux-and-mac)). |
| *Needs Spotify from spotify.com* or *Snap Spotify can't be connected* | Uninstall that version and get the one from the link. |
| Something else | [Open an issue](../../issues) and attach `engine.log` (Settings → **Open saved loops folder**). It lists the songs you looped. |

## Is it safe?

- Everything stays on your computer. There's no account, tracking or server of ours. It only talks to Spotify, from inside the app you're already signed in to.
- It adds one small script to Spotify's app files and keeps a backup of the original. Turn off Settings → **Connect to Spotify**,
  or uninstall, and Spotify is back to normal.
- All the code is here, and you can build the app yourself (below).
- It isn't made or endorsed by Spotify, and it changes files in Spotify's app, so use it at your own risk.

---

# For developers

| Folder | What it is |
| --- | --- |
| [`dashboard/`](dashboard) | The app (Rust + egui): a small background engine that runs loops, and the window. |
| [`mcp/`](mcp) | Optional, Windows only: lets an AI assistant control Spotify through the same connection (C#). |

## Build it yourself
Needs [Rust](https://rustup.rs) and a C compiler (Windows: MSVC build tools, Mac: Xcode command line tools, Linux: gcc).
```sh
cd dashboard
cargo test
cargo build --release
```
Then run `target/release/spotify-loops`. That installs your build, like the download does. Add `--portable` to run it without installing.

Changes are welcome: open an issue or a pull request. The [source map](dashboard/README.md) says what each file does.

## How it works
- Spotify's UI is a web app shipped as `Apps/xpui.spa` in its folder (a zip). Spotify Loops unpacks it
  to `Apps/xpui/` (Spotify loads the folder when the zip is gone), keeps a copy of the original, and adds one
  `<script>` tag for [`inject.js`](dashboard/src/inject.js). This is the same trick Spicetify uses, minus everything else:
  Spotify's own code isn't changed. See [`patch.rs`](dashboard/src/patch.rs).
- The script finds the app's internal player object through React, then connects out to
  `ws://127.0.0.1:4774-4778` and runs commands on Spotify's own player (play, repeat, volume, search...).
  Everything stays on your machine.
- Engine API: `127.0.0.1:4790`. Dashboard single-instance lock: `127.0.0.1:4791`.
- Already use Spicetify? That's fine: Spotify Loops just adds its script next to it.
- Config and log (`config.json`, `engine.log`): `%APPDATA%\spotify-loops` on Windows, `~/.config/spotify-loops` on Linux,
  `~/Library/Application Support/spotify-loops` on Mac.

## Optional: let an AI control Spotify (MCP, Windows only)
`mcp/` also builds a stdio [MCP](https://modelcontextprotocol.io) server (needs the .NET 10 SDK) with these tools:
`now_playing`, `play`, `pause`, `toggle`, `next`, `previous`, `seek`, `volume`, `shuffle`, `repeat`,
`search`, `queue_add`, `queue`, `playlists`, `like`, `open`, `launch`.
It talks to the same script inside Spotify, so run Spotify Loops once first.
```powershell
cd mcp
dotnet publish -c Release -o dist
claude mcp add spotify -- "$PWD\dist\spotify-mcp.exe"
```

## License
[MIT](LICENSE): use it, change it and share it freely.
