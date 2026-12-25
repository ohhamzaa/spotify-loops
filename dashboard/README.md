# Dashboard + engine

One exe, two modes:
- `SpotifyLoops.exe --daemon`: background engine. Runs loops and schedules, starts with Windows,
  and opens the dashboard when Spotify opens.
- `SpotifyLoops.exe`: the dashboard. Closing it doesn't stop a running loop.

Source map: `engine.rs` (loop runner, schedules, HTTP API), `plan.rs` (what plays next, tested), `install.rs` (self-install, upgrade, uninstall), `bridge.rs` (WebSocket to the script inside
Spotify), `patch.rs` (puts that script into Spotify), `inject.js` (the script itself), `ui.rs` (dashboard), `icons.rs` (vector icons), `bidi.rs` (right-to-left text).

`SpotifyLoops.exe --tour <folder>` drives the dashboard through every screen off-screen with demo data and
saves a screenshot of each. It changes nothing and sends nothing to Spotify; useful for checking the UI.

Build and install steps are in the [main README](../README.md).
