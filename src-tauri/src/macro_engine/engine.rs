use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::sync::{mpsc, oneshot};

use crate::input::model::InputBackend;

use super::{
    model::{MacroDefinition, MacroState},
    scheduler::{self, Command, MacroAck, MacroError, Responder},
};

const DEFAULT_ACTION_CAPACITY: usize = 1024;
const PAUSE_TIMEOUT: Duration = Duration::from_millis(500);
/// An actor that does not answer in this time is treated as unable to confirm a neutral input.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

/// Reads an engine's state without holding the engine itself.
#[derive(Clone)]
pub struct MacroStateReader {
    state: Arc<Mutex<MacroState>>,
    faulted: Arc<AtomicBool>,
}

impl MacroStateReader {
    pub fn get(&self) -> MacroState {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.faulted.load(Ordering::Acquire) {
            *state = MacroState::Faulted;
        }
        *state
    }
}

pub struct MacroEngine {
    definition: MacroDefinition,
    commands: mpsc::UnboundedSender<Command>,
    state: Arc<Mutex<MacroState>>,
    faulted: Arc<AtomicBool>,
}

impl MacroEngine {
    pub fn new(definition: MacroDefinition, backend: Box<dyn InputBackend>) -> Self {
        Self::with_capacity(definition, backend, DEFAULT_ACTION_CAPACITY)
            .expect("default macro action capacity must accept the definition")
    }

    pub fn with_capacity(
        definition: MacroDefinition,
        backend: Box<dyn InputBackend>,
        capacity: usize,
    ) -> Result<Self, MacroError> {
        if definition.actions.len() > capacity {
            return Err(MacroError::QueueCapacity {
                capacity,
                actions: definition.actions.len(),
            });
        }
        let handle = scheduler::spawn(definition.clone(), backend, capacity);
        Ok(Self {
            definition,
            commands: handle.commands,
            state: handle.state,
            faulted: handle.faulted,
        })
    }

    pub async fn start(&mut self) -> Result<MacroAck, MacroError> {
        self.request(Command::Start).await
    }

    pub async fn pause(&mut self) -> Result<MacroAck, MacroError> {
        let mut guard = PauseGuard::new(self.state.clone(), self.faulted.clone());
        let (responder, response) = oneshot::channel();
        self.commands
            .send(Command::Pause(responder))
            .map_err(|_| self.pause_channel_failure())?;
        let result = match tokio::time::timeout(PAUSE_TIMEOUT, response).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(self.pause_channel_failure()),
            Err(_) => {
                self.mark_faulted();
                Err(MacroError::Timeout)
            }
        };
        if result.is_ok() {
            guard.disarm();
        }
        result
    }

    pub async fn resume(&mut self) -> Result<MacroAck, MacroError> {
        self.request(Command::Resume).await
    }

    pub async fn shutdown(&mut self) -> Result<MacroAck, MacroError> {
        self.request(|responder| Command::Shutdown(Some(responder)))
            .await
    }

    pub async fn handle_hotkey(&mut self, hotkey: &str) -> Result<MacroAck, MacroError> {
        if hotkey != self.definition.hotkey {
            return Ok(MacroAck {
                state: self.state(),
                generation: 0,
            });
        }
        match self.state() {
            MacroState::Stopped => self.start().await,
            MacroState::Running => self.pause().await,
            MacroState::Paused => self.resume().await,
            MacroState::PausePending => Ok(MacroAck {
                state: MacroState::PausePending,
                generation: 0,
            }),
            MacroState::Faulted => Err(MacroError::Faulted),
        }
    }

    pub fn state(&self) -> MacroState {
        self.state_reader().get()
    }

    pub fn state_reader(&self) -> MacroStateReader {
        MacroStateReader {
            state: self.state.clone(),
            faulted: self.faulted.clone(),
        }
    }

    async fn request(
        &self,
        command: impl FnOnce(Responder) -> Command,
    ) -> Result<MacroAck, MacroError> {
        let (responder, response) = oneshot::channel();
        self.commands
            .send(command(responder))
            .map_err(|_| MacroError::SchedulerStopped)?;
        match tokio::time::timeout(REQUEST_TIMEOUT, response).await {
            Ok(answer) => answer.map_err(|_| MacroError::SchedulerStopped)?,
            Err(_) => {
                self.mark_faulted();
                Err(MacroError::Timeout)
            }
        }
    }

    fn pause_channel_failure(&self) -> MacroError {
        self.mark_faulted();
        MacroError::SchedulerStopped
    }

    fn mark_faulted(&self) {
        self.faulted.store(true, Ordering::Release);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *state = MacroState::Faulted;
    }
}

impl Drop for MacroEngine {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown(None));
    }
}

struct PauseGuard {
    state: Arc<Mutex<MacroState>>,
    faulted: Arc<AtomicBool>,
    armed: bool,
}

impl PauseGuard {
    fn new(state: Arc<Mutex<MacroState>>, faulted: Arc<AtomicBool>) -> Self {
        Self {
            state,
            faulted,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PauseGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.faulted.store(true, Ordering::Release);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *state = MacroState::Faulted;
    }
}

pub struct MobileInputGate;

impl MobileInputGate {
    pub fn typing_allowed(state: MacroState) -> bool {
        matches!(state, MacroState::Stopped | MacroState::Paused)
    }
}
