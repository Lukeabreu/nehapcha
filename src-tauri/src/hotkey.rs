//! The macro hotkey, registered system-wide so it works while the game has focus.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Unsupported,
    InvalidKey(String),
    Register(String),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => {
                formatter.write_str("global hotkeys are only available on Windows")
            }
            Self::InvalidKey(key) => write!(formatter, "'{key}' cannot be used as a hotkey"),
            Self::Register(message) => {
                write!(formatter, "could not register the hotkey: {message}")
            }
        }
    }
}

impl std::error::Error for HotkeyError {}

/// Windows virtual-key code for a hotkey accepted by the config validator.
pub fn virtual_key(hotkey: &str) -> Option<u32> {
    let upper = hotkey.trim().to_ascii_uppercase();
    if let Some(number) = upper.strip_prefix('F')
        && let Ok(number) = number.parse::<u32>()
        && (1..=24).contains(&number)
    {
        return Some(0x70 + number - 1);
    }
    if let Some(digit) = upper.strip_prefix("NUMPAD")
        && let Ok(digit) = digit.parse::<u32>()
        && digit <= 9
    {
        return Some(0x60 + digit);
    }
    if upper.len() == 1 {
        let byte = upper.as_bytes()[0];
        if byte.is_ascii_uppercase() || byte.is_ascii_digit() {
            return Some(u32::from(byte));
        }
    }
    Some(match upper.as_str() {
        "SPACE" => 0x20,
        "ENTER" | "RETURN" => 0x0D,
        "TAB" => 0x09,
        "ESCAPE" | "ESC" => 0x1B,
        "BACKSPACE" => 0x08,
        "DELETE" => 0x2E,
        "INSERT" => 0x2D,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        "UP" => 0x26,
        "DOWN" => 0x28,
        "LEFT" => 0x25,
        "RIGHT" => 0x27,
        "SHIFT" => 0x10,
        "CTRL" | "CONTROL" => 0x11,
        "ALT" => 0x12,
        "CAPSLOCK" => 0x14,
        "NUMLOCK" => 0x90,
        "SCROLLLOCK" => 0x91,
        "PAUSE" => 0x13,
        "PRINTSCREEN" => 0x2C,
        _ => return None,
    })
}

pub use platform::HotkeyListener;

#[cfg(windows)]
mod platform {
    use std::{
        sync::mpsc,
        thread::{self, JoinHandle},
    };

    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
            WindowsAndMessaging::{
                GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
            },
        },
    };

    use super::{HotkeyError, virtual_key};

    const HOTKEY_ID: i32 = 1;

    /// Owns a thread with a message loop; `RegisterHotKey` without a window posts `WM_HOTKEY`
    /// to the thread that registered it.
    pub struct HotkeyListener {
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
    }

    impl HotkeyListener {
        pub fn listen(
            hotkey: &str,
            on_press: impl Fn() + Send + 'static,
        ) -> Result<Self, HotkeyError> {
            let key =
                virtual_key(hotkey).ok_or_else(|| HotkeyError::InvalidKey(hotkey.to_owned()))?;
            let (ready, registered) = mpsc::channel();
            let thread = thread::Builder::new()
                .name("nehapcha-hotkey".to_owned())
                .spawn(move || {
                    let mut message = MSG::default();
                    // Creates the thread's message queue before anyone posts WM_QUIT to it.
                    unsafe {
                        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                    }
                    let thread_id = unsafe { GetCurrentThreadId() };
                    let result = unsafe { RegisterHotKey(None, HOTKEY_ID, MOD_NOREPEAT, key) };
                    let failed = result.is_err();
                    let _ = ready.send(
                        result
                            .map(|()| thread_id)
                            .map_err(|error| HotkeyError::Register(error.message())),
                    );
                    if failed {
                        return;
                    }
                    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
                        if message.message == WM_HOTKEY {
                            on_press();
                        }
                    }
                    unsafe {
                        let _ = UnregisterHotKey(None, HOTKEY_ID);
                    }
                })
                .map_err(|error| HotkeyError::Register(error.to_string()))?;
            match registered.recv() {
                Ok(Ok(thread_id)) => Ok(Self {
                    thread_id,
                    thread: Some(thread),
                }),
                Ok(Err(error)) => {
                    let _ = thread.join();
                    Err(error)
                }
                Err(_) => {
                    let _ = thread.join();
                    Err(HotkeyError::Register(
                        "the hotkey thread stopped".to_owned(),
                    ))
                }
            }
        }
    }

    impl Drop for HotkeyListener {
        fn drop(&mut self) {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{HotkeyError, virtual_key};

    pub struct HotkeyListener;

    impl HotkeyListener {
        pub fn listen(
            hotkey: &str,
            _on_press: impl Fn() + Send + 'static,
        ) -> Result<Self, HotkeyError> {
            virtual_key(hotkey).ok_or_else(|| HotkeyError::InvalidKey(hotkey.to_owned()))?;
            Err(HotkeyError::Unsupported)
        }
    }
}
