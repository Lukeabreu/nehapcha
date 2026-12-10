//! The detector loop. It runs on its own thread because the capture handles and the OpenCV
//! matcher are not `Send`, and it never waits on the async side.

use std::{
    sync::{Arc, mpsc as std_mpsc},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use image::GrayImage;
use tokio::sync::mpsc;

use crate::{
    captcha::session::{CaptchaEvent, CaptchaEventKind, FrameIds, SessionIds},
    capture::{CaptureSource, Frame},
    config::model::CaptureMode,
    detection::{
        geometry::{DIALOG, Placement, Rect},
        matcher::{Match, TemplateMatcher},
        watcher::Watcher,
    },
    mobile::server::MobileServer,
};

const ANCHOR_PNG: &[u8] = include_bytes!("../../assets/daeva-anchor.png");

#[derive(Debug, Clone)]
pub struct MonitorSettings {
    pub mode: CaptureMode,
    pub window_title: String,
    /// The monitor's device name; `None` captures the primary monitor.
    pub monitor: Option<String>,
    pub interval_ms: u64,
    pub stream_fps: u32,
    pub host_name: String,
    pub session_ids: SessionIds,
    pub frame_ids: FrameIds,
}

#[derive(Debug)]
pub enum MonitorMessage {
    Event(CaptchaEvent),
    CaptureFailed(String),
    CaptureRecovered,
    /// Whether the primary monitor stands in for a configured monitor that is gone.
    MonitorFallback(bool),
    MobileFailed(String),
    Stopped(Option<String>),
}

pub struct Monitor {
    stop: Option<std_mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    /// Every message is tagged with `generation`, so the owner can ignore a stopped loop.
    pub fn start(
        generation: u64,
        settings: MonitorSettings,
        mobile: Option<Arc<MobileServer>>,
        out: mpsc::UnboundedSender<(u64, MonitorMessage)>,
    ) -> Result<Self, String> {
        let (stop, stopped) = std_mpsc::channel();
        let thread = thread::Builder::new()
            .name("nehapcha-detector".to_owned())
            .spawn(move || {
                let send = move |message| {
                    let _ = out.send((generation, message));
                };
                run(settings, mobile, send, stopped)
            })
            .map_err(|_| "could not start the detector thread".to_owned())?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Blocks until the loop has finished its current tick.
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.halt();
    }
}

fn run(
    settings: MonitorSettings,
    mobile: Option<Arc<MobileServer>>,
    out: impl Fn(MonitorMessage),
    stopped: std_mpsc::Receiver<()>,
) {
    let capture = match make_capture(&settings) {
        Ok(capture) => capture,
        Err(message) => {
            out(MonitorMessage::Stopped(Some(message)));
            return;
        }
    };
    let anchor = match image::load_from_memory(ANCHOR_PNG) {
        Ok(anchor) => anchor.to_luma8(),
        Err(_) => {
            out(MonitorMessage::Stopped(Some(
                "the built-in captcha anchor could not be read".to_owned(),
            )));
            return;
        }
    };
    let mut watcher = Watcher::new(
        capture,
        Box::new(TemplateMatcher::default()),
        anchor,
        settings.host_name.clone(),
    )
    .with_session_ids(settings.session_ids.clone());
    let frame_ids = settings.frame_ids.clone();
    let mut active = false;
    let mut failure: Option<String> = None;
    let mut fallback = false;
    loop {
        let ticked = watcher.tick(now_ms());
        if watcher.monitor_fallback() != fallback {
            fallback = !fallback;
            out(MonitorMessage::MonitorFallback(fallback));
        }
        match ticked {
            Ok(events) => {
                if failure.take().is_some() {
                    out(MonitorMessage::CaptureRecovered);
                }
                let crop = dialog_crop(&watcher);
                if events.is_empty()
                    && active
                    && let Some(mobile) = mobile.as_ref()
                    && mobile.has_viewers()
                    && let Some((frame, placement)) = crop.as_ref()
                    && let Err(error) = mobile.publish_live_at(frame_ids.next(), frame, *placement)
                {
                    out(MonitorMessage::MobileFailed(error.to_string()));
                }
                for event in events {
                    let frame_id = frame_ids.next();
                    active = event.kind == CaptchaEventKind::Appeared;
                    // The phone hears about the captcha before anything else so its frame ids stay
                    // in order with the live frames published from this thread.
                    if let Some(mobile) = mobile.as_ref() {
                        let published = match (&crop, event.kind) {
                            (Some((frame, placement)), _) => {
                                mobile.publish_event_at(&event, frame_id, Some(frame), *placement)
                            }
                            (None, CaptchaEventKind::Gone) => {
                                mobile.publish_event(&event, frame_id, None)
                            }
                            (None, CaptchaEventKind::Appeared) => Ok(()),
                        };
                        if let Err(error) = published {
                            out(MonitorMessage::MobileFailed(error.to_string()));
                        }
                    }
                    out(MonitorMessage::Event(event));
                }
            }
            Err(error) => {
                let message = error.to_string();
                if failure.as_deref() != Some(message.as_str()) {
                    out(MonitorMessage::CaptureFailed(message.clone()));
                    failure = Some(message);
                }
            }
        }
        let streaming = active
            && settings.stream_fps > 0
            && mobile.as_ref().is_some_and(|mobile| mobile.has_viewers());
        let wait = if streaming {
            Duration::from_millis(1_000 / u64::from(settings.stream_fps))
        } else {
            Duration::from_millis(settings.interval_ms)
        };
        match stopped.recv_timeout(wait) {
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    out(MonitorMessage::Stopped(None));
}

#[cfg(windows)]
fn make_capture(settings: &MonitorSettings) -> Result<Box<dyn CaptureSource>, String> {
    use crate::capture::windows::WindowsCapture;
    Ok(match settings.mode {
        CaptureMode::Screen => Box::new(WindowsCapture::monitor(settings.monitor.clone())),
        CaptureMode::Window => {
            if settings.window_title.trim().is_empty() {
                return Err("window capture needs a window title".to_owned());
            }
            Box::new(WindowsCapture::window(settings.window_title.clone()))
        }
    })
}

#[cfg(not(windows))]
fn make_capture(_settings: &MonitorSettings) -> Result<Box<dyn CaptureSource>, String> {
    Err("screen capture is only available on Windows".to_owned())
}

/// The dialog around the last anchor match, cut from the last frame, and where it and its
/// controls sit on the screen.
fn dialog_crop(watcher: &Watcher) -> Option<(Frame, Placement)> {
    let frame = watcher.last_frame()?;
    let found = watcher.last_match()?;
    let rect = dialog_rect(frame, found)?;
    let image = GrayImage::from_raw(frame.width, frame.height, frame.gray.clone())?;
    let cropped = image::imageops::crop_imm(
        &image,
        rect.x as u32,
        rect.y as u32,
        rect.width,
        rect.height,
    )
    .to_image();
    let screen = Rect::new(
        rect.x.checked_add(frame.origin_x)?,
        rect.y.checked_add(frame.origin_y)?,
        rect.width,
        rect.height,
    );
    let anchor = (
        found.x.checked_add(frame.origin_x)?,
        found.y.checked_add(frame.origin_y)?,
    );
    Some((
        Frame {
            width: rect.width,
            height: rect.height,
            gray: cropped.into_raw(),
            captured_at_ms: frame.captured_at_ms,
            origin_x: screen.x,
            origin_y: screen.y,
        },
        Placement::from_anchor(screen, anchor, found.scale),
    ))
}

/// The dialog inside `frame`, in frame pixels, clipped to the frame.
fn dialog_rect(frame: &Frame, found: Match) -> Option<Rect> {
    let scaled = |value: i32| (value as f32 * found.scale).round() as i64;
    let left = (i64::from(found.x) + scaled(DIALOG[0])).max(0);
    let top = (i64::from(found.y) + scaled(DIALOG[1])).max(0);
    let right =
        (i64::from(found.x) + scaled(DIALOG[0]) + scaled(DIALOG[2])).min(i64::from(frame.width));
    let bottom =
        (i64::from(found.y) + scaled(DIALOG[1]) + scaled(DIALOG[3])).min(i64::from(frame.height));
    if right <= left || bottom <= top {
        return None;
    }
    Some(Rect::new(
        i32::try_from(left).ok()?,
        i32::try_from(top).ok()?,
        u32::try_from(right - left).ok()?,
        u32::try_from(bottom - top).ok()?,
    ))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}
