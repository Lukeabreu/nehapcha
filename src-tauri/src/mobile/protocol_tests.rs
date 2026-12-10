use base64::{Engine, engine::general_purpose::STANDARD};
use image::{GrayImage, ImageReader, codecs::jpeg::JpegEncoder};
use serde_json::json;

use super::{
    pairing::PairingOffer,
    protocol::{
        CaptchaMessageKind, captcha_message, error_message, push_message, ready_message,
        result_message, state_message, waiting_message,
    },
};

#[test]
fn qr_payload_preserves_protocol_v1_shape() {
    let offer = PairingOffer::new(
        "ws://192.168.1.20:8765/mobile",
        "pc-test",
        "TEST-PC",
        "token-with-at-least-24-chars",
        1_790_000_300,
    );

    assert_eq!(
        offer.to_json(),
        json!({
            "v": 1,
            "kind": "neha-captcha-pair",
            "url": "ws://192.168.1.20:8765/mobile",
            "pc_id": "pc-test",
            "name": "TEST-PC",
            "pairing_token": "token-with-at-least-24-chars",
            "expires_at": 1_790_000_300,
        })
    );
}

#[test]
fn pairing_token_is_expired_at_the_exact_deadline() {
    let offer = PairingOffer::new(
        "ws://192.168.1.20:8765/mobile",
        "pc-test",
        "TEST-PC",
        "token",
        300,
    );
    assert!(!offer.is_expired(299));
    assert!(offer.is_expired(300));
}

#[test]
fn ready_message_matches_current_mobile_contract() {
    let ready = ready_message("pc-test", "TEST-PC", false, "none", None, None);

    assert_eq!(
        ready,
        json!({
            "type": "ready",
            "v": 1,
            "pc_id": "pc-test",
            "name": "TEST-PC",
            "interactive": false,
            "macro": "none",
            "push_server": null,
            "push_topic": null,
        })
    );
}

#[test]
fn appeared_message_contains_a_decodable_jpeg_and_original_expiry() {
    let mut jpeg = Vec::new();
    let image = GrayImage::from_pixel(30, 20, image::Luma([180]));
    JpegEncoder::new(&mut jpeg).encode_image(&image).unwrap();

    let message = captcha_message(
        CaptchaMessageKind::Appeared,
        1,
        31,
        30,
        20,
        Some(&jpeg),
        false,
        1_790_120_000_000,
    );

    assert_eq!(message["type"], "captcha");
    assert_eq!(message["event"], "appeared");
    assert_eq!(message["session_id"], 1);
    assert_eq!(message["frame_id"], 31);
    assert_eq!(message["profile"], "daeva");
    assert_eq!(message["width"], 30);
    assert_eq!(message["height"], 20);
    assert_eq!(message["interactive"], false);
    assert_eq!(message["expires_at"], 1_790_120_000_000_u64);
    let encoded = message["image"].as_str().unwrap();
    let decoded = ImageReader::new(std::io::Cursor::new(STANDARD.decode(encoded).unwrap()))
        .with_guessed_format()
        .unwrap()
        .decode()
        .unwrap();
    assert_eq!((decoded.width(), decoded.height()), (30, 20));
}

#[test]
fn gone_message_has_no_image_or_expiry_extension() {
    let message = captcha_message(CaptchaMessageKind::Gone, 4, 0, 0, 0, None, false, 0);
    assert_eq!(
        message,
        json!({
            "type": "captcha",
            "event": "gone",
            "session_id": 4,
            "interactive": false,
        })
    );
}

#[test]
fn v1_control_messages_match_golden_fixtures() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/mobile/v1");
    let fixture = |name: &str| {
        let text = std::fs::read_to_string(root.join(name)).unwrap();
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };

    assert_eq!(waiting_message(false), fixture("waiting.json"));
    assert_eq!(
        state_message(true, "paused", Some("https://ntfy.sh")),
        fixture("state.json")
    );
    assert_eq!(push_message(None), fixture("push.json"));
    assert_eq!(error_message("unauthorized"), fixture("error.json"));
    assert_eq!(result_message("stream_off"), fixture("result.json"));
}
