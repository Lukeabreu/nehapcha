use super::session::{CaptchaEventKind, CaptchaSessions};
use crate::detection::watcher::PresenceEvent;

#[test]
fn captcha_sessions_increment_and_share_expiration() {
    let mut sessions = CaptchaSessions::default();

    let appeared = sessions
        .transition(PresenceEvent::Appeared, "pc-test", 1_000)
        .unwrap();
    assert_eq!(appeared.kind, CaptchaEventKind::Appeared);
    assert_eq!(appeared.session_id, 1);
    assert_eq!(appeared.host_name, "pc-test");
    assert_eq!(appeared.occurred_at_ms, 1_000);
    assert_eq!(appeared.expires_at_ms, 121_000);

    assert!(
        sessions
            .transition(PresenceEvent::Appeared, "pc-test", 1_100)
            .is_none()
    );
    let gone = sessions
        .transition(PresenceEvent::Gone, "pc-test", 2_000)
        .unwrap();
    assert_eq!(gone.kind, CaptchaEventKind::Gone);
    assert_eq!(gone.session_id, 1);
    assert_eq!(gone.expires_at_ms, 121_000);

    let next = sessions
        .transition(PresenceEvent::Appeared, "pc-test", 3_000)
        .unwrap();
    assert_eq!(next.session_id, 2);
    assert!(
        sessions
            .transition(PresenceEvent::Gone, "pc-test", 4_000)
            .is_some()
    );
    assert!(
        sessions
            .transition(PresenceEvent::Gone, "pc-test", 5_000)
            .is_none()
    );
}

#[test]
fn a_restarted_detector_never_reuses_a_session_id() {
    use super::session::SessionIds;

    let ids = SessionIds::starting_after(1_800_000_000_000);
    let mut first = CaptchaSessions::with_ids(ids.clone());
    let one = first
        .transition(PresenceEvent::Appeared, "pc-test", 1_000)
        .unwrap();
    drop(first);

    // Each detector restart builds new sessions; the hub and the phone remember ids they alerted.
    let mut second = CaptchaSessions::with_ids(ids.clone());
    let two = second
        .transition(PresenceEvent::Appeared, "pc-test", 2_000)
        .unwrap();

    assert!(one.session_id > 1_800_000_000_000);
    assert!(two.session_id > one.session_id);
}

#[test]
fn frame_ids_stay_within_the_phone_contract() {
    use super::session::FrameIds;

    let frames = FrameIds::default();
    assert_eq!(frames.next(), 1);
    assert_eq!(frames.clone().next(), 2);
}
