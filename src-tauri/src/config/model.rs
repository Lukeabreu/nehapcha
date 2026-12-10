use std::{fmt, io, path::PathBuf};

use serde::{Deserialize, Serialize};

pub const MIN_INTERVAL_MS: u64 = 50;
pub const MIN_STREAM_FPS: u32 = 0;
pub const MAX_STREAM_FPS: u32 = 30;
pub const MAX_VOLUME: u32 = 100;
pub const MAX_MONITOR_NAME_CHARS: usize = 256;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    #[default]
    Screen,
    Window,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    #[serde(rename = "pt-BR")]
    PtBr,
    #[serde(rename = "en")]
    En,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureConfig {
    pub interval_ms: u64,
    pub mode: CaptureMode,
    pub window_title: String,
    /// The monitor's device name; `None` means the Windows primary monitor.
    #[serde(default)]
    pub monitor: Option<String>,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            interval_ms: 500,
            mode: CaptureMode::Screen,
            window_title: String::new(),
            monitor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioConfig {
    #[serde(default = "sound_enabled_by_default")]
    pub enabled: bool,
    pub volume: u32,
    pub repeat_seconds: u64,
    pub sound_file: Option<String>,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 100,
            repeat_seconds: 10,
            sound_file: None,
        }
    }
}

fn sound_enabled_by_default() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroConfig {
    pub hotkey: String,
}

impl Default for MacroConfig {
    fn default() -> Self {
        Self {
            hotkey: "F10".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MobileConfig {
    pub stream_fps: u32,
    /// "Allow typing from the phone", kept across restarts.
    #[serde(default)]
    pub interactive: bool,
}

impl Default for MobileConfig {
    fn default() -> Self {
        Self {
            stream_fps: 15,
            interactive: false,
        }
    }
}

/// What the macro and the phone type and click with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputBackendKind {
    #[default]
    #[serde(rename = "sendinput")]
    SendInput,
    #[serde(rename = "viiper")]
    Viiper,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputConfig {
    #[serde(default)]
    pub backend: InputBackendKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationConfig {
    pub push_enabled: bool,
    pub push_server: String,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            push_enabled: false,
            push_server: "https://ntfy.sh".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub capture: CaptureConfig,
    #[serde(default)]
    pub audio: AudioConfig,
    #[serde(default, rename = "macro")]
    pub r#macro: MacroConfig,
    #[serde(default)]
    pub mobile: MobileConfig,
    #[serde(default)]
    pub input: InputConfig,
    #[serde(default)]
    pub notifications: NotificationConfig,
    #[serde(default)]
    pub locale: Locale,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            capture: CaptureConfig::default(),
            audio: AudioConfig::default(),
            r#macro: MacroConfig::default(),
            mobile: MobileConfig::default(),
            input: InputConfig::default(),
            notifications: NotificationConfig::default(),
            locale: Locale::PtBr,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigWarning {
    pub field: String,
    pub message: String,
}

impl ConfigWarning {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(io::Error),
    Parse(toml::de::Error),
    Serialize(toml::ser::Error),
    SourceNotFound(PathBuf),
    SourceNotDirectory(PathBuf),
    DestinationOverlapsSource {
        source: PathBuf,
        destination: PathBuf,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "config I/O error: {err}"),
            Self::Parse(err) => write!(f, "invalid config TOML: {err}"),
            Self::Serialize(err) => write!(f, "failed to serialize config: {err}"),
            Self::SourceNotFound(path) => {
                write!(f, "legacy source does not exist: {}", path.display())
            }
            Self::SourceNotDirectory(path) => {
                write!(f, "legacy source is not a directory: {}", path.display())
            }
            Self::DestinationOverlapsSource {
                source,
                destination,
            } => write!(
                f,
                "legacy destination {} overlaps source {}",
                destination.display(),
                source.display()
            ),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Parse(err) => Some(err),
            Self::Serialize(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for ConfigError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(err: toml::de::Error) -> Self {
        Self::Parse(err)
    }
}

impl From<toml::ser::Error> for ConfigError {
    fn from(err: toml::ser::Error) -> Self {
        Self::Serialize(err)
    }
}

pub fn is_valid_hotkey(hotkey: &str) -> bool {
    let key = hotkey.trim();
    if key.is_empty() || key != hotkey {
        return false;
    }

    let upper = key.to_ascii_uppercase();
    if let Some(number) = upper.strip_prefix('F')
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
    {
        return number.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n));
    }

    if key.len() == 1 && key.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return true;
    }

    if let Some(digit) = upper.strip_prefix("NUMPAD") {
        return matches!(
            digit,
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
        );
    }

    matches!(
        upper.as_str(),
        "SPACE"
            | "ENTER"
            | "RETURN"
            | "TAB"
            | "ESCAPE"
            | "ESC"
            | "BACKSPACE"
            | "DELETE"
            | "INSERT"
            | "HOME"
            | "END"
            | "PAGEUP"
            | "PAGEDOWN"
            | "UP"
            | "DOWN"
            | "LEFT"
            | "RIGHT"
            | "SHIFT"
            | "CTRL"
            | "CONTROL"
            | "ALT"
            | "CAPSLOCK"
            | "NUMLOCK"
            | "SCROLLLOCK"
            | "PAUSE"
            | "PRINTSCREEN"
    )
}

pub fn is_valid_push_server(server: &str) -> bool {
    let rest = server
        .strip_prefix("https://")
        .or_else(|| server.strip_prefix("http://"));
    let Some(authority_and_path) = rest else {
        return false;
    };
    if server.chars().any(char::is_whitespace) {
        return false;
    }
    let authority = authority_and_path
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    !authority.is_empty() && !authority.contains('@')
}
