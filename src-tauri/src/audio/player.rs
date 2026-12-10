use std::{
    fmt,
    fs::File,
    io::{self, BufReader},
    path::{Path, PathBuf},
    sync::{Mutex, mpsc},
    thread::{self, JoinHandle},
};

use rodio::{Decoder, OutputStream, Sink};

use crate::{
    captcha::session::{CaptchaEvent, CaptchaEventKind},
    config::model::{AudioConfig, MAX_VOLUME},
};

use super::repeater::RepeatSchedule;

#[derive(Debug)]
pub enum AudioError {
    InvalidVolume(u32),
    MissingFile(PathBuf),
    Io(io::Error),
    Output(String),
    Decode(String),
    ThreadStopped,
    LockPoisoned,
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidVolume(volume) => {
                write!(f, "audio volume must be between 0 and 100, got {volume}")
            }
            Self::MissingFile(path) => write!(f, "audio file does not exist: {}", path.display()),
            Self::Io(error) => write!(f, "audio I/O error: {error}"),
            Self::Output(message) => write!(f, "audio output error: {message}"),
            Self::Decode(message) => write!(f, "audio decode error: {message}"),
            Self::ThreadStopped => write!(f, "audio output thread stopped"),
            Self::LockPoisoned => write!(f, "audio output lock poisoned"),
        }
    }
}

impl std::error::Error for AudioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for AudioError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub trait AudioOutput: Send {
    fn play(&mut self, path: &Path, volume: u32) -> Result<(), AudioError>;
    fn stop(&mut self) -> Result<(), AudioError>;
}

pub struct AlertAudio {
    volume: u32,
    sound_file: PathBuf,
    output: Mutex<Box<dyn AudioOutput>>,
    repeat: RepeatSchedule,
    active_session: Option<u64>,
}

impl AlertAudio {
    pub fn new(config: AudioConfig, default_sound: PathBuf, output: Box<dyn AudioOutput>) -> Self {
        let sound_file = config
            .sound_file
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or(default_sound);
        Self {
            volume: config.volume,
            sound_file,
            output: Mutex::new(output),
            repeat: RepeatSchedule::new(config.repeat_seconds),
            active_session: None,
        }
    }

    fn selected_file(&self) -> Result<PathBuf, AudioError> {
        if self.volume > MAX_VOLUME {
            return Err(AudioError::InvalidVolume(self.volume));
        }
        if !self.sound_file.is_file() {
            return Err(AudioError::MissingFile(self.sound_file.clone()));
        }
        Ok(self.sound_file.clone())
    }

    fn play(&self) -> Result<(), AudioError> {
        let path = self.selected_file()?;
        self.output
            .lock()
            .map_err(|_| AudioError::LockPoisoned)?
            .play(&path, self.volume)
    }

    pub fn set_volume(&mut self, volume: u32) -> Result<(), AudioError> {
        if volume > MAX_VOLUME {
            return Err(AudioError::InvalidVolume(volume));
        }
        self.volume = volume;
        Ok(())
    }

    pub fn on_event(&mut self, event: &CaptchaEvent) -> Result<(), AudioError> {
        match event.kind {
            CaptchaEventKind::Appeared => {
                if self.active_session.is_some() {
                    return Ok(());
                }
                self.play()?;
                self.active_session = Some(event.session_id);
                self.repeat.start(event.occurred_at_ms);
                Ok(())
            }
            CaptchaEventKind::Gone => {
                if self.active_session != Some(event.session_id) {
                    return Ok(());
                }
                let result = self
                    .output
                    .lock()
                    .map_err(|_| AudioError::LockPoisoned)?
                    .stop();
                self.active_session = None;
                self.repeat.stop();
                result
            }
        }
    }

    pub fn tick(&mut self, now_ms: u64) -> Result<(), AudioError> {
        if self.active_session.is_some()
            && self.repeat.due(now_ms)
            && let Err(error) = self.play()
        {
            self.repeat.retry_soon(now_ms);
            return Err(error);
        }
        Ok(())
    }

