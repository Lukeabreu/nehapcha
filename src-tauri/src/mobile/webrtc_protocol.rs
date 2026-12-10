use std::fmt;

use serde_json::{Map, Number, Value, json};

use super::protocol::{CaptchaMessageKind, PROTOCOL_VERSION, captcha_message};

pub const FRAME_HEADER_LEN: usize = 18;
pub const FEATURE_WEBRTC: &str = "webrtc";
pub const CONTROL_LABEL: &str = "control";
pub const FRAMES_LABEL: &str = "frames";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Appeared = 1,
    Updated = 2,
    Gone = 3,
}

impl FrameKind {
    pub fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(Self::Appeared),
            2 => Some(Self::Updated),
            3 => Some(Self::Gone),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub kind: FrameKind,
    pub flags: u8,
    pub width: u16,
    pub height: u16,
    pub frame_id: u32,
    pub captured_unix_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameHeaderError {
    FrameIdOutOfRange,
    DimensionsOutOfRange,
}

impl fmt::Display for FrameHeaderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameIdOutOfRange => formatter.write_str("frame_id does not fit in u32"),
            Self::DimensionsOutOfRange => formatter.write_str("frame dimensions do not fit in u16"),
        }
    }
}

impl std::error::Error for FrameHeaderError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDecodeError {
    Truncated,
    UnknownKind(u8),
    MissingJpeg,
}

impl fmt::Display for FrameDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => formatter.write_str("frame message is shorter than its header"),
            Self::UnknownKind(kind) => write!(formatter, "unknown frame kind {kind}"),
            Self::MissingJpeg => formatter.write_str("image frame carries no JPEG"),
        }
    }
}

impl std::error::Error for FrameDecodeError {}

impl FrameHeader {
    pub fn new(
        kind: FrameKind,
        width: u32,
        height: u32,
        frame_id: u64,
        captured_unix_ms: u64,
    ) -> Result<Self, FrameHeaderError> {
        let frame_id = u32::try_from(frame_id).map_err(|_| FrameHeaderError::FrameIdOutOfRange)?;
        let (Ok(width), Ok(height)) = (u16::try_from(width), u16::try_from(height)) else {
            return Err(FrameHeaderError::DimensionsOutOfRange);
        };
        Ok(Self {
            kind,
            flags: 0,
            width,
            height,
            frame_id,
            captured_unix_ms,
        })
    }

    pub fn gone(last_frame_id: u64, captured_unix_ms: u64) -> Result<Self, FrameHeaderError> {
        Self::new(FrameKind::Gone, 0, 0, last_frame_id, captured_unix_ms)
    }

    pub fn encode(&self) -> [u8; FRAME_HEADER_LEN] {
        let mut bytes = [0_u8; FRAME_HEADER_LEN];
        bytes[0] = self.kind as u8;
        bytes[1] = self.flags;
        bytes[2..4].copy_from_slice(&self.width.to_be_bytes());
        bytes[4..6].copy_from_slice(&self.height.to_be_bytes());
        bytes[6..10].copy_from_slice(&self.frame_id.to_be_bytes());
        bytes[10..18].copy_from_slice(&self.captured_unix_ms.to_be_bytes());
        bytes
    }
}

pub fn encode_frame(header: &FrameHeader, jpeg: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(FRAME_HEADER_LEN + jpeg.len());
    message.extend_from_slice(&header.encode());
    message.extend_from_slice(jpeg);
    message
}

