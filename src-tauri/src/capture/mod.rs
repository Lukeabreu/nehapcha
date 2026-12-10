use std::fmt;

use serde::Serialize;

#[cfg(windows)]
pub mod windows;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub gray: Vec<u8>,
    pub captured_at_ms: u64,
    /// Screen position of the frame's top-left pixel, so taps and clicks land on the screen.
    pub origin_x: i32,
    pub origin_y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    Unavailable(&'static str),
    Failed(String),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) => write!(f, "capture unavailable: {message}"),
            Self::Failed(message) => write!(f, "capture failed: {message}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// A monitor as the settings list it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    /// The device name that is saved in the config.
    pub name: String,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

pub trait CaptureSource {
    fn grab(&mut self) -> Result<Frame, CaptureError>;
    fn reset(&mut self) -> Result<(), CaptureError>;
    /// True while the configured monitor is gone and the primary one is captured instead.
    fn monitor_fallback(&self) -> bool {
        false
    }
}

#[cfg(windows)]
pub use windows::list_monitors;

#[cfg(not(windows))]
pub fn list_monitors() -> Result<Vec<MonitorInfo>, CaptureError> {
    Err(CaptureError::Unavailable(
        "screen capture is only available on Windows",
    ))
}
