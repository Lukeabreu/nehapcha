use std::{collections::BTreeSet, net::SocketAddr};

use viiper_client::{
    DeviceCreateRequest, DeviceStream, ViiperClient,
    devices::{
        keyboard::{self, KeyboardInput},
        mouse::{self, MouseInput},
    },
};

use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

use super::{
    model::{InputBackend, InputError, Key, MouseButton},
    send_input::foreground_window_title,
};

pub struct ViiperBackend {
    client: ViiperClient,
    bus_id: u32,
    keyboard_id: String,
    mouse_id: String,
    streams: Option<(DeviceStream, DeviceStream)>,
    keys: BTreeSet<Key>,
    buttons: BTreeSet<MouseButton>,
}

impl ViiperBackend {
    pub fn connect(addr: SocketAddr) -> Result<Self, InputError> {
        Self::connect_with_password(addr, None)
    }

    /// Creates a bus of its own with a keyboard and a mouse; `close` or dropping removes it.
    pub fn connect_with_password(
        addr: SocketAddr,
        password: Option<String>,
    ) -> Result<Self, InputError> {
        let client = match password {
            Some(password) => ViiperClient::new_with_password(addr, password),
            None => ViiperClient::new(addr),
        };
        let bus_id = client.bus_create(None).map_err(viiper_error)?.bus_id;
        let remove_bus = |error: viiper_client::ViiperError| {
            let _ = client.bus_remove(Some(bus_id));
            viiper_error(error)
        };
        let keyboard = client
            .bus_device_add(bus_id, &device_request("keyboard"))
            .map_err(remove_bus)?;
        let mouse = client
            .bus_device_add(bus_id, &device_request("mouse"))
            .map_err(remove_bus)?;
        let keyboard_stream = client
            .connect_device(bus_id, &keyboard.dev_id)
            .map_err(remove_bus)?;
        let mouse_stream = client
            .connect_device(bus_id, &mouse.dev_id)
            .map_err(remove_bus)?;
        Ok(Self {
            client,
            bus_id,
            keyboard_id: keyboard.dev_id,
            mouse_id: mouse.dev_id,
            streams: Some((keyboard_stream, mouse_stream)),
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
        })
    }

    fn streams(&mut self) -> Result<&mut (DeviceStream, DeviceStream), InputError> {
        self.streams
            .as_mut()
            .ok_or_else(|| InputError::Backend("the VIIPER devices were closed".to_owned()))
    }

    fn send_keyboard(&mut self) -> Result<(), InputError> {
        let mut modifiers = 0_u8;
        let mut keys = Vec::new();
        for key in &self.keys {
            let (modifier, usage) = hid_key(*key);
            if modifier == 0 {
                keys.push(usage);
            } else {
                modifiers |= modifier;
            }
        }
        let report = KeyboardInput {
            modifiers,
            count: keys.len() as u8,
            keys,
        };
        self.streams()?.0.send(&report).map_err(viiper_error)
    }

    fn send_mouse(&mut self, dx: i16, dy: i16) -> Result<(), InputError> {
        let report = MouseInput {
            buttons: self
                .buttons
                .iter()
                .map(|button| mouse_button(*button))
                .fold(0, |buttons, button| buttons | button),
            dx,
            dy,
            wheel: 0,
            pan: 0,
        };
        self.streams()?.1.send(&report).map_err(viiper_error)
    }
}

