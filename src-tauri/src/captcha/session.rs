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

#[derive(Debug, Default)]
pub struct CaptchaSessions {
    next_id: u64,
    active: Option<ActiveSession>,
}

impl CaptchaSessions {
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
                self.next_id = self.next_id.checked_add(1).unwrap_or(1);
                let session = ActiveSession {
                    id: self.next_id,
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
