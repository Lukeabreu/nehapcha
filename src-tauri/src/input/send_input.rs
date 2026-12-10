use std::{collections::BTreeSet, mem::size_of};

use windows::Win32::UI::{
    Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
        MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP,
        MOUSEINPUT, SendInput, VIRTUAL_KEY,
    },
    WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, GetWindowTextW, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    },
};

use super::model::{InputBackend, InputError, Key, MouseButton};

#[derive(Default)]
pub struct SendInputBackend {
    keys: BTreeSet<Key>,
    buttons: BTreeSet<MouseButton>,
}

impl SendInputBackend {
    pub fn new() -> Self {
        Self::default()
    }

    fn send(inputs: &[INPUT]) -> Result<(), InputError> {
        if inputs.is_empty() {
            return Ok(());
        }
        let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(InputError::Backend(format!(
                "SendInput delivered {sent} of {} events: {}",
                inputs.len(),
                std::io::Error::last_os_error()
            )))
        }
    }

    fn keyboard_input(key: Key, pressed: bool) -> INPUT {
        let mut flags = if pressed {
            Default::default()
        } else {
            KEYEVENTF_KEYUP
        };
        if is_extended_key(key) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(virtual_key(key)),
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }

    fn mouse_input(button: MouseButton, pressed: bool) -> INPUT {
        let flags = match (button, pressed) {
            (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
            (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
            (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
            (MouseButton::X1 | MouseButton::X2, true) => MOUSEEVENTF_XDOWN,
            (MouseButton::X1 | MouseButton::X2, false) => MOUSEEVENTF_XUP,
        };
        let mouse_data = match button {
            MouseButton::X1 => 1,
            MouseButton::X2 => 2,
            _ => 0,
        };
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: mouse_data,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }
}

impl InputBackend for SendInputBackend {
    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        if self.keys.insert(key) {
            Self::send(&[Self::keyboard_input(key, true)])?;
        }
        Ok(())
    }

    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        if self.keys.contains(&key) {
            Self::send(&[Self::keyboard_input(key, false)])?;
            self.keys.remove(&key);
        }
        Ok(())
    }

    fn mouse_down(&mut self, button: MouseButton) -> Result<(), InputError> {
        if self.buttons.insert(button) {
            Self::send(&[Self::mouse_input(button, true)])?;
        }
        Ok(())
    }

    fn mouse_up(&mut self, button: MouseButton) -> Result<(), InputError> {
        if self.buttons.contains(&button) {
            Self::send(&[Self::mouse_input(button, false)])?;
            self.buttons.remove(&button);
        }
        Ok(())
    }

    fn mouse_move(&mut self, x: i32, y: i32, relative: bool) -> Result<(), InputError> {
        let (dx, dy, flags) = if relative {
            (x, y, MOUSEEVENTF_MOVE)
        } else {
            let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
            let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
            let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
            let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
            if width <= 1 || height <= 1 {
                return Err(InputError::Backend(
                    "virtual screen dimensions are unavailable".to_owned(),
                ));
            }
            let normalized_x = ((i64::from(x) - i64::from(left)) * 65_535 / (i64::from(width) - 1))
                .clamp(0, 65_535) as i32;
            let normalized_y = ((i64::from(y) - i64::from(top)) * 65_535 / (i64::from(height) - 1))
                .clamp(0, 65_535) as i32;
            (
                normalized_x,
                normalized_y,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            )
        };
        Self::send(&[INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }])
    }

    fn release_all(&mut self) -> Result<(), InputError> {
        let mut inputs: Vec<INPUT> = self
            .keys
            .iter()
            .map(|key| Self::keyboard_input(*key, false))
            .collect();
        inputs.extend(
            self.buttons
                .iter()
                .map(|button| Self::mouse_input(*button, false)),
        );
        Self::send(&inputs)?;
        self.keys.clear();
        self.buttons.clear();
        Ok(())
    }

    fn health(&mut self) -> Result<(), InputError> {
        Ok(())
    }

    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        foreground_window_title()
    }
}

