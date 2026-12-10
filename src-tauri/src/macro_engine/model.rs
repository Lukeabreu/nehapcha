use serde::{Deserialize, Serialize};

use crate::input::model::{Key, MouseButton};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MacroAction {
    Key { key: Key, pressed: bool },
    MouseButton { button: MouseButton, pressed: bool },
    MouseMove { x: i32, y: i32, relative: bool },
    Delay { duration_ms: u64 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode {
    #[default]
    Once,
    Loop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroDefinition {
    pub hotkey: String,
    pub actions: Vec<MacroAction>,
    pub repeat: RepeatMode,
    pub target_window: Option<String>,
}

impl Default for MacroDefinition {
    fn default() -> Self {
        Self {
            hotkey: "F10".to_owned(),
            actions: Vec::new(),
            repeat: RepeatMode::Once,
            target_window: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacroState {
    #[default]
    Stopped,
    Running,
    PausePending,
    Paused,
    Faulted,
}
