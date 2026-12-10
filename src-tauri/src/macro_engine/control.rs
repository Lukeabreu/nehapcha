//! The macro and the input the phone types with, owned by the app rather than by the mobile
//! server, so the macro, the hotkey and the captcha pause work even when the server is down.

use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use crate::input::model::InputBackend;

use super::{
    engine::{MacroEngine, MacroStateReader},
    model::MacroState,
    scheduler::{MacroAck, MacroError},
};

pub type SharedInput = Arc<Mutex<Box<dyn InputBackend>>>;

/// A macro request. Desktop, hotkey and phone go through the same gate, so a start never races
/// a phone command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroCommand {
    Start,
    Pause,
    Resume,
    /// What the hotkey does: start when stopped, pause when running, resume when paused.
    Toggle,
}

pub struct MacroControl {
    gate: Mutex<()>,
    engine: Mutex<MacroEngine>,
    reader: RwLock<MacroStateReader>,
    input: RwLock<Option<SharedInput>>,
}

impl MacroControl {
    pub fn new(engine: MacroEngine, input: Option<Box<dyn InputBackend>>) -> Self {
        Self::with_shared_input(engine, input.map(|input| Arc::new(Mutex::new(input))))
    }

    pub fn with_shared_input(engine: MacroEngine, input: Option<SharedInput>) -> Self {
        Self {
            gate: Mutex::new(()),
            reader: RwLock::new(engine.state_reader()),
            engine: Mutex::new(engine),
            input: RwLock::new(input),
        }
    }

    /// Never waits on the engine, so a slow pause cannot freeze a reader.
    pub fn state(&self) -> MacroState {
        read(&self.reader).get()
    }

    /// Held across a whole macro change or phone command.
    pub fn lock_gate(&self) -> MutexGuard<'_, ()> {
        lock(&self.gate)
    }

    /// The input phone commands are typed with.
    pub fn input(&self) -> Option<SharedInput> {
        read(&self.input).clone()
    }

    /// Blocking; call it from a blocking thread of the runtime, with the gate held.
    #[allow(clippy::await_holding_lock)]
    pub fn run_locked(&self, command: MacroCommand) -> Result<MacroAck, MacroError> {
        let state = self.state();
        let command = match command {
            MacroCommand::Toggle => match state {
                MacroState::Stopped => MacroCommand::Start,
                MacroState::Running => MacroCommand::Pause,
                MacroState::Paused => MacroCommand::Resume,
                MacroState::PausePending | MacroState::Faulted => return Err(MacroError::Faulted),
            },
            other => other,
        };
        if matches!(command, MacroCommand::Start | MacroCommand::Resume)
            && matches!(state, MacroState::Stopped | MacroState::Paused)
            && let Some(input) = self.input()
        {
            lock(&input).release_all()?;
        }
        tokio::runtime::Handle::current().block_on(async {
            let mut engine = lock(&self.engine);
            match command {
                MacroCommand::Start => engine.start().await,
                MacroCommand::Pause => engine.pause().await,
                MacroCommand::Resume | MacroCommand::Toggle => engine.resume().await,
            }
        })
    }

    /// Blocking, with the gate held. The current engine is shut down first; if that cannot
    /// confirm the input was released, it stays in place and the error is returned.
    #[allow(clippy::await_holding_lock)]
    pub fn replace_locked(
        &self,
        replacement: MacroEngine,
        input: Option<SharedInput>,
    ) -> Result<(), MacroError> {
        let mut current = lock(&self.engine);
        tokio::runtime::Handle::current().block_on(current.shutdown())?;
        *write(&self.reader) = replacement.state_reader();
        *current = replacement;
        if let Some(input) = input {
            *write(&self.input) = Some(input);
        }
        Ok(())
    }

    pub async fn command(self: &Arc<Self>, command: MacroCommand) -> Result<MacroAck, MacroError> {
        let control = self.clone();
        tokio::task::spawn_blocking(move || {
            let _gate = control.lock_gate();
            control.run_locked(command)
        })
        .await
        .map_err(|_| MacroError::SchedulerStopped)?
    }

    /// `input`, when given, also replaces the input phone commands use.
    pub async fn replace(
        self: &Arc<Self>,
        replacement: MacroEngine,
        input: Option<SharedInput>,
    ) -> Result<(), MacroError> {
        let control = self.clone();
        tokio::task::spawn_blocking(move || {
            let _gate = control.lock_gate();
            control.replace_locked(replacement, input)
        })
        .await
        .map_err(|_| MacroError::SchedulerStopped)?
    }
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