impl Drop for SendInputBackend {
    fn drop(&mut self) {
        let _ = self.release_all();
    }
}

pub(crate) fn foreground_window_title() -> Result<Option<String>, InputError> {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return Ok(None);
        }
        let mut title = [0_u16; 512];
        let length = GetWindowTextW(window, &mut title);
        if length == 0 {
            return Ok(Some(String::new()));
        }
        Ok(Some(String::from_utf16_lossy(&title[..length as usize])))
    }
}

fn is_extended_key(key: Key) -> bool {
    matches!(
        key,
        Key::Delete
            | Key::Insert
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::RightControl
            | Key::RightAlt
            | Key::NumLock
            | Key::PrintScreen
    )
}

fn virtual_key(key: Key) -> u16 {
    match key {
        Key::A => 0x41,
        Key::B => 0x42,
        Key::C => 0x43,
        Key::D => 0x44,
        Key::E => 0x45,
        Key::F => 0x46,
        Key::G => 0x47,
        Key::H => 0x48,
        Key::I => 0x49,
        Key::J => 0x4a,
        Key::K => 0x4b,
        Key::L => 0x4c,
        Key::M => 0x4d,
        Key::N => 0x4e,
        Key::O => 0x4f,
        Key::P => 0x50,
        Key::Q => 0x51,
        Key::R => 0x52,
        Key::S => 0x53,
        Key::T => 0x54,
        Key::U => 0x55,
        Key::V => 0x56,
        Key::W => 0x57,
        Key::X => 0x58,
        Key::Y => 0x59,
        Key::Z => 0x5a,
        Key::Num0 => 0x30,
        Key::Num1 => 0x31,
        Key::Num2 => 0x32,
        Key::Num3 => 0x33,
        Key::Num4 => 0x34,
        Key::Num5 => 0x35,
        Key::Num6 => 0x36,
        Key::Num7 => 0x37,
        Key::Num8 => 0x38,
        Key::Num9 => 0x39,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7a,
        Key::F12 => 0x7b,
        Key::F13 => 0x7c,
        Key::F14 => 0x7d,
        Key::F15 => 0x7e,
        Key::F16 => 0x7f,
        Key::F17 => 0x80,
        Key::F18 => 0x81,
        Key::F19 => 0x82,
        Key::F20 => 0x83,
        Key::F21 => 0x84,
        Key::F22 => 0x85,
        Key::F23 => 0x86,
        Key::F24 => 0x87,
        Key::Numpad0 => 0x60,
        Key::Numpad1 => 0x61,
        Key::Numpad2 => 0x62,
        Key::Numpad3 => 0x63,
        Key::Numpad4 => 0x64,
        Key::Numpad5 => 0x65,
        Key::Numpad6 => 0x66,
        Key::Numpad7 => 0x67,
        Key::Numpad8 => 0x68,
        Key::Numpad9 => 0x69,
        Key::Space => 0x20,
        Key::Enter => 0x0d,
        Key::Tab => 0x09,
        Key::Escape => 0x1b,
        Key::Backspace => 0x08,
        Key::Delete => 0x2e,
        Key::Insert => 0x2d,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::Up => 0x26,
        Key::Down => 0x28,
        Key::Left => 0x25,
        Key::Right => 0x27,
        Key::Shift => 0x10,
        Key::Control => 0x11,
        Key::Alt => 0x12,
        Key::LeftShift => 0xa0,
        Key::RightShift => 0xa1,
        Key::LeftControl => 0xa2,
        Key::RightControl => 0xa3,
        Key::LeftAlt => 0xa4,
        Key::RightAlt => 0xa5,
        Key::CapsLock => 0x14,
        Key::NumLock => 0x90,
        Key::ScrollLock => 0x91,
        Key::Pause => 0x13,
        Key::PrintScreen => 0x2c,
    }
}
