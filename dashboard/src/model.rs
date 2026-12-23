//! Saved data: loop sets + settings. Shared by the engine (runs it) and the UI (edits it).
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Item {
    pub uri: String,
    pub name: String,
    pub artist: String,
    /// None = use the loop's default minutes.
    pub minutes: Option<f64>,
    /// Song length, used to show how many times it repeats.
    pub duration_ms: Option<u64>,
    /// Album cover URL (small), for the lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub art: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Schedule {
    pub enabled: bool,
    /// "HH:MM", 24h local time.
    pub time: String,
    /// Monday..Sunday
    pub days: [bool; 7],
}
impl Default for Schedule {
    fn default() -> Self { Self { enabled: false, time: "23:00".into(), days: [true; 7] } }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct LoopSet {
    pub id: u64,
    pub name: String,
    pub items: Vec<Item>,
    pub default_minutes: f64,
    /// Start over after the last song.
    pub repeat_list: bool,
    /// Random song order each pass.
    pub shuffle_order: bool,
    /// When the list ends (and repeat_list is off): "pause" or "continue" (let Spotify keep playing).
    pub end_action: String,
    /// Set Spotify's volume when the loop starts.
    pub volume: Option<u8>,
    /// Sleep timer: stop the whole loop after this many hours.
    pub stop_after_hours: Option<f64>,
    /// Fade the volume out over ~20s before stopping.
    pub fade_out: bool,
    pub schedule: Schedule,
}
impl Default for LoopSet {
    fn default() -> Self {
        Self {
            id: 0, name: "New loop".into(), items: vec![], default_minutes: 60.0, repeat_list: true,
            shuffle_order: false, end_action: "pause".into(), volume: None, stop_after_hours: None,
            fade_out: true, schedule: Schedule::default(),
        }
    }
}
impl LoopSet {
    pub fn minutes_of(&self, it: &Item) -> f64 { it.minutes.unwrap_or(self.default_minutes).max(0.05) }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Pop the dashboard open when Spotify starts.
    pub open_with_spotify: bool,
    /// Run the background engine at Windows login.
    pub start_with_windows: bool,
    pub accent: [u8; 3],
    /// Keep the bridge script installed in Spotify (re-added after Spotify updates).
    pub spotify_bridge: bool,
}
impl Default for Settings {
    fn default() -> Self { Self { open_with_spotify: true, start_with_windows: true, accent: [30, 215, 96], spotify_bridge: true } }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Config {
    pub sets: Vec<LoopSet>,
    pub settings: Settings,
}

impl Config {
    pub fn next_id(&self) -> u64 { self.sets.iter().map(|s| s.id).max().unwrap_or(0) + 1 }
}