    /// Applies new settings in place, so an alert that is ringing keeps its session and repeat.
    pub fn reconfigure(
        &mut self,
        config: &AudioConfig,
        default_sound: PathBuf,
        now_ms: u64,
    ) -> Result<(), AudioError> {
        self.set_volume(config.volume)?;
        self.sound_file = config
            .sound_file
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or(default_sound);
        self.repeat.set_interval(config.repeat_seconds);
        if self.active_session.is_some() && !self.repeat.is_scheduled() {
            self.repeat.start(now_ms);
        }
        Ok(())
    }

    pub fn replace_output(&mut self, output: Box<dyn AudioOutput>) {
        *self
            .output
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = output;
    }

    pub fn test(&self) -> Result<(), AudioError> {
        self.play()
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        self.active_session = None;
        self.repeat.stop();
        self.output
            .lock()
            .map_err(|_| AudioError::LockPoisoned)?
            .stop()
    }
}

enum AudioCommand {
    Play {
        path: PathBuf,
        volume: u32,
        result: mpsc::Sender<Result<(), String>>,
    },
    Stop,
    Shutdown,
}

pub struct RodioAudio {
    sender: mpsc::Sender<AudioCommand>,
    thread: Option<JoinHandle<()>>,
}

impl RodioAudio {
    pub fn new() -> Result<Self, AudioError> {
        let (sender, receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("nehapcha-audio".to_owned())
            .spawn(move || {
                let Ok((_stream, handle)) = OutputStream::try_default() else {
                    let _ = ready_sender.send(Err("no default audio output".to_owned()));
                    return;
                };
                let _ = ready_sender.send(Ok(()));
                let mut sink: Option<Sink> = None;
                while let Ok(command) = receiver.recv() {
                    match command {
                        AudioCommand::Play {
                            path,
                            volume,
                            result,
                        } => {
                            if let Some(previous) = sink.take() {
                                previous.stop();
                            }
                            let played = (|| {
                                let file = File::open(path).map_err(|error| error.to_string())?;
                                let decoder = Decoder::new(BufReader::new(file))
                                    .map_err(|error| error.to_string())?;
                                let next =
                                    Sink::try_new(&handle).map_err(|error| error.to_string())?;
                                next.set_volume(volume as f32 / MAX_VOLUME as f32);
                                next.append(decoder);
                                next.play();
                                sink = Some(next);
                                Ok(())
                            })();
                            let _ = result.send(played);
                        }
                        AudioCommand::Stop => {
                            if let Some(previous) = sink.take() {
                                previous.stop();
                            }
                        }
                        AudioCommand::Shutdown => {
                            if let Some(previous) = sink.take() {
                                previous.stop();
                            }
                            break;
                        }
                    }
                }
            })
            .map_err(AudioError::Io)?;
        match ready_receiver.recv() {
            Ok(Ok(())) => Ok(Self {
                sender,
                thread: Some(thread),
            }),
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(AudioError::Output(message))
            }
            Err(_) => {
                let _ = thread.join();
                Err(AudioError::ThreadStopped)
            }
        }
    }
}

impl AudioOutput for RodioAudio {
    fn play(&mut self, path: &Path, volume: u32) -> Result<(), AudioError> {
        let (result, received) = mpsc::channel();
        self.sender
            .send(AudioCommand::Play {
                path: path.to_owned(),
                volume,
                result,
            })
            .map_err(|_| AudioError::ThreadStopped)?;
        received
            .recv()
            .map_err(|_| AudioError::ThreadStopped)?
            .map_err(AudioError::Output)
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        self.sender
            .send(AudioCommand::Stop)
            .map_err(|_| AudioError::ThreadStopped)
    }
}

impl Drop for RodioAudio {
    fn drop(&mut self) {
        let _ = self.sender.send(AudioCommand::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
