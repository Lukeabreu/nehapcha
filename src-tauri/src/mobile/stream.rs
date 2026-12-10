use std::collections::VecDeque;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// How a newer pending frame replaces one that was never sent.
pub trait PendingFrame: Sized {
    fn replace_unsent(unsent: &Self, latest: Self) -> Self;
}

impl PendingFrame for Value {
    fn replace_unsent(unsent: &Self, latest: Self) -> Self {
        keep_appearance(unsent, latest)
    }
}

#[derive(Debug)]
pub struct LatestFrameQueue<F = Value> {
    control: VecDeque<Value>,
    frame: Option<F>,
    dropped_frames: u64,
}

impl<F> Default for LatestFrameQueue<F> {
    fn default() -> Self {
        Self {
            control: VecDeque::new(),
            frame: None,
            dropped_frames: 0,
        }
    }
}

impl<F: PendingFrame> LatestFrameQueue<F> {
    pub fn push_control(&mut self, message: Value) {
        self.control.push_back(message);
    }

    pub fn push_frame(&mut self, message: F) -> bool {
        if let Some(unsent) = self.frame.take() {
            self.dropped_frames = self.dropped_frames.saturating_add(1);
            self.frame = Some(F::replace_unsent(&unsent, message));
            true
        } else {
            self.frame = Some(message);
            false
        }
    }

    pub fn pop_control(&mut self) -> Option<Value> {
        self.control.pop_front()
    }

    pub fn pop_frame(&mut self) -> Option<F> {
        self.frame.take()
    }

    /// Puts back a frame the transport refused; a newer pending frame wins.
    pub fn restore_frame(&mut self, refused: F) {
        match self.frame.take() {
            Some(newer) => {
                self.dropped_frames = self.dropped_frames.saturating_add(1);
                self.frame = Some(F::replace_unsent(&refused, newer));
            }
            None => self.frame = Some(refused),
        }
    }

    pub fn pending_frames(&self) -> usize {
        usize::from(self.frame.is_some())
    }

    pub fn pending_control(&self) -> usize {
        self.control.len()
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    pub fn clear_frames(&mut self) {
        self.frame = None;
    }

    pub fn clear(&mut self) {
        self.control.clear();
        self.frame = None;
    }
}

#[derive(Debug, Default)]
pub struct FrameDedup {
    last_hash: Option<[u8; 32]>,
}

impl FrameDedup {
    pub fn hash(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    pub fn is_duplicate(&self, hash: &[u8; 32]) -> bool {
        self.last_hash.as_ref() == Some(hash)
    }

    pub fn remember(&mut self, hash: [u8; 32]) {
        self.last_hash = Some(hash);
    }

    pub fn should_send(&mut self, bytes: &[u8]) -> bool {
        let hash = Self::hash(bytes);
        if self.is_duplicate(&hash) {
            return false;
        }
        self.remember(hash);
        true
    }

    pub fn reset(&mut self) {
        self.last_hash = None;
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StreamMetrics {
    pub published_frames: u64,
    pub dropped_frames: u64,
    pub last_age_ms: u64,
    pub max_age_ms: u64,
}

impl StreamMetrics {
    pub fn record_publish(&mut self, age_ms: u64) {
        self.published_frames = self.published_frames.saturating_add(1);
        self.last_age_ms = age_ms;
        self.max_age_ms = self.max_age_ms.max(age_ms);
    }

    pub fn record_drop(&mut self) {
        self.dropped_frames = self.dropped_frames.saturating_add(1);
    }
}

fn keep_appearance(unsent: &Value, latest: Value) -> Value {
    if unsent.get("event").and_then(Value::as_str) == Some("appeared")
        && unsent.get("session_id") == latest.get("session_id")
        && let Some(object) = latest.as_object()
    {
        let mut merged = object.clone();
        merged.insert("event".to_owned(), Value::String("appeared".to_owned()));
        return Value::Object(merged);
    }
    latest
}
