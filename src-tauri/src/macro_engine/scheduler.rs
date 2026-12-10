use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::sync::{mpsc, oneshot};

use crate::input::model::{InputBackend, InputError, InputState};

use super::model::{MacroAction, MacroDefinition, MacroState, RepeatMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacroAck {
    pub state: MacroState,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacroError {
    Input(InputError),
    QueueCapacity { capacity: usize, actions: usize },
    Timeout,
    Faulted,
    SchedulerStopped,
}

impl std::fmt::Display for MacroError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input(error) => error.fmt(f),
            Self::QueueCapacity { capacity, actions } => write!(
                f,
                "macro has {actions} actions, exceeding queue capacity {capacity}"
            ),
            Self::Timeout => write!(f, "timed out waiting for macro neutralization"),
            Self::Faulted => write!(f, "macro is faulted"),
            Self::SchedulerStopped => write!(f, "macro scheduler stopped"),
        }
    }
}

impl std::error::Error for MacroError {}

impl From<InputError> for MacroError {
    fn from(error: InputError) -> Self {
        Self::Input(error)
    }
}

pub(crate) type Responder = oneshot::Sender<Result<MacroAck, MacroError>>;

pub(crate) enum Command {
    Start(Responder),
    Pause(Responder),
    Resume(Responder),
    Shutdown(Option<Responder>),
}

#[derive(Debug)]
struct ScheduledAction {
    generation: u64,
    action: MacroAction,
}

#[derive(Debug)]
struct ActionQueue {
    capacity: usize,
    actions: VecDeque<ScheduledAction>,
}

impl ActionQueue {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            actions: VecDeque::with_capacity(capacity),
        }
    }

    fn load(&mut self, actions: &[MacroAction], generation: u64) -> Result<(), MacroError> {
        if actions.len() > self.capacity {
            return Err(MacroError::QueueCapacity {
                capacity: self.capacity,
                actions: actions.len(),
            });
        }
        self.actions.clear();
        self.actions.extend(
            actions
                .iter()
                .cloned()
                .map(|action| ScheduledAction { generation, action }),
        );
        Ok(())
    }

    fn dequeue(&mut self, generation: u64) -> Option<ScheduledAction> {
        while let Some(scheduled) = self.actions.pop_front() {
            if scheduled.generation == generation {
                return Some(scheduled);
            }
        }
        None
    }

    fn clear(&mut self) {
        self.actions.clear();
    }
}

pub(crate) struct SchedulerHandle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub state: Arc<Mutex<MacroState>>,
    pub faulted: Arc<AtomicBool>,
}

pub(crate) fn spawn(
    definition: MacroDefinition,
    backend: Box<dyn InputBackend>,
    capacity: usize,
) -> SchedulerHandle {
    let (commands, receiver) = mpsc::unbounded_channel();
    let state = Arc::new(Mutex::new(MacroState::Stopped));
    let faulted = Arc::new(AtomicBool::new(false));
    let actor = Scheduler {
        definition,
        backend,
        input: InputState::default(),
        queue: ActionQueue::new(capacity),
        generation: 0,
        state: MacroState::Stopped,
        shared_state: state.clone(),
        faulted: faulted.clone(),
        receiver,
    };
    tokio::spawn(actor.run());
    SchedulerHandle {
        commands,
        state,
        faulted,
    }
}

struct Scheduler {
    definition: MacroDefinition,
    backend: Box<dyn InputBackend>,
    input: InputState,
    queue: ActionQueue,
    generation: u64,
    state: MacroState,
    shared_state: Arc<Mutex<MacroState>>,
    faulted: Arc<AtomicBool>,
    receiver: mpsc::UnboundedReceiver<Command>,
}