impl InputBackend for ViiperBackend {
    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        if self.keys.insert(key) {
            self.send_keyboard()?;
        }
        Ok(())
    }

    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        if self.keys.remove(&key) {
            self.send_keyboard()?;
        }
        Ok(())
    }

    fn mouse_down(&mut self, button: MouseButton) -> Result<(), InputError> {
        if self.buttons.insert(button) {
            self.send_mouse(0, 0)?;
        }
        Ok(())
    }

    fn mouse_up(&mut self, button: MouseButton) -> Result<(), InputError> {
        if self.buttons.remove(&button) {
            self.send_mouse(0, 0)?;
        }
        Ok(())
    }

    fn mouse_move(&mut self, x: i32, y: i32, relative: bool) -> Result<(), InputError> {
        self.streams()?;
        if !relative {
            // A VIIPER mouse only moves by deltas, so the cursor is placed the way the old app did.
            return unsafe { SetCursorPos(x, y) }
                .map_err(|error| InputError::Backend(error.to_string()));
        }
        let mut remaining_x = i64::from(x);
        let mut remaining_y = i64::from(y);
        while remaining_x != 0 || remaining_y != 0 {
            let dx = remaining_x.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
            let dy = remaining_y.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
            self.send_mouse(dx, dy)?;
            remaining_x -= i64::from(dx);
            remaining_y -= i64::from(dy);
        }
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), InputError> {
        let Some((keyboard_stream, mouse_stream)) = self.streams.as_mut() else {
            return Ok(());
        };
        let mut first_error = None;
        let keyboard_report = KeyboardInput::default();
        if let Err(error) = keyboard_stream.send(&keyboard_report) {
            first_error = Some(viiper_error(error));
        } else {
            self.keys.clear();
        }
        let mouse_report = MouseInput::default();
        if let Err(error) = mouse_stream.send(&mouse_report) {
            if first_error.is_none() {
                first_error = Some(viiper_error(error));
            }
        } else {
            self.buttons.clear();
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn health(&mut self) -> Result<(), InputError> {
        self.streams()?;
        self.client.ping().map_err(viiper_error)?;
        Ok(())
    }

    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        foreground_window_title()
    }

    fn close(&mut self) {
        if self.streams.is_none() {
            return;
        }
        let _ = self.release_all();
        self.streams = None;
        let _ = self
            .client
            .bus_device_remove(self.bus_id, Some(&self.keyboard_id));
        let _ = self
            .client
            .bus_device_remove(self.bus_id, Some(&self.mouse_id));
        let _ = self.client.bus_remove(Some(self.bus_id));
    }
}

impl Drop for ViiperBackend {
    fn drop(&mut self) {
        self.close();
    }
}

fn device_request(device_type: &str) -> DeviceCreateRequest {
    DeviceCreateRequest {
        r#type: Some(device_type.to_owned()),
        id_vendor: None,
        id_product: None,
        device_specific: None,
    }
}

fn viiper_error(error: viiper_client::ViiperError) -> InputError {
    InputError::Backend(error.to_string())
}

fn mouse_button(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => mouse::BTN_LEFT,
        MouseButton::Right => mouse::BTN_RIGHT,
        MouseButton::Middle => mouse::BTN_MIDDLE,
        MouseButton::X1 => mouse::BTN_BACK,
        MouseButton::X2 => mouse::BTN_FORWARD,
    }
}

