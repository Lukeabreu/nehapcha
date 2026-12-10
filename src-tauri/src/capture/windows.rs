use std::{
    mem::{size_of, zeroed},
    sync::Once,
    time::{SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetWindowDC, HGDIOBJ, ReleaseDC,
            SelectObject,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::{
                EnumWindows, GetWindowRect, GetWindowTextW, IsIconic, IsWindowVisible,
                PW_RENDERFULLCONTENT,
            },
        },
    },
    core::{BOOL, Error},
};
use xcap::Monitor;

use super::{CaptureError, CaptureSource, Frame, MonitorInfo};

static DPI_AWARENESS: Once = Once::new();

enum WindowsSource {
    /// A monitor's device name, or the primary monitor.
    Monitor(Option<String>),
    Window(String),
}

pub struct WindowsCapture {
    source: WindowsSource,
    window: Option<HWND>,
    monitor_fallback: bool,
}

/// Every monitor, primary first.
pub fn list_monitors() -> Result<Vec<MonitorInfo>, CaptureError> {
    let monitors = Monitor::all().map_err(|error| CaptureError::Failed(error.to_string()))?;
    let mut listed: Vec<MonitorInfo> = monitors
        .iter()
        .filter_map(|monitor| {
            let name = monitor.name().ok()?;
            Some(MonitorInfo {
                label: monitor
                    .friendly_name()
                    .ok()
                    .filter(|label| !label.trim().is_empty())
                    .unwrap_or_else(|| name.clone()),
                name,
                width: monitor.width().ok()?,
                height: monitor.height().ok()?,
                primary: monitor.is_primary().unwrap_or(false),
            })
        })
        .collect();
    listed.sort_by_key(|monitor| !monitor.primary);
    Ok(listed)
}

/// The monitor named `name`, or the primary one when it is not connected; the flag says the
/// primary stands in for a monitor that is gone.
fn choose_monitor(name: Option<&str>) -> Result<(Monitor, bool), CaptureError> {
    let monitors = Monitor::all().map_err(|error| CaptureError::Failed(error.to_string()))?;
    if let Some(name) = name
        && let Some(found) = monitors
            .iter()
            .find(|monitor| monitor.name().is_ok_and(|candidate| candidate == name))
    {
        return Ok((found.clone(), false));
    }
    let primary = monitors
        .iter()
        .find(|monitor| monitor.is_primary().unwrap_or(false))
        .or_else(|| monitors.first())
        .ok_or(CaptureError::Unavailable("monitor not found"))?;
    Ok((primary.clone(), name.is_some()))
}

impl WindowsCapture {
    pub fn monitor(name: Option<String>) -> Self {
        Self {
            source: WindowsSource::Monitor(name),
            window: None,
            monitor_fallback: false,
        }
    }

    pub fn window(title: impl Into<String>) -> Self {
        Self {
            source: WindowsSource::Window(title.into()),
            window: None,
            monitor_fallback: false,
        }
    }

