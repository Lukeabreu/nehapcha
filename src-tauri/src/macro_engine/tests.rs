use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use super::{
    engine::{MacroEngine, MobileInputGate},
    model::{MacroAction, MacroDefinition, MacroState, RepeatMode},
};
use crate::input::model::{InputBackend, InputError, Key, MouseButton};

#[derive(Default)]
struct FakeBackend {
    events: Arc<Mutex<Vec<String>>>,
    fail_release: bool,
    foreground: Option<String>,
    action_delay: Duration,
}

impl InputBackend for FakeBackend {
    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        std::thread::sleep(self.action_delay);
        self.events
            .lock()
            .unwrap()
            .push(format!("key_down:{key:?}"));
        Ok(())
    }

    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        self.events.lock().unwrap().push(format!("key_up:{key:?}"));
        Ok(())
    }

    fn mouse_down(&mut self, button: MouseButton) -> Result<(), InputError> {
        self.events
            .lock()
            .unwrap()
            .push(format!("mouse_down:{button:?}"));
        Ok(())
    }

    fn mouse_up(&mut self, button: MouseButton) -> Result<(), InputError> {
        self.events
            .lock()
            .unwrap()
            .push(format!("mouse_up:{button:?}"));
        Ok(())
    }

    fn mouse_move(&mut self, x: i32, y: i32, relative: bool) -> Result<(), InputError> {
        self.events
            .lock()
            .unwrap()
            .push(format!("move:{x},{y},{relative}"));
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), InputError> {
        self.events.lock().unwrap().push("release_all".to_owned());
        if self.fail_release {
            Err(InputError::Backend("release failed".to_owned()))
        } else {
            Ok(())
        }
    }

    fn health(&mut self) -> Result<(), InputError> {
        Ok(())
    }

    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        Ok(self.foreground.clone())
    }
}

fn definition(actions: Vec<MacroAction>) -> MacroDefinition {
    MacroDefinition {
        hotkey: "F10".to_owned(),
        actions,
        repeat: RepeatMode::Once,
        target_window: None,
    }
}

#[test]
fn default_macro_uses_f10() {
    let definition = MacroDefinition::default();
    assert_eq!(definition.hotkey, "F10");
    assert!(definition.actions.is_empty());
}

#[test]
fn typing_is_allowed_only_when_scheduler_is_safe() {
    assert!(MobileInputGate::typing_allowed(MacroState::Stopped));
    assert!(MobileInputGate::typing_allowed(MacroState::Paused));
    assert!(!MobileInputGate::typing_allowed(MacroState::Running));
    assert!(!MobileInputGate::typing_allowed(MacroState::PausePending));
    assert!(!MobileInputGate::typing_allowed(MacroState::Faulted));
}

#[tokio::test]
async fn f10_toggles_running_and_pause() {
    let backend = FakeBackend::default();
    let mut engine = MacroEngine::new(
        definition(vec![MacroAction::Delay {
            duration_ms: 60_000,
        }]),
        Box::new(backend),
    );

    engine.handle_hotkey("F11").await.unwrap();
    assert_eq!(engine.state(), MacroState::Stopped);
    engine.handle_hotkey("F10").await.unwrap();
    assert_eq!(engine.state(), MacroState::Running);
    engine.handle_hotkey("F10").await.unwrap();
    assert_eq!(engine.state(), MacroState::Paused);
}

#[tokio::test]
async fn pause_cancels_delay_and_releases_input_before_ack() {
    let backend = FakeBackend::default();
    let events = backend.events.clone();
    let mut engine = MacroEngine::new(
        definition(vec![
            MacroAction::Key {
                key: Key::A,
                pressed: true,
            },
            MacroAction::Delay {
                duration_ms: 60_000,
            },
            MacroAction::Key {
                key: Key::A,
                pressed: false,
            },
        ]),
        Box::new(backend),
    );
    engine.start().await.unwrap();

    let ack = tokio::time::timeout(Duration::from_secs(1), engine.pause())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(ack.state, MacroState::Paused);
    assert!(MobileInputGate::typing_allowed(engine.state()));
    assert_eq!(events.lock().unwrap().last().unwrap(), "release_all");
    let recorded = events.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(events.lock().unwrap().len(), recorded);
}

#[tokio::test]
async fn pause_generations_increase_and_resume_is_explicit() {
    let backend = FakeBackend::default();
    let mut engine = MacroEngine::new(
        definition(vec![MacroAction::Delay {
            duration_ms: 60_000,
        }]),
        Box::new(backend),
    );
    engine.start().await.unwrap();
    let first = engine.pause().await.unwrap();
    assert_eq!(engine.state(), MacroState::Paused);

    engine.resume().await.unwrap();
    assert_eq!(engine.state(), MacroState::Running);
    let second = engine.pause().await.unwrap();
    assert!(second.generation > first.generation);
}

