use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{
    player::{AlertAudio, AudioOutput},
    repeater::RepeatSchedule,
};
use crate::{
    captcha::session::{CaptchaEvent, CaptchaEventKind},
    config::model::AudioConfig,
};

#[derive(Default)]
struct RecordingOutput {
    plays: Arc<Mutex<Vec<(PathBuf, u32)>>>,
    stops: Arc<Mutex<usize>>,
}

impl AudioOutput for RecordingOutput {
    fn play(&mut self, path: &Path, volume: u32) -> Result<(), super::player::AudioError> {
        self.plays.lock().unwrap().push((path.to_owned(), volume));
        Ok(())
    }

    fn stop(&mut self) -> Result<(), super::player::AudioError> {
        *self.stops.lock().unwrap() += 1;
        Ok(())
    }
}

struct FlakyOutput {
    attempts: Arc<Mutex<usize>>,
}

impl AudioOutput for FlakyOutput {
    fn play(&mut self, _path: &Path, _volume: u32) -> Result<(), super::player::AudioError> {
        let mut attempts = self.attempts.lock().unwrap();
        *attempts += 1;
        if *attempts == 1 {
            Err(super::player::AudioError::Output("transient".to_owned()))
        } else {
            Ok(())
        }
    }

    fn stop(&mut self) -> Result<(), super::player::AudioError> {
        Ok(())
    }
}

#[test]
fn transient_play_failure_can_retry_in_the_same_session() {
    let attempts = Arc::new(Mutex::new(0));
    let output = FlakyOutput {
        attempts: attempts.clone(),
    };
    let mut audio = AlertAudio::new(AudioConfig::default(), default_sound(), Box::new(output));

    assert!(audio.on_event(&event(CaptchaEventKind::Appeared)).is_err());
    audio.on_event(&event(CaptchaEventKind::Appeared)).unwrap();

    assert_eq!(*attempts.lock().unwrap(), 2);
}

fn event(kind: CaptchaEventKind) -> CaptchaEvent {
    CaptchaEvent {
        kind,
        session_id: 7,
        host_name: "pc-test".to_owned(),
        occurred_at_ms: 1_000,
        expires_at_ms: 121_000,
    }
}

fn default_sound() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/alert.wav")
}

#[test]
fn appeared_plays_once_and_gone_stops() {
    let plays = Arc::new(Mutex::new(Vec::new()));
    let stops = Arc::new(Mutex::new(0));
    let output = RecordingOutput {
        plays: plays.clone(),
        stops: stops.clone(),
    };
    let mut audio = AlertAudio::new(AudioConfig::default(), default_sound(), Box::new(output));

    audio.on_event(&event(CaptchaEventKind::Appeared)).unwrap();
    audio.on_event(&event(CaptchaEventKind::Appeared)).unwrap();
    audio.on_event(&event(CaptchaEventKind::Gone)).unwrap();

    assert_eq!(plays.lock().unwrap().as_slice(), &[(default_sound(), 100)]);
    assert_eq!(*stops.lock().unwrap(), 1);
}

#[test]
fn test_uses_selected_file_and_volume() {
    let plays = Arc::new(Mutex::new(Vec::new()));
    let output = RecordingOutput {
        plays: plays.clone(),
        stops: Arc::default(),
    };
    let config = AudioConfig {
        sound_file: Some(default_sound().to_string_lossy().into_owned()),
        volume: 35,
        ..AudioConfig::default()
    };
    let audio = AlertAudio::new(config, default_sound(), Box::new(output));

    audio.test().unwrap();

    assert_eq!(plays.lock().unwrap().as_slice(), &[(default_sound(), 35)]);
}

#[test]
fn invalid_volume_and_missing_file_are_recoverable_errors() {
    let output = RecordingOutput::default();
    let mut audio = AlertAudio::new(AudioConfig::default(), default_sound(), Box::new(output));

    assert!(audio.set_volume(101).is_err());

    let config = AudioConfig {
        sound_file: Some("/definitely/missing/alert.wav".to_owned()),
        ..AudioConfig::default()
    };
    let missing = AlertAudio::new(
        config,
        default_sound(),
        Box::new(RecordingOutput::default()),
    );
    assert!(missing.test().is_err());
}

#[test]
fn repeat_schedule_uses_ten_seconds_and_supports_disabled_repetition() {
    let mut schedule = RepeatSchedule::new(10);
    schedule.start(1_000);
    assert!(!schedule.due(10_999));
    assert!(schedule.due(11_000));
    assert!(!schedule.due(11_001));

    let mut disabled = RepeatSchedule::new(0);
    disabled.start(1_000);
    assert!(!disabled.due(999_000));
}