impl Scheduler {
    async fn run(mut self) {
        loop {
            if self.faulted.load(Ordering::Acquire) && self.state != MacroState::Faulted {
                self.fault(MacroError::Faulted);
            }

            match self.receiver.try_recv() {
                Ok(command) => {
                    if self.handle_command(command) {
                        break;
                    }
                    continue;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.shutdown(None);
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => {}
            }

            if self.state != MacroState::Running {
                match self.receiver.recv().await {
                    Some(command) => {
                        if self.handle_command(command) {
                            break;
                        }
                    }
                    None => {
                        self.shutdown(None);
                        break;
                    }
                }
                continue;
            }

            tokio::task::yield_now().await;

            let Some(scheduled) = self.queue.dequeue(self.generation) else {
                if self.definition.repeat == RepeatMode::Loop && !self.definition.actions.is_empty()
                {
                    if let Err(error) = self.queue.load(&self.definition.actions, self.generation) {
                        self.fault(error);
                    }
                } else {
                    self.finish();
                }
                continue;
            };

            if scheduled.generation != self.generation
                || self.state != MacroState::Running
                || self.faulted.load(Ordering::Acquire)
            {
                continue;
            }

            if let MacroAction::Delay { duration_ms } = scheduled.action {
                if self.wait_delay(duration_ms).await {
                    break;
                }
                continue;
            }

            match self.target_matches() {
                Ok(true) => {}
                Ok(false) => {
                    self.stop_after_target_loss();
                    continue;
                }
                Err(error) => {
                    self.fault(error.into());
                    continue;
                }
            }

            if scheduled.generation != self.generation
                || self.state != MacroState::Running
                || self.faulted.load(Ordering::Acquire)
            {
                continue;
            }

            if let Err(error) = self.execute(scheduled.action) {
                self.fault(error.into());
            }
            tokio::task::yield_now().await;
        }
    }

    async fn wait_delay(&mut self, duration_ms: u64) -> bool {
        let sleep = tokio::time::sleep(Duration::from_millis(duration_ms));
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                biased;
                command = self.receiver.recv() => {
                    match command {
                        Some(command @ (Command::Start(_) | Command::Resume(_))) => {
                            self.handle_command(command);
                            if self.state != MacroState::Running
                                || self.faulted.load(Ordering::Acquire)
                            {
                                return false;
                            }
                        }
                        Some(command) => return self.handle_command(command),
                        None => {
                            self.shutdown(None);
                            return true;
                        }
                    }
                }
                () = &mut sleep => return false,
            }
        }
    }

    fn handle_command(&mut self, command: Command) -> bool {
        match command {
            Command::Start(responder) => {
                let result = self.start(true);
                let _ = responder.send(result);
            }
            Command::Resume(responder) => {
                let result = self.start(false);
                let _ = responder.send(result);
            }
            Command::Pause(responder) => {
                let result = self.pause();
                let _ = responder.send(result);
            }
            Command::Shutdown(responder) => {
                self.shutdown(responder);
                return true;
            }
        }
        false
    }

    fn start(&mut self, allow_stopped: bool) -> Result<MacroAck, MacroError> {
        self.check_fault()?;
        match self.state {
            MacroState::Running => return Ok(self.ack()),
            MacroState::Stopped if !allow_stopped => return Ok(self.ack()),
            MacroState::Stopped | MacroState::Paused => {}
            MacroState::PausePending => return Ok(self.ack()),
            MacroState::Faulted => return Err(MacroError::Faulted),
        }

        self.backend.health().map_err(MacroError::Input)?;
        if !self.target_matches().map_err(MacroError::Input)? {
            self.queue.clear();
            self.set_state(MacroState::Stopped);
            return Ok(self.ack());
        }

        self.generation = self.generation.saturating_add(1);
        self.queue.load(&self.definition.actions, self.generation)?;
        self.set_state(MacroState::Running);
        Ok(self.ack())
    }

    fn pause(&mut self) -> Result<MacroAck, MacroError> {
        self.check_fault()?;
        match self.state {
            MacroState::Stopped | MacroState::Paused => return Ok(self.ack()),
            MacroState::Faulted => return Err(MacroError::Faulted),
            MacroState::Running | MacroState::PausePending => {}
        }

        self.set_state(MacroState::PausePending);
        self.generation = self.generation.saturating_add(1);
        self.queue.clear();
        if let Err(error) = self.release_all() {
            self.fault(error.into());
            return Err(MacroError::Faulted);
        }
        if self.faulted.load(Ordering::Acquire) {
            self.set_state(MacroState::Faulted);
            return Err(MacroError::Faulted);
        }
        self.set_state(MacroState::Paused);
        Ok(self.ack())
    }

    fn shutdown(&mut self, responder: Option<Responder>) {
        self.generation = self.generation.saturating_add(1);
        self.queue.clear();
        let was_faulted = self.state == MacroState::Faulted || self.faulted.load(Ordering::Acquire);
        let result = match self.release_all() {
            Ok(()) if was_faulted || self.faulted.load(Ordering::Acquire) => {
                self.set_state(MacroState::Faulted);
                Err(MacroError::Faulted)
            }
            Ok(()) => {
                self.set_state(MacroState::Stopped);
                Ok(self.ack())
            }
            Err(error) => {
                self.fault(error.into());
                Err(MacroError::Faulted)
            }
        };
        if let Some(responder) = responder {
            let _ = responder.send(result);
        }
    }

    fn finish(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.queue.clear();
        match self.release_all() {
            Ok(()) if !self.faulted.load(Ordering::Acquire) => self.set_state(MacroState::Stopped),
            Ok(()) => self.set_state(MacroState::Faulted),
            Err(error) => self.fault(error.into()),
        }
    }

    fn stop_after_target_loss(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.queue.clear();
        match self.release_all() {
            Ok(()) if !self.faulted.load(Ordering::Acquire) => self.set_state(MacroState::Stopped),
            Ok(()) => self.set_state(MacroState::Faulted),
            Err(error) => self.fault(error.into()),
        }
    }

    fn fault(&mut self, _error: MacroError) {
        self.faulted.store(true, Ordering::Release);
        self.generation = self.generation.saturating_add(1);
        self.queue.clear();
        let _ = self.release_all();
        self.set_state(MacroState::Faulted);
    }

    fn release_all(&mut self) -> Result<(), InputError> {
        let result = self.backend.release_all();
        if result.is_ok() {
            self.input.release_all();
        }
        result
    }

    fn execute(&mut self, action: MacroAction) -> Result<(), InputError> {
        match action {
            MacroAction::Key { key, pressed: true } => {
                if self.input.key_down(key) {
                    self.backend.key_down(key)?;
                }
            }
            MacroAction::Key {
                key,
                pressed: false,
            } => {
                if self.input.key_pressed(key) {
                    let result = self.backend.key_up(key);
                    self.input.complete_key_up(key, result.is_ok());
                    result?;
                }
            }
            MacroAction::MouseButton {
                button,
                pressed: true,
            } => {
                if self.input.mouse_down(button) {
                    self.backend.mouse_down(button)?;
                }
            }
            MacroAction::MouseButton {
                button,
                pressed: false,
            } => {
                if self.input.mouse_pressed(button) {
                    let result = self.backend.mouse_up(button);
                    self.input.complete_mouse_up(button, result.is_ok());
                    result?;
                }
            }
            MacroAction::MouseMove { x, y, relative } => {
                self.backend.mouse_move(x, y, relative)?;
            }
            MacroAction::Delay { .. } => unreachable!("delays are handled by the scheduler"),
        }
        Ok(())
    }

    fn target_matches(&mut self) -> Result<bool, InputError> {
        let Some(target) = self.definition.target_window.as_deref() else {
            return Ok(true);
        };
        let foreground = self.backend.foreground_window_title()?;
        Ok(foreground.is_some_and(|title| title.to_lowercase().contains(&target.to_lowercase())))
    }

    fn check_fault(&mut self) -> Result<(), MacroError> {
        if self.state == MacroState::Faulted {
            return Err(MacroError::Faulted);
        }
        if self.faulted.load(Ordering::Acquire) {
            self.fault(MacroError::Faulted);
            return Err(MacroError::Faulted);
        }
        Ok(())
    }

    fn ack(&self) -> MacroAck {
        MacroAck {
            state: self.state,
            generation: self.generation,
        }
    }

    fn set_state(&mut self, state: MacroState) {
        self.state = state;
        let mut shared = self
            .shared_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *shared = state;
    }
}