fn hid_key(key: Key) -> (u8, u8) {
    match key {
        Key::A => (0, keyboard::KEY_A),
        Key::B => (0, keyboard::KEY_B),
        Key::C => (0, keyboard::KEY_C),
        Key::D => (0, keyboard::KEY_D),
        Key::E => (0, keyboard::KEY_E),
        Key::F => (0, keyboard::KEY_F),
        Key::G => (0, keyboard::KEY_G),
        Key::H => (0, keyboard::KEY_H),
        Key::I => (0, keyboard::KEY_I),
        Key::J => (0, keyboard::KEY_J),
        Key::K => (0, keyboard::KEY_K),
        Key::L => (0, keyboard::KEY_L),
        Key::M => (0, keyboard::KEY_M),
        Key::N => (0, keyboard::KEY_N),
        Key::O => (0, keyboard::KEY_O),
        Key::P => (0, keyboard::KEY_P),
        Key::Q => (0, keyboard::KEY_Q),
        Key::R => (0, keyboard::KEY_R),
        Key::S => (0, keyboard::KEY_S),
        Key::T => (0, keyboard::KEY_T),
        Key::U => (0, keyboard::KEY_U),
        Key::V => (0, keyboard::KEY_V),
        Key::W => (0, keyboard::KEY_W),
        Key::X => (0, keyboard::KEY_X),
        Key::Y => (0, keyboard::KEY_Y),
        Key::Z => (0, keyboard::KEY_Z),
        Key::Num0 => (0, keyboard::KEY0),
        Key::Num1 => (0, keyboard::KEY1),
        Key::Num2 => (0, keyboard::KEY2),
        Key::Num3 => (0, keyboard::KEY3),
        Key::Num4 => (0, keyboard::KEY4),
        Key::Num5 => (0, keyboard::KEY5),
        Key::Num6 => (0, keyboard::KEY6),
        Key::Num7 => (0, keyboard::KEY7),
        Key::Num8 => (0, keyboard::KEY8),
        Key::Num9 => (0, keyboard::KEY9),
        Key::F1 => (0, keyboard::KEY_F1),
        Key::F2 => (0, keyboard::KEY_F2),
        Key::F3 => (0, keyboard::KEY_F3),
        Key::F4 => (0, keyboard::KEY_F4),
        Key::F5 => (0, keyboard::KEY_F5),
        Key::F6 => (0, keyboard::KEY_F6),
        Key::F7 => (0, keyboard::KEY_F7),
        Key::F8 => (0, keyboard::KEY_F8),
        Key::F9 => (0, keyboard::KEY_F9),
        Key::F10 => (0, keyboard::KEY_F10),
        Key::F11 => (0, keyboard::KEY_F11),
        Key::F12 => (0, keyboard::KEY_F12),
        Key::F13 => (0, keyboard::KEY_F13),
        Key::F14 => (0, keyboard::KEY_F14),
        Key::F15 => (0, keyboard::KEY_F15),
        Key::F16 => (0, keyboard::KEY_F16),
        Key::F17 => (0, keyboard::KEY_F17),
        Key::F18 => (0, keyboard::KEY_F18),
        Key::F19 => (0, keyboard::KEY_F19),
        Key::F20 => (0, keyboard::KEY_F20),
        Key::F21 => (0, keyboard::KEY_F21),
        Key::F22 => (0, keyboard::KEY_F22),
        Key::F23 => (0, keyboard::KEY_F23),
        Key::F24 => (0, keyboard::KEY_F24),
        Key::Numpad0 => (0, keyboard::KEY_KP0),
        Key::Numpad1 => (0, keyboard::KEY_KP1),
        Key::Numpad2 => (0, keyboard::KEY_KP2),
        Key::Numpad3 => (0, keyboard::KEY_KP3),
        Key::Numpad4 => (0, keyboard::KEY_KP4),
        Key::Numpad5 => (0, keyboard::KEY_KP5),
        Key::Numpad6 => (0, keyboard::KEY_KP6),
        Key::Numpad7 => (0, keyboard::KEY_KP7),
        Key::Numpad8 => (0, keyboard::KEY_KP8),
        Key::Numpad9 => (0, keyboard::KEY_KP9),
        Key::Space => (0, keyboard::KEY_SPACE),
        Key::Enter => (0, keyboard::KEY_ENTER),
        Key::Tab => (0, keyboard::KEY_TAB),
        Key::Escape => (0, keyboard::KEY_ESCAPE),
        Key::Backspace => (0, keyboard::KEY_BACKSPACE),
        Key::Delete => (0, keyboard::KEY_DELETE),
        Key::Insert => (0, keyboard::KEY_INSERT),
        Key::Home => (0, keyboard::KEY_HOME),
        Key::End => (0, keyboard::KEY_END),
        Key::PageUp => (0, keyboard::KEY_PAGE_UP),
        Key::PageDown => (0, keyboard::KEY_PAGE_DOWN),
        Key::Up => (0, keyboard::KEY_UP),
        Key::Down => (0, keyboard::KEY_DOWN),
        Key::Left => (0, keyboard::KEY_LEFT),
        Key::Right => (0, keyboard::KEY_RIGHT),
        Key::Shift | Key::LeftShift => (keyboard::MOD_LEFT_SHIFT, 0),
        Key::RightShift => (keyboard::MOD_RIGHT_SHIFT, 0),
        Key::Control | Key::LeftControl => (keyboard::MOD_LEFT_CTRL, 0),
        Key::RightControl => (keyboard::MOD_RIGHT_CTRL, 0),
        Key::Alt | Key::LeftAlt => (keyboard::MOD_LEFT_ALT, 0),
        Key::RightAlt => (keyboard::MOD_RIGHT_ALT, 0),
        Key::CapsLock => (0, keyboard::KEY_CAPS_LOCK),
        Key::NumLock => (0, keyboard::KEY_NUM_LOCK),
        Key::ScrollLock => (0, keyboard::KEY_SCROLL_LOCK),
        Key::Pause => (0, keyboard::KEY_PAUSE),
        Key::PrintScreen => (0, keyboard::KEY_PRINT_SCREEN),
    }
}
