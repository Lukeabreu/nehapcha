pub mod hub;
pub mod ntfy;
pub mod ntfy_channels;
pub mod secrets;
pub mod sidecar;
pub mod telegram;
pub mod whatsapp;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod whatsapp_tests;

use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde::Serialize;

use crate::captcha::session::{CaptchaEvent, CaptchaEventKind};

/// Lifetime of a test alert; long enough for a slow channel, short enough to never look current.
pub const TEST_ALERT_TTL_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Appeared,
    Test,
}

/// What a channel may know about a captcha. It never carries the image, the answer, a token or a
/// topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub kind: AlertKind,
    pub session_id: u64,
    pub host_name: String,
    pub occurred_at_ms: u64,
    pub expires_at_ms: u64,
}

impl Alert {
    /// `None` for events that must not alert anyone (a captcha that went away).
    pub fn from_event(event: &CaptchaEvent) -> Option<Self> {
        match event.kind {
            CaptchaEventKind::Appeared => Some(Self {
                kind: AlertKind::Appeared,
                session_id: event.session_id,
                host_name: event.host_name.clone(),
                occurred_at_ms: event.occurred_at_ms,
                expires_at_ms: event.expires_at_ms,
            }),
            CaptchaEventKind::Gone => None,
        }
    }

    pub fn test(host_name: &str, now_ms: u64) -> Self {
        Self {
            kind: AlertKind::Test,
            session_id: 0,
            host_name: host_name.to_owned(),
            occurred_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(TEST_ALERT_TTL_MS),
        }
    }
}

/// A failure already stripped of tokens, topics and URLs that carry a secret, so it can be shown
/// and logged as is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyError {
    message: String,
}

impl NotifyError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for NotifyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for NotifyError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HealthStatus {
    Ok,
    Disabled,
    Unconfigured,
    Degraded,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelHealth {
    pub status: HealthStatus,
    pub message: Option<String>,
    /// Alerts the hub threw away because this channel's queue was full; only the hub sets it.
    pub dropped_alerts: u64,
}

impl ChannelHealth {
    fn with(status: HealthStatus, message: Option<String>) -> Self {
        Self {
            status,
            message,
            dropped_alerts: 0,
        }
    }

    pub fn ok() -> Self {
        Self::with(HealthStatus::Ok, None)
    }

    pub fn disabled(message: impl Into<String>) -> Self {
        Self::with(HealthStatus::Disabled, Some(message.into()))
    }

    pub fn unconfigured(message: impl Into<String>) -> Self {
        Self::with(HealthStatus::Unconfigured, Some(message.into()))
    }

    pub fn degraded(message: impl Into<String>) -> Self {
        Self::with(HealthStatus::Degraded, Some(message.into()))
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::with(HealthStatus::Error, Some(message.into()))
    }
}

#[async_trait]
pub trait Notifier: Send + Sync {
    fn name(&self) -> &str;
    async fn notify(&self, alert: &Alert) -> Result<(), NotifyError>;
    /// What the channel knows about itself without sending anything.
    async fn health(&self) -> ChannelHealth;
}

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    }
}

/// The classification of a transport failure, never its text: reqwest errors can quote the URL,
/// and the URL of a bot call holds the token.
pub(crate) fn transport_failure(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "the server did not answer in time"
    } else if error.is_connect() {
        "could not connect to the server"
    } else {
        "network error while talking to the server"
    }
}
