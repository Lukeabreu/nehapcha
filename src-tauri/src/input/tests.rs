use super::model::{InputState, Key, MouseButton};

#[test]
fn input_state_releases_every_pressed_key_and_button_once() {
    let mut state = InputState::default();
    state.key_down(Key::A);
    state.key_down(Key::A);
    state.mouse_down(MouseButton::Left);

    let released = state.release_all();

    assert_eq!(released.len(), 2);
    assert!(released.iter().any(|event| event == "key_up:A"));
    assert!(released.iter().any(|event| event == "mouse_up:Left"));
    assert!(state.is_neutral());
    assert!(state.release_all().is_empty());
}

#[test]
fn failed_key_up_keeps_the_key_tracked_for_neutralization() {
    let mut state = InputState::default();
    state.key_down(Key::A);

    assert!(!state.complete_key_up(Key::A, false));
    assert!(!state.is_neutral());
    assert!(state.release_all().iter().any(|event| event == "key_up:A"));

    state.key_down(Key::A);
    assert!(state.complete_key_up(Key::A, true));
    assert!(state.is_neutral());
}
