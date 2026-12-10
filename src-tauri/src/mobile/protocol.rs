use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub const PROTOCOL_VERSION: u8 = 1;
pub const CAPTCHA_TTL_MS: u64 = 120_000;
pub const MAX_COMMAND_BYTES: usize = 16_384;
pub const MAX_ANSWER: usize = 128;
pub const MAX_DRAG_POINTS: usize = 64;
pub const MAX_DRAG_MS: u64 = 60_000;
pub const MAX_LIVE_TEXT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptchaMessageKind {
    Appeared,
    Updated,
    Gone,
}

impl CaptchaMessageKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Appeared => "appeared",
            Self::Updated => "updated",
            Self::Gone => "gone",
        }
    }
}

pub fn paired_message(pc_id: &str, name: &str, auth_token: &str, interactive: bool) -> Value {
    json!({
        "type": "paired",
        "v": PROTOCOL_VERSION,
        "pc_id": pc_id,
        "name": name,
        "auth_token": auth_token,
        "interactive": interactive,
    })
}

pub fn ready_message(
    pc_id: &str,
    name: &str,
    interactive: bool,
    macro_state: &str,
    push_server: Option<&str>,
    push_topic: Option<&str>,
) -> Value {
    json!({
        "type": "ready",
        "v": PROTOCOL_VERSION,
        "pc_id": pc_id,
        "name": name,
        "interactive": interactive,
        "macro": macro_state,
        "push_server": push_server,
        "push_topic": push_topic,
    })
}

pub fn waiting_message(interactive: bool) -> Value {
    json!({"type": "waiting", "interactive": interactive})
}

pub fn state_message(interactive: bool, macro_state: &str, push_server: Option<&str>) -> Value {
    json!({
        "type": "state",
        "interactive": interactive,
        "macro": macro_state,
        "push_server": push_server,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn captcha_message(
    kind: CaptchaMessageKind,
    session_id: u64,
    frame_id: u64,
    width: u32,
    height: u32,
    jpeg: Option<&[u8]>,
    interactive: bool,
    expires_at: u64,
) -> Value {
    if kind == CaptchaMessageKind::Gone {
        return json!({
            "type": "captcha",
            "event": "gone",
            "session_id": session_id,
            "interactive": interactive,
        });
    }
    json!({
        "type": "captcha",
        "event": kind.as_str(),
        "session_id": session_id,
        "frame_id": frame_id,
        "profile": "daeva",
        "width": width,
        "height": height,
        "interactive": interactive,
        "expires_at": expires_at,
        "image": jpeg.map(|bytes| STANDARD.encode(bytes)),
    })
}

pub fn result_message(status: &str) -> Value {
    json!({"type": "result", "status": status})
}

pub fn error_message(status: &str) -> Value {
    json!({"type": "error", "status": status})
}

pub fn push_message(topic: Option<&str>) -> Value {
    json!({"type": "push", "topic": topic})
}
