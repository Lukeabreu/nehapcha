use image::GrayImage;

use crate::{
    captcha::session::{CaptchaEvent, CaptchaSessions, SessionIds},
    capture::{CaptureError, CaptureSource, Frame},
};

use super::{
    geometry::{SWEEP_LANE_SIZE, SWEEP_LANES, SearchMode, scale_at, search_region},
    matcher::{Match, Matcher},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresenceEvent {
    Appeared,
    Gone,
}

#[derive(Debug, Default)]
pub struct Presence {
    visible: bool,
    hits: u8,
    misses: u8,
}

impl Presence {
    pub fn update(&mut self, matched: bool) -> Option<PresenceEvent> {
        if matched {
            self.misses = 0;
            if self.visible {
                return None;
            }
            self.hits = self.hits.saturating_add(1);
            if self.hits >= 2 {
                self.visible = true;
                self.hits = 0;
                return Some(PresenceEvent::Appeared);
            }
        } else {
            self.hits = 0;
            if !self.visible {
                return None;
            }
            self.misses = self.misses.saturating_add(1);
            if self.misses >= 3 {
                self.visible = false;
                self.misses = 0;
                return Some(PresenceEvent::Gone);
            }
        }
        None
    }
}

#[derive(Debug, Default)]
pub struct ScaleSweep {
    cursor: usize,
}

impl ScaleSweep {
    pub fn next_batch(&mut self) -> Vec<f32> {
        let batch = (0..SWEEP_LANES)
            .map(|lane| scale_at(self.cursor + lane * SWEEP_LANE_SIZE))
            .collect();
        self.cursor = (self.cursor + 1) % SWEEP_LANE_SIZE;
        batch
    }
}

pub struct Watcher {
    capture: Box<dyn CaptureSource>,
    matcher: Box<dyn Matcher>,
    anchor: GrayImage,
    host_name: String,
    presence: Presence,
    sessions: CaptchaSessions,
    last_scale: Option<f32>,
    stalled_since: Option<u64>,
    last_frame: Option<Frame>,
    last_match: Option<Match>,
}

impl Watcher {
    pub fn new(
        capture: Box<dyn CaptureSource>,
        matcher: Box<dyn Matcher>,
        anchor: GrayImage,
        host_name: impl Into<String>,
    ) -> Self {
        Self {
            capture,
            matcher,
            anchor,
            host_name: host_name.into(),
            presence: Presence::default(),
            sessions: CaptchaSessions::default(),
            last_scale: None,
            stalled_since: None,
            last_frame: None,
            last_match: None,
        }
    }

    pub fn with_session_ids(mut self, ids: SessionIds) -> Self {
        self.sessions = CaptchaSessions::with_ids(ids);
        self
    }

    pub fn tick(&mut self, now_ms: u64) -> Result<Vec<CaptchaEvent>, CaptureError> {
        let frame = match self.capture.grab() {
            Ok(frame) => {
                self.stalled_since = None;
                frame
            }
            Err(error) => {
                let stalled_since = *self.stalled_since.get_or_insert(now_ms);
                if now_ms.saturating_sub(stalled_since) >= 3_000 {
                    self.capture.reset()?;
                    self.stalled_since = Some(now_ms);
                }
                return Err(error);
            }
        };

        let found = self.matcher.best_match(
            &frame,
            &self.anchor,
            search_region(frame.width, frame.height, SearchMode::Center),
            self.last_scale,
        );
        if let Some(found) = found {
            self.last_scale = Some(found.scale);
            self.last_match = Some(found);
        }
        let event = self.presence.update(found.is_some());
        self.last_frame = Some(frame);
        Ok(event
            .and_then(|event| self.sessions.transition(event, &self.host_name, now_ms))
            .into_iter()
            .collect())
    }

    /// The frame grabbed by the last successful `tick`.
    pub fn monitor_fallback(&self) -> bool {
        self.capture.monitor_fallback()
    }

    pub fn last_frame(&self) -> Option<&Frame> {
        self.last_frame.as_ref()
    }

    /// Where the anchor was last seen; kept across misses so a dialog can still be cropped.
    pub fn last_match(&self) -> Option<Match> {
        self.last_match
    }
}
