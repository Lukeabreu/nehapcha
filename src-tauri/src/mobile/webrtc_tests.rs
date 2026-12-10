use std::time::Duration;

use serde_json::{Value, json};

use super::{
    protocol::CaptchaMessageKind,
    webrtc::WebRtcConfig,
    webrtc_protocol::{
        FRAME_HEADER_LEN, FrameDecodeError, FrameHeader, FrameHeaderError, FrameKind, IceCandidate,
        Ping, SignalingMessage, SignalingParseError, WebRtcErrorReason, control_captcha_message,
        decode_frame, encode_frame, parse_ping, parse_signaling, pong_message,
        webrtc_error_message, webrtc_ice_message, webrtc_offer_message,
    },
};

#[test]
fn frame_header_is_eighteen_big_endian_bytes_before_the_jpeg() {
    let header = FrameHeader {
        kind: FrameKind::Updated,
        flags: 0,
        width: 0x0102,
        height: 0x0304,
        frame_id: 0x0506_0708,
        captured_unix_ms: 0x090A_0B0C_0D0E_0F10,
    };

    let message = encode_frame(&header, &[0xFF, 0xD8, 0xFF]);

    assert_eq!(FRAME_HEADER_LEN, 18);
    assert_eq!(
        message,
        [
            2, 0, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D,
            0x0E, 0x0F, 0x10, 0xFF, 0xD8, 0xFF,
        ]
    );
    let (decoded, jpeg) = decode_frame(&message).unwrap();
    assert_eq!(decoded, header);
    assert_eq!(jpeg, [0xFF, 0xD8, 0xFF]);
}

#[test]
fn decode_frame_rejects_malformed_messages_but_accepts_an_imageless_gone() {
    let appeared = FrameHeader::new(FrameKind::Appeared, 4, 2, 9, 1_000).unwrap();
    let gone = FrameHeader::gone(9, 1_000).unwrap();
    let mut unknown = appeared.encode();
    unknown[0] = 4;

    assert_eq!(
        decode_frame(&appeared.encode()[..17]),
        Err(FrameDecodeError::Truncated)
    );
    assert_eq!(
        decode_frame(&unknown),
        Err(FrameDecodeError::UnknownKind(4))
    );
    assert_eq!(
        decode_frame(&appeared.encode()),
        Err(FrameDecodeError::MissingJpeg)
    );
    let gone = gone.encode();
    let (decoded, jpeg) = decode_frame(&gone).unwrap();
    assert_eq!((decoded.kind, decoded.frame_id), (FrameKind::Gone, 9));
    assert!(jpeg.is_empty());
}

#[test]
fn frame_header_refuses_values_the_wire_cannot_carry() {
    assert_eq!(
        FrameHeader::new(FrameKind::Updated, 1, 1, u64::from(u32::MAX) + 1, 0),
        Err(FrameHeaderError::FrameIdOutOfRange)
    );
    assert_eq!(
        FrameHeader::new(FrameKind::Updated, u32::from(u16::MAX) + 1, 1, 1, 0),
        Err(FrameHeaderError::DimensionsOutOfRange)
    );
}

#[test]
fn signaling_round_trips_and_requires_version_one() {
    let offer = webrtc_offer_message(7, "v=0", true);
    assert_eq!(offer["sdp_type"], "offer");
    assert_eq!(
        parse_signaling(&offer),
        Ok(SignalingMessage::Offer {
            pc_session: 7,
            sdp: "v=0".to_owned(),
            ice_restart: true,
        })
    );

    let candidate = IceCandidate {
        candidate: "candidate:1 1 udp 1 192.168.0.2 5000 typ host".to_owned(),
        sdp_mid: Some("0".to_owned()),
        sdp_mline_index: Some(0),
    };
    let ice = webrtc_ice_message(7, Some(&candidate));
    assert_eq!(ice["candidate"]["sdpMid"], "0");
    assert_eq!(ice["candidate"]["sdpMLineIndex"], 0);
    assert_eq!(
        parse_signaling(&ice),
        Ok(SignalingMessage::Ice {
            pc_session: 7,
            candidate: Some(candidate),
        })
    );
    assert_eq!(
        parse_signaling(&webrtc_ice_message(7, None)),
        Ok(SignalingMessage::Ice {
            pc_session: 7,
            candidate: None,
        })
    );
    assert_eq!(
        webrtc_error_message(7, WebRtcErrorReason::OpenTimeout)["reason"],
        "open_timeout"
    );

    let mut unversioned = offer.clone();
    unversioned.as_object_mut().unwrap().remove("v");
    assert_eq!(
        parse_signaling(&unversioned),
        Err(SignalingParseError::Invalid)
    );
    assert_eq!(
        parse_signaling(&json!({"type": "webrtc_ice", "v": 1, "pc_session": 7})),
        Err(SignalingParseError::Invalid)
    );
    assert_eq!(
        parse_signaling(&json!({"type": "click", "v": 1})),
        Err(SignalingParseError::NotSignaling)
    );
}

#[test]
fn pong_echoes_the_exact_ping_number() {
    let ping: Value = serde_json::from_str(r#"{"type":"ping","t":1733800000123.5}"#).unwrap();

    let Ping::Valid(t) = parse_ping(&ping) else {
        panic!("ping with a numeric t");
    };

    assert_eq!(
        pong_message(t),
        json!({"type": "pong", "t": 1_733_800_000_123.5})
    );
    assert_eq!(parse_ping(&json!({"type": "ping"})), Ping::MissingTime);
    assert_eq!(parse_ping(&json!({"type": "click"})), Ping::NotPing);
}

#[test]
fn control_captcha_never_carries_the_image() {
    let message = control_captcha_message(CaptchaMessageKind::Appeared, 3, 9, 4, 2, true, 2_000);

    assert_eq!(message["frame_id"], 9);
    assert!(message.get("image").is_none());
}

#[test]
fn retry_delay_is_immediate_then_doubles_up_to_the_cap() {
    let config = WebRtcConfig::default();

    let delays: Vec<u64> = [1, 2, 3, 4, 5, 6, 40]
        .into_iter()
        .map(|failures| config.retry_delay(failures).as_secs())
        .collect();

    assert_eq!(delays, [0, 3, 6, 12, 24, 30, 30]);
    assert_eq!(config.open_timeout, Duration::from_secs(3));
    assert_eq!(config.disconnect_grace, Duration::from_secs(5));
    assert!(!config.include_loopback);
}
