use std::{
    collections::BTreeSet,
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Key {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Num0,
    Num1,
    Num2,
    Num3,
    Num4,
    Num5,
    Num6,
    Num7,
    Num8,
    Num9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    Space,
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    Shift,
    Control,
    Alt,
    LeftShift,
    RightShift,
    LeftControl,
    RightControl,
    LeftAlt,
    RightAlt,
    CapsLock,
    NumLock,
    ScrollLock,
    Pause,
    PrintScreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    Backend(String),
    Unsupported(String),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend(message) => write!(f, "input backend error: {message}"),
            Self::Unsupported(message) => write!(f, "unsupported input: {message}"),
        }
    }
}

impl std::error::Error for InputError {}

pub trait InputBackend: Send + 'static {
    fn key_down(&mut self, key: Key) -> Result<(), InputError>;
    fn key_up(&mut self, key: Key) -> Result<(), InputError>;
    fn mouse_down(&mut self, button: MouseButton) -> Result<(), InputError>;
    fn mouse_up(&mut self, button: MouseButton) -> Result<(), InputError>;
    fn mouse_move(&mut self, x: i32, y: i32, relative: bool) -> Result<(), InputError>;
    fn release_all(&mut self) -> Result<(), InputError>;
    fn health(&mut self) -> Result<(), InputError>;
    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError>;
    /// Gives back what the backend holds outside the process, such as a VIIPER bus; every
    /// later call fails. Dropping the backend does the same.
    fn close(&mut self) {}
}

/// One backend that the macro and the phone both type with.
pub type SharedInput = Arc<Mutex<Box<dyn InputBackend>>>;

/// Lets the macro engine own a handle to a shared backend.
pub struct SharedInputBackend(pub SharedInput);

impl SharedInputBackend {
    fn backend(&self) -> MutexGuard<'_, Box<dyn InputBackend>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl InputBackend for SharedInputBackend {
    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        self.backend().key_down(key)
    }

    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        self.backend().key_up(key)
    }

    fn mouse_down(&mut self, button: MouseButton) -> Result<(), InputError> {
        self.backend().mouse_down(button)
    }

    fn mouse_up(&mut self, button: MouseButton) -> Result<(), InputError> {
        self.backend().mouse_up(button)
    }

    fn mouse_move(&mut self, x: i32, y: i32, relative: bool) -> Result<(), InputError> {
        self.backend().mouse_move(x, y, relative)
    }

    fn release_all(&mut self) -> Result<(), InputError> {
        self.backend().release_all()
    }

    fn health(&mut self) -> Result<(), InputError> {
        self.backend().health()
    }

    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        self.backend().foreground_window_title()
    }
}

/// Stands in where no input works, so nothing can claim to have typed or clicked.
pub struct UnavailableInput {
    reason: String,
}

impl UnavailableInput {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    fn error(&self) -> InputError {
        InputError::Unsupported(self.reason.clone())
    }
}

impl InputBackend for UnavailableInput {
    fn key_down(&mut self, _key: Key) -> Result<(), InputError> {
        Err(self.error())
    }

    fn key_up(&mut self, _key: Key) -> Result<(), InputError> {
        Err(self.error())
    }

    fn mouse_down(&mut self, _button: MouseButton) -> Result<(), InputError> {
        Err(self.error())
    }

    fn mouse_up(&mut self, _button: MouseButton) -> Result<(), InputError> {
        Err(self.error())
    }

    fn mouse_move(&mut self, _x: i32, _y: i32, _relative: bool) -> Result<(), InputError> {
        Err(self.error())
    }

    fn release_all(&mut self) -> Result<(), InputError> {
        Ok(())
    }

    fn health(&mut self) -> Result<(), InputError> {
        Err(self.error())
    }

    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        Ok(None)
    }
}

#[derive(Debug, Default)]
pub struct InputState {
    keys: BTreeSet<Key>,
    mouse_buttons: BTreeSet<MouseButton>,
}

impl InputState {
    pub fn key_down(&mut self, key: Key) -> bool {
        self.keys.insert(key)
    }

    pub fn key_up(&mut self, key: Key) -> bool {
        self.keys.remove(&key)
    }

    pub fn key_pressed(&self, key: Key) -> bool {
        self.keys.contains(&key)
    }

    pub fn complete_key_up(&mut self, key: Key, success: bool) -> bool {
        success && self.keys.remove(&key)
    }

    pub fn mouse_down(&mut self, button: MouseButton) -> bool {
        self.mouse_buttons.insert(button)
    }

    pub fn mouse_up(&mut self, button: MouseButton) -> bool {
        self.mouse_buttons.remove(&button)
    }

    pub fn mouse_pressed(&self, button: MouseButton) -> bool {
        self.mouse_buttons.contains(&button)
    }

    pub fn complete_mouse_up(&mut self, button: MouseButton, success: bool) -> bool {
        success && self.mouse_buttons.remove(&button)
    }

    pub fn is_neutral(&self) -> bool {
        self.keys.is_empty() && self.mouse_buttons.is_empty()
    }

    pub fn release_all(&mut self) -> Vec<String> {
        let mut released: Vec<String> = self
            .keys
            .iter()
            .map(|key| format!("key_up:{key:?}"))
            .collect();
        released.extend(
            self.mouse_buttons
                .iter()
                .map(|button| format!("mouse_up:{button:?}")),
        );
        self.keys.clear();
        self.mouse_buttons.clear();
        released
    }
}