pub fn decode_frame(message: &[u8]) -> Result<(FrameHeader, &[u8]), FrameDecodeError> {
    if message.len() < FRAME_HEADER_LEN {
        return Err(FrameDecodeError::Truncated);
    }
    let kind = FrameKind::from_byte(message[0]).ok_or(FrameDecodeError::UnknownKind(message[0]))?;
    let jpeg = &message[FRAME_HEADER_LEN..];
    if kind != FrameKind::Gone && jpeg.is_empty() {
        return Err(FrameDecodeError::MissingJpeg);
    }
    let header = FrameHeader {
        kind,
        flags: message[1],
        width: u16::from_be_bytes([message[2], message[3]]),
        height: u16::from_be_bytes([message[4], message[5]]),
        frame_id: u32::from_be_bytes([message[6], message[7], message[8], message[9]]),
        captured_unix_ms: u64::from_be_bytes([
            message[10],
            message[11],
            message[12],
            message[13],
            message[14],
            message[15],
            message[16],
            message[17],
        ]),
    };
    Ok((header, jpeg))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceCandidate {
    pub candidate: String,
    pub sdp_mid: Option<String>,
    pub sdp_mline_index: Option<u16>,
}

impl IceCandidate {
    fn to_json(&self) -> Value {
        json!({
            "candidate": self.candidate,
            "sdpMid": self.sdp_mid,
            "sdpMLineIndex": self.sdp_mline_index,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let candidate = object.get("candidate")?.as_str()?.to_owned();
        let sdp_mid = match object.get("sdpMid") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_str()?.to_owned()),
        };
        let sdp_mline_index = match object.get("sdpMLineIndex") {
            None | Some(Value::Null) => None,
            Some(value) => Some(u16::try_from(value.as_u64()?).ok()?),
        };
        Some(Self {
            candidate,
            sdp_mid,
            sdp_mline_index,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebRtcErrorReason {
    OpenTimeout,
    Failed,
    Closed,
    Unsupported,
    Internal,
}

impl WebRtcErrorReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenTimeout => "open_timeout",
            Self::Failed => "failed",
            Self::Closed => "closed",
            Self::Unsupported => "unsupported",
            Self::Internal => "internal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalingMessage {
    Ready {
        binary_dc: bool,
    },
    Offer {
        pc_session: u64,
        sdp: String,
        ice_restart: bool,
    },
    Answer {
        pc_session: u64,
        sdp: String,
    },
    Ice {
        pc_session: u64,
        candidate: Option<IceCandidate>,
    },
    Error {
        pc_session: u64,
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalingParseError {
    NotSignaling,
    Invalid,
}

pub fn is_signaling_type(kind: &str) -> bool {
    kind.starts_with("webrtc_")
}

pub fn parse_signaling(message: &Value) -> Result<SignalingMessage, SignalingParseError> {
    let kind = message
        .get("type")
        .and_then(Value::as_str)
        .ok_or(SignalingParseError::NotSignaling)?;
    if !is_signaling_type(kind) {
        return Err(SignalingParseError::NotSignaling);
    }
    if message.get("v").and_then(Value::as_u64) != Some(u64::from(PROTOCOL_VERSION)) {
        return Err(SignalingParseError::Invalid);
    }
    let pc_session = || {
        message
            .get("pc_session")
            .and_then(Value::as_u64)
            .ok_or(SignalingParseError::Invalid)
    };
    let sdp = || {
        message
            .get("sdp")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(SignalingParseError::Invalid)
    };
    match kind {
        "webrtc_ready" => Ok(SignalingMessage::Ready {
            binary_dc: message
                .get("caps")
                .and_then(|caps| caps.get("binary_dc"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        "webrtc_offer" => Ok(SignalingMessage::Offer {
            pc_session: pc_session()?,
            sdp: sdp()?,
            ice_restart: message
                .get("ice_restart")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        "webrtc_answer" => Ok(SignalingMessage::Answer {
            pc_session: pc_session()?,
            sdp: sdp()?,
        }),
        "webrtc_ice" => {
            let candidate = match message.get("candidate") {
                Some(Value::Null) => None,
                Some(value) => {
                    Some(IceCandidate::from_json(value).ok_or(SignalingParseError::Invalid)?)
                }
                None => return Err(SignalingParseError::Invalid),
            };
            Ok(SignalingMessage::Ice {
                pc_session: pc_session()?,
                candidate,
            })
        }
        "webrtc_error" => Ok(SignalingMessage::Error {
            pc_session: pc_session()?,
            reason: message
                .get("reason")
                .and_then(Value::as_str)
                .ok_or(SignalingParseError::Invalid)?
                .to_owned(),
        }),
        _ => Err(SignalingParseError::Invalid),
    }
}

pub fn webrtc_ready_message(binary_dc: bool) -> Value {
    json!({"type": "webrtc_ready", "v": PROTOCOL_VERSION, "caps": {"binary_dc": binary_dc}})
}

pub fn webrtc_offer_message(pc_session: u64, sdp: &str, ice_restart: bool) -> Value {
    json!({
        "type": "webrtc_offer",
        "v": PROTOCOL_VERSION,
        "pc_session": pc_session,
        "sdp": sdp,
        "sdp_type": "offer",
        "ice_restart": ice_restart,
    })
}

pub fn webrtc_answer_message(pc_session: u64, sdp: &str) -> Value {
    json!({
        "type": "webrtc_answer",
        "v": PROTOCOL_VERSION,
        "pc_session": pc_session,
        "sdp": sdp,
    })
}

pub fn webrtc_ice_message(pc_session: u64, candidate: Option<&IceCandidate>) -> Value {
    json!({
        "type": "webrtc_ice",
        "v": PROTOCOL_VERSION,
        "pc_session": pc_session,
        "candidate": candidate.map(IceCandidate::to_json),
    })
}

pub fn webrtc_error_message(pc_session: u64, reason: WebRtcErrorReason) -> Value {
    json!({
        "type": "webrtc_error",
        "v": PROTOCOL_VERSION,
        "pc_session": pc_session,
        "reason": reason.as_str(),
    })
}

pub fn with_features(mut ready: Value) -> Value {
    if let Some(object) = ready.as_object_mut() {
        object.insert("features".to_owned(), json!([FEATURE_WEBRTC]));
    }
    ready
}

pub fn ping_message(t: f64) -> Value {
    json!({"type": "ping", "t": t})
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ping {
    NotPing,
    Valid(Number),
    MissingTime,
}

pub fn parse_ping(message: &Value) -> Ping {
    if message.get("type").and_then(Value::as_str) != Some("ping") {
        return Ping::NotPing;
    }
    match message.get("t") {
        Some(Value::Number(t)) => Ping::Valid(t.clone()),
        _ => Ping::MissingTime,
    }
}

pub fn pong_message(t: Number) -> Value {
    let mut object = Map::new();
    object.insert("type".to_owned(), Value::String("pong".to_owned()));
    object.insert("t".to_owned(), Value::Number(t));
    Value::Object(object)
}

pub fn control_captcha_message(
    kind: CaptchaMessageKind,
    session_id: u64,
    frame_id: u64,
    width: u32,
    height: u32,
    interactive: bool,
    expires_at: u64,
) -> Value {
    let mut message = captcha_message(
        kind,
        session_id,
        frame_id,
        width,
        height,
        None,
        interactive,
        expires_at,
    );
    if let Some(object) = message.as_object_mut() {
        object.remove("image");
        // The phone keeps a newer pending frame only when it knows where the old session ended.
        if kind == CaptchaMessageKind::Gone && frame_id != 0 {
            object.insert("frame_id".to_owned(), frame_id.into());
        }
    }
    message
}
