//! Everything that differs between Windows, Linux and macOS. Each file below has the same functions.
use std::path::PathBuf;

#[cfg(windows)]
#[path = "windows.rs"]
mod imp;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(unix)]
mod unix;

pub use imp::*;
#[cfg(unix)]
pub use unix::*;

pub struct LocalTime { pub weekday_mon0: usize, pub hour: u16, pub minute: u16, pub second: u16, pub ms: u16, pub date: String }

/// A font file to load. `weight` is for variable fonts (one file, many weights).
#[derive(Clone, PartialEq)]
pub struct Face { pub path: PathBuf, pub index: u32, pub weight: Option<f32> }
#[cfg(not(target_os = "linux"))]
impl Face { pub fn file(path: impl Into<PathBuf>) -> Self { Self { path: path.into(), index: 0, weight: None } } }

/// Fonts for the dashboard, best first. `fallback` is used last, for symbols and other alphabets.
#[derive(Default)]
pub struct Fonts { pub regular: Vec<Face>, pub bold: Vec<Face>, pub black: Vec<Face>, pub fallback: Vec<Face> }