#[tokio::test]
async fn timeout_before_actor_pause_still_neutralizes_pressed_input() {
    let backend = FakeBackend {
        action_delay: Duration::from_millis(50),
        ..FakeBackend::default()
    };
    let events = backend.events.clone();
    let mut engine = MacroEngine::new(
        definition(vec![
            MacroAction::Key {
                key: Key::A,
                pressed: true,
            },
            MacroAction::Delay {
                duration_ms: 60_000,
            },
        ]),
        Box::new(backend),
    );
    engine.start().await.unwrap();

    assert!(
        tokio::time::timeout(Duration::from_millis(10), engine.pause())
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(engine.state(), MacroState::Faulted);
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event == "release_all")
    );
}

#[tokio::test]
async fn duplicate_start_does_not_cancel_active_delay() {
    let backend = FakeBackend::default();
    let events = backend.events.clone();
    let mut engine = MacroEngine::new(
        definition(vec![
            MacroAction::Delay { duration_ms: 200 },
            MacroAction::Key {
                key: Key::A,
                pressed: true,
            },
        ]),
        Box::new(backend),
    );
    engine.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(25)).await;
    engine.start().await.unwrap();

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event == "key_down:A")
    );
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event == "key_down:A")
    );
}

#[tokio::test]
async fn release_failure_faults_and_blocks_typing() {
    let backend = FakeBackend {
        fail_release: true,
        ..FakeBackend::default()
    };
    let mut engine = MacroEngine::new(
        definition(vec![MacroAction::Delay {
            duration_ms: 60_000,
        }]),
        Box::new(backend),
    );
    engine.start().await.unwrap();

    assert!(engine.pause().await.is_err());
    assert_eq!(engine.state(), MacroState::Faulted);
    assert!(!MobileInputGate::typing_allowed(engine.state()));
}

#[tokio::test]
async fn target_window_mismatch_emits_no_input() {
    let backend = FakeBackend {
        foreground: Some("Other Application".to_owned()),
        ..FakeBackend::default()
    };
    let events = backend.events.clone();
    let mut engine = MacroEngine::new(
        MacroDefinition {
            target_window: Some("AION2".to_owned()),
            ..definition(vec![MacroAction::Key {
                key: Key::A,
                pressed: true,
            }])
        },
        Box::new(backend),
    );

    assert_eq!(
        engine.start().await,
        Err(crate::macro_engine::scheduler::MacroError::TargetNotFocused)
    );

    assert_eq!(engine.state(), MacroState::Stopped);
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stress_one_hundred_pauses_in_one_engine() {
    let backend = FakeBackend::default();
    let events = backend.events.clone();
    let mut engine = MacroEngine::new(
        definition(vec![MacroAction::Delay {
            duration_ms: 60_000,
        }]),
        Box::new(backend),
    );
    let mut previous_generation = 0;

    for iteration in 0..100 {
        if iteration == 0 {
            engine.start().await.unwrap();
        } else {
            engine.resume().await.unwrap();
        }
        let ack = tokio::time::timeout(Duration::from_secs(1), engine.pause())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ack.state, MacroState::Paused);
        assert!(ack.generation > previous_generation);
        previous_generation = ack.generation;
    }

    let recorded = events.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(events.lock().unwrap().len(), recorded);
}

#[test]
fn action_queue_is_bounded() {
    let result = MacroEngine::with_capacity(
        definition(vec![
            MacroAction::Delay { duration_ms: 1 },
            MacroAction::Delay { duration_ms: 1 },
            MacroAction::Delay { duration_ms: 1 },
        ]),
        Box::new(FakeBackend::default()),
        2,
    );

    assert!(result.is_err());
}

#[tokio::test]
async fn stopping_a_faulted_macro_recovers_once_input_is_released() {
    let backend = FakeBackend {
        action_delay: Duration::from_millis(50),
        ..FakeBackend::default()
    };
    let mut engine = MacroEngine::new(
        definition(vec![
            MacroAction::Key {
                key: Key::A,
                pressed: true,
            },
            MacroAction::Delay {
                duration_ms: 60_000,
            },
        ]),
        Box::new(backend),
    );
    engine.start().await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(10), engine.pause())
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(engine.state(), MacroState::Faulted);

    assert!(engine.shutdown().await.is_ok());
    assert_eq!(engine.state(), MacroState::Stopped);
    assert!(MobileInputGate::typing_allowed(engine.state()));
}

#[tokio::test]
async fn stopping_stays_faulted_while_input_cannot_be_released() {
    let backend = FakeBackend {
        fail_release: true,
        ..FakeBackend::default()
    };
    let mut engine = MacroEngine::new(
        definition(vec![MacroAction::Delay {
            duration_ms: 60_000,
        }]),
        Box::new(backend),
    );
    engine.start().await.unwrap();
    assert!(engine.pause().await.is_err());

    assert!(engine.shutdown().await.is_err());
    assert_eq!(engine.state(), MacroState::Faulted);
    assert!(!MobileInputGate::typing_allowed(engine.state()));
}
