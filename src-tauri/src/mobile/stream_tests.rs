use serde_json::json;

use super::{
    relay::{RelayGuard, RelayStatus},
    stream::{FrameDedup, LatestFrameQueue},
};
use crate::macro_engine::model::MacroState;

#[test]
fn latest_frame_queue_never_drops_control_and_preserves_appearance() {
    let mut queue = LatestFrameQueue::default();
    queue.push_control(json!({"type": "result", "status": "sent"}));
    queue.push_frame(
        json!({"type": "captcha", "event": "appeared", "session_id": 4, "frame_id": 10}),
    );
    queue.push_frame(
        json!({"type": "captcha", "event": "updated", "session_id": 4, "frame_id": 11}),
    );
    queue.push_frame(
        json!({"type": "captcha", "event": "updated", "session_id": 4, "frame_id": 12}),
    );

    assert_eq!(queue.pending_frames(), 1);
    assert_eq!(queue.pop_control().unwrap()["status"], "sent");
    let frame = queue.pop_frame().unwrap();
    assert_eq!(frame["event"], "appeared");
    assert_eq!(frame["frame_id"], 12);
    assert!(queue.pop_frame().is_none());
}

#[test]
fn frame_dedup_uses_content_hash_not_pixel_comparison() {
    let mut dedup = FrameDedup::default();
    assert!(dedup.should_send(&[1, 2, 3]));
    assert!(!dedup.should_send(&[1, 2, 3]));
    assert!(dedup.should_send(&[1, 2, 4]));
}

#[test]
fn relay_guard_rejects_stale_unsafe_or_unfocused_commands() {
    assert_eq!(
        RelayGuard::new(1, 31, MacroState::Paused, false, true).validate(1, 31),
        Err(RelayStatus::StreamOff)
    );
    assert_eq!(
        RelayGuard::new(2, 32, MacroState::Paused, true, true).validate(1, 31),
        Err(RelayStatus::Stale)
    );
    assert_eq!(
        RelayGuard::new(1, 31, MacroState::Running, true, true).validate(1, 31),
        Err(RelayStatus::MacroOff)
    );
    assert_eq!(
        RelayGuard::new(1, 31, MacroState::Paused, true, false).validate(1, 31),
        Err(RelayStatus::NotFocused)
    );
    assert_eq!(
        RelayGuard::new(1, 31, MacroState::Faulted, true, true).validate(1, 31),
        Err(RelayStatus::MacroOff)
    );
}

#[test]
fn relay_guard_accepts_current_frame_with_stopped_or_paused_macro() {
    assert!(
        RelayGuard::new(1, 31, MacroState::Stopped, true, true)
            .validate(1, 31)
            .is_ok()
    );
    assert!(
        RelayGuard::new(1, 31, MacroState::Paused, true, true)
            .validate(1, 31)
            .is_ok()
    );
}
