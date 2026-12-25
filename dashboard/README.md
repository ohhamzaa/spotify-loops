# Dashboard + engine

One program, two modes:
- `SpotifyLoops --daemon`: background engine. Runs loops and schedules, starts at login,
  and opens the dashboard when Spotify opens.
- `SpotifyLoops`: the dashboard. Closing it doesn't stop a running loop.

Source map: `engine.rs` (loop runner, schedules, HTTP API), `plan.rs` (what plays next, tested), `os/` (everything that differs between Windows, Linux and Mac), `install.rs` (self-install, upgrade, uninstall), `bridge.rs` (WebSocket to the script inside
Spotify), `patch.rs` (puts that script into Spotify), `inject.js` (the script itself), `ui.rs` (dashboard), `icons.rs` (vector icons), `bidi.rs` (right-to-left text).

`SpotifyLoops --tour <folder>` drives the dashboard through every screen off-screen with demo data and
saves a screenshot of each. It changes nothing and sends nothing to Spotify; useful for checking the UI.

Tests: `cargo test` for the logic. `python tests/e2e.py` runs real loops on your own Spotify, quietly, and puts everything back.
`tests/unix.sh` goes through install, loops and uninstall on a Linux or Mac test machine, with a stand-in for a signed-in
Spotify ([`fake_player.py`](tests/fake_player.py)). GitHub runs these on every push.

Build and install steps are in the [main README](../README.md).