    fn initialize_dpi() {
        DPI_AWARENESS.call_once(|| unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        });
    }

    /// The first visible top-level window whose title contains `title`, case ignored: the same
    /// rule the macro and the phone use for the target window.
    fn find_window(title: &str) -> Result<HWND, CaptureError> {
        struct Search {
            needle: String,
            found: Option<HWND>,
        }

        unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
            let search = unsafe { &mut *(data.0 as *mut Search) };
            if !unsafe { IsWindowVisible(window) }.as_bool() {
                return BOOL(1);
            }
            let mut text = [0_u16; 512];
            let length = unsafe { GetWindowTextW(window, &mut text) };
            if length <= 0 {
                return BOOL(1);
            }
            let title = String::from_utf16_lossy(&text[..length as usize]).to_lowercase();
            if title.contains(&search.needle) {
                search.found = Some(window);
                return BOOL(0);
            }
            BOOL(1)
        }

        let mut search = Search {
            needle: title.to_lowercase(),
            found: None,
        };
        let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize)) };
        search
            .found
            .ok_or(CaptureError::Unavailable("window not found"))
    }

    fn capture_monitor(monitor: &Monitor) -> Result<Frame, CaptureError> {
        let image = monitor
            .capture_image()
            .map_err(|error| CaptureError::Failed(error.to_string()))?;
        let origin_x = monitor
            .x()
            .map_err(|error| CaptureError::Failed(error.to_string()))?;
        let origin_y = monitor
            .y()
            .map_err(|error| CaptureError::Failed(error.to_string()))?;
        let gray = image
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[red, green, blue, _]| luma(red, green, blue))
            .collect();
        Ok(Frame {
            width: image.width(),
            height: image.height(),
            gray,
            captured_at_ms: now_ms(),
            origin_x,
            origin_y,
        })
    }

    fn capture_window(window: HWND) -> Result<Frame, CaptureError> {
        unsafe {
            if IsIconic(window).as_bool() {
                return Err(CaptureError::Unavailable("window minimized"));
            }
            let mut rect = RECT::default();
            GetWindowRect(window, &mut rect)
                .map_err(|error| CaptureError::Failed(error.to_string()))?;
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if width <= 0 || height <= 0 {
                return Err(CaptureError::Unavailable("window has no visible area"));
            }
            let window_dc = GetWindowDC(Some(window));
            if window_dc.is_invalid() {
                return Err(CaptureError::Failed(Error::from_win32().to_string()));
            }
            let memory_dc = CreateCompatibleDC(Some(window_dc));
            if memory_dc.is_invalid() {
                ReleaseDC(Some(window), window_dc);
                return Err(CaptureError::Failed(Error::from_win32().to_string()));
            }
            let bitmap = CreateCompatibleBitmap(window_dc, width, height);
            if bitmap.is_invalid() {
                let _ = DeleteDC(memory_dc);
                ReleaseDC(Some(window), window_dc);
                return Err(CaptureError::Failed(Error::from_win32().to_string()));
            }
            let previous = SelectObject(memory_dc, HGDIOBJ(bitmap.0));
            let result = (|| {
                if !PrintWindow(window, memory_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT))
                    .as_bool()
                {
                    return Err(CaptureError::Failed(Error::from_win32().to_string()));
                }
                let length = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|pixels| pixels.checked_mul(4))
                    .ok_or(CaptureError::Unavailable("window dimensions overflow"))?;
                let mut bgra = vec![0_u8; length];
                let mut info: BITMAPINFO = zeroed();
                info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
                info.bmiHeader.biWidth = width;
                info.bmiHeader.biHeight = -height;
                info.bmiHeader.biPlanes = 1;
                info.bmiHeader.biBitCount = 32;
                info.bmiHeader.biCompression = BI_RGB.0;
                let rows = GetDIBits(
                    memory_dc,
                    bitmap,
                    0,
                    height as u32,
                    Some(bgra.as_mut_ptr().cast()),
                    &mut info,
                    DIB_RGB_COLORS,
                );
                if rows != height {
                    return Err(CaptureError::Failed(Error::from_win32().to_string()));
                }
                let gray = bgra
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&[blue, green, red, _]| luma(red, green, blue))
                    .collect();
                Ok(Frame {
                    width: width as u32,
                    height: height as u32,
                    gray,
                    captured_at_ms: now_ms(),
                    origin_x: rect.left,
                    origin_y: rect.top,
                })
            })();
            SelectObject(memory_dc, previous);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory_dc);
            ReleaseDC(Some(window), window_dc);
            result
        }
    }
}

impl CaptureSource for WindowsCapture {
    fn grab(&mut self) -> Result<Frame, CaptureError> {
        Self::initialize_dpi();
        match &self.source {
            WindowsSource::Monitor(name) => {
                let (monitor, fallback) = choose_monitor(name.as_deref())?;
                self.monitor_fallback = fallback;
                Self::capture_monitor(&monitor)
            }
            WindowsSource::Window(title) => {
                let window = match self.window {
                    Some(window) => window,
                    None => {
                        let window = Self::find_window(title)?;
                        self.window = Some(window);
                        window
                    }
                };
                Self::capture_window(window)
            }
        }
    }

    fn reset(&mut self) -> Result<(), CaptureError> {
        self.window = None;
        if let WindowsSource::Monitor(name) = &self.source {
            choose_monitor(name.as_deref())?;
        }
        Ok(())
    }

    fn monitor_fallback(&self) -> bool {
        self.monitor_fallback
    }
}

fn luma(red: u8, green: u8, blue: u8) -> u8 {
    ((77 * u32::from(red) + 150 * u32::from(green) + 29 * u32::from(blue) + 128) >> 8) as u8
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
