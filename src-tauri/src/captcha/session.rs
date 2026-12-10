use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};

use crate::detection::watcher::PresenceEvent;

pub const CAPTCHA_TTL_MS: u64 = 120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptchaEventKind {
    Appeared,
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaEvent {
    pub kind: CaptchaEventKind,
    pub session_id: u64,
    pub host_name: String,
    pub occurred_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug)]
struct ActiveSession {
    id: u64,
    expires_at_ms: u64,
}

/// Hands out session ids for the life of the process, so a restarted detector never repeats
/// one the notification hub or a phone has already seen.
#[derive(Debug, Clone, Default)]
pub struct SessionIds(Arc<AtomicU64>);

impl SessionIds {
    /// Seeding with the start time keeps ids from the previous run of the app out of reach.
    pub fn starting_after(last: u64) -> Self {
        Self(Arc::new(AtomicU64::new(last)))
    }

    pub fn next(&self) -> u64 {
        let previous = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |id| {
                Some(id.checked_add(1).unwrap_or(1))
            })
            .unwrap_or_default();
        previous.checked_add(1).unwrap_or(1)
    }
}

/// Frame ids shared by every detector of the process; the phone contract caps them at `u32`.
#[derive(Debug, Clone, Default)]
pub struct FrameIds(Arc<AtomicU64>);

impl FrameIds {
    pub fn next(&self) -> u64 {
        let limit = u64::from(u32::MAX);
        let previous = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |id| {
                Some(id.saturating_add(1).min(limit))
            })
            .unwrap_or_default();
        previous.saturating_add(1).min(limit)
    }
}

#[derive(Debug, Default)]
pub struct CaptchaSessions {
    ids: SessionIds,
    active: Option<ActiveSession>,
}

impl CaptchaSessions {
    pub fn with_ids(ids: SessionIds) -> Self {
        Self { ids, active: None }
    }

    pub fn transition(
        &mut self,
        event: PresenceEvent,
        host_name: &str,
        occurred_at_ms: u64,
    ) -> Option<CaptchaEvent> {
        match event {
            PresenceEvent::Appeared => {
                if self.active.is_some() {
                    return None;
                }
                let session = ActiveSession {
                    id: self.ids.next(),
                    expires_at_ms: occurred_at_ms.saturating_add(CAPTCHA_TTL_MS),
                };
                let event = CaptchaEvent {
                    kind: CaptchaEventKind::Appeared,
                    session_id: session.id,
                    host_name: host_name.to_owned(),
                    occurred_at_ms,
                    expires_at_ms: session.expires_at_ms,
                };
                self.active = Some(session);
                Some(event)
            }
            PresenceEvent::Gone => {
                let session = self.active.take()?;
                Some(CaptchaEvent {
                    kind: CaptchaEventKind::Gone,
                    session_id: session.id,
                    host_name: host_name.to_owned(),
                    occurred_at_ms,
                    expires_at_ms: session.expires_at_ms,
                })
            }
        }
    }
}
