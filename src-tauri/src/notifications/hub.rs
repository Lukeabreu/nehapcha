use std::{
    collections::{HashSet, VecDeque},
    panic::AssertUnwindSafe,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use futures::FutureExt;
use tokio::{runtime::Handle, sync::Notify, time::timeout};

use super::{Alert, ChannelHealth, Clock, HealthStatus, Notifier, NotifyError, SystemClock};
use crate::captcha::session::CaptchaEvent;

pub const QUEUE_CAPACITY: usize = 8;
/// A guard against a notifier that never answers; every real channel gives up well before it.
const MAX_DELIVERY: Duration = Duration::from_secs(125);
const MIN_DELIVERY: Duration = Duration::from_secs(1);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
const SEEN_SESSIONS: usize = 64;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct ChannelState {
    queue: Mutex<VecDeque<Alert>>,
    wake: Notify,
    closed: AtomicBool,
    dropped: AtomicU64,
    overflowed: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl ChannelState {
    fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::with_capacity(QUEUE_CAPACITY)),
            wake: Notify::new(),
            closed: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            overflowed: AtomicBool::new(false),
            last_error: Mutex::new(None),
        }
    }

    fn push(&self, alert: Alert) {
        {
            let mut queue = lock(&self.queue);
            if queue.len() >= QUEUE_CAPACITY {
                queue.pop_front();
                self.dropped.fetch_add(1, Ordering::Relaxed);
                self.overflowed.store(true, Ordering::Relaxed);
            }
            queue.push_back(alert);
        }
        self.wake.notify_one();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    fn record(&self, outcome: &Result<(), NotifyError>) {
        match outcome {
            Ok(()) => {
                *lock(&self.last_error) = None;
                self.overflowed.store(false, Ordering::Relaxed);
            }
            Err(error) => *lock(&self.last_error) = Some(error.message().to_owned()),
        }
    }
}

struct Channel {
    name: String,
    notifier: Arc<dyn Notifier>,
    state: Arc<ChannelState>,
}

/// Remembers the last sessions that were alerted so a repeated `appeared` stays silent.
#[derive(Default)]
struct SeenSessions {
    order: VecDeque<u64>,
    ids: HashSet<u64>,
}

impl SeenSessions {
    fn first_time(&mut self, session_id: u64) -> bool {
        if !self.ids.insert(session_id) {
            return false;
        }
        self.order.push_back(session_id);
        if self.order.len() > SEEN_SESSIONS
            && let Some(oldest) = self.order.pop_front()
        {
            self.ids.remove(&oldest);
        }
        true
    }
}

/// Fans one captcha event out to every registered channel. Each channel has its own short queue
/// and delivery task, so a slow, stuck or failing channel delays no other.
pub struct NotificationHub {
    clock: Arc<dyn Clock>,
    handle: Handle,
    host_name: Mutex<String>,
    channels: Mutex<Vec<Channel>>,
    seen: Mutex<SeenSessions>,
}

impl NotificationHub {
    /// Must be called inside a Tokio runtime: delivery tasks are spawned on it.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_handle(clock, Handle::current())
    }

    pub fn with_handle(clock: Arc<dyn Clock>, handle: Handle) -> Self {
        Self {
            clock,
            handle,
            host_name: Mutex::new(default_host_name()),
            channels: Mutex::new(Vec::new()),
            seen: Mutex::new(SeenSessions::default()),
        }
    }

    pub fn system() -> Self {
        Self::new(Arc::new(SystemClock))
    }

    /// The name used in test alerts; real alerts carry the host of their event.
    pub fn set_host_name(&self, host_name: impl Into<String>) {
        *lock(&self.host_name) = host_name.into();
    }

    /// A channel registered under a name already in use replaces the previous one.
    pub fn register(&self, notifier: Arc<dyn Notifier>) {
        let state = Arc::new(ChannelState::new());
        let name = notifier.name().to_owned();
        self.handle.spawn(run_channel(
            Arc::clone(&notifier),
            Arc::clone(&state),
            Arc::clone(&self.clock),
        ));
        let previous = {
            let mut channels = lock(&self.channels);
            let channel = Channel {
                name: name.clone(),
                notifier,
                state,
            };
            match channels.iter_mut().find(|existing| existing.name == name) {
                Some(existing) => Some(std::mem::replace(existing, channel)),
                None => {
                    channels.push(channel);
                    None
                }
            }
        };
        if let Some(previous) = previous {
            previous.state.close();
        }
    }

    pub fn unregister(&self, channel_name: &str) {
        let removed = {
            let mut channels = lock(&self.channels);
            channels
                .iter()
                .position(|channel| channel.name == channel_name)
                .map(|index| channels.remove(index))
        };
        if let Some(removed) = removed {
            removed.state.close();
        }
    }

    /// Queues the alert for every channel and returns at once.
    pub fn publish(&self, event: &CaptchaEvent) {
        let Some(alert) = Alert::from_event(event) else {
            return;
        };
        if self.clock.now_ms() >= alert.expires_at_ms {
            return;
        }
        if !lock(&self.seen).first_time(alert.session_id) {
            return;
        }
        for channel in lock(&self.channels).iter() {
            channel.state.push(alert.clone());
        }
    }

    /// Sends a test alert to one channel right now, skipping its queue, and reports whether the
    /// channel's server took it. That says nothing about anyone having received it.
    pub async fn test(&self, channel_name: &str) -> Result<(), NotifyError> {
        let (notifier, state) = {
            let channels = lock(&self.channels);
            let channel = channels
                .iter()
                .find(|channel| channel.name == channel_name)
                .ok_or_else(|| NotifyError::new("unknown notification channel"))?;
            (Arc::clone(&channel.notifier), Arc::clone(&channel.state))
        };
        let alert = Alert::test(&lock(&self.host_name), self.clock.now_ms());
        let outcome = deliver(notifier.as_ref(), &alert, self.clock.as_ref()).await;
        state.record(&outcome);
        outcome
    }

    pub async fn health(&self) -> Vec<(String, ChannelHealth)> {
        let snapshot: Vec<_> = lock(&self.channels)
            .iter()
            .map(|channel| {
                (
                    channel.name.clone(),
                    Arc::clone(&channel.notifier),
                    Arc::clone(&channel.state),
                )
            })
            .collect();
        futures::future::join_all(
            snapshot
                .into_iter()
                .map(|(name, notifier, state)| async move {
                    let own = match timeout(HEALTH_TIMEOUT, notifier.health()).await {
                        Ok(health) => health,
                        Err(_) => {
                            ChannelHealth::error("the channel did not report its state in time")
                        }
                    };
                    (name, merge_health(own, &state))
                }),
        )
        .await
    }
}

impl Drop for NotificationHub {
    fn drop(&mut self) {
        for channel in lock(&self.channels).iter() {
            channel.state.close();
        }
    }
}

fn merge_health(mut health: ChannelHealth, state: &ChannelState) -> ChannelHealth {
    health.dropped_alerts = state.dropped.load(Ordering::Relaxed);
    let healthy = matches!(health.status, HealthStatus::Ok | HealthStatus::Degraded);
    if healthy && let Some(message) = lock(&state.last_error).clone() {
        health.status = HealthStatus::Error;
        health.message = Some(message);
    } else if health.status == HealthStatus::Ok && state.overflowed.load(Ordering::Relaxed) {
        health.status = HealthStatus::Degraded;
        health.message = Some("the queue was full and the oldest alert was dropped".to_owned());
    }
    health
}

async fn run_channel(notifier: Arc<dyn Notifier>, state: Arc<ChannelState>, clock: Arc<dyn Clock>) {
    loop {
        if state.closed.load(Ordering::Acquire) {
            return;
        }
        let next = lock(&state.queue).pop_front();
        let Some(alert) = next else {
            state.wake.notified().await;
            continue;
        };
        // The alert may have waited behind a slow delivery until its captcha was gone.
        if clock.now_ms() >= alert.expires_at_ms {
            continue;
        }
        let outcome = deliver(notifier.as_ref(), &alert, clock.as_ref()).await;
        state.record(&outcome);
    }
}

async fn deliver(
    notifier: &dyn Notifier,
    alert: &Alert,
    clock: &dyn Clock,
) -> Result<(), NotifyError> {
    let remaining = Duration::from_millis(alert.expires_at_ms.saturating_sub(clock.now_ms()));
    let limit = remaining.clamp(MIN_DELIVERY, MAX_DELIVERY);
    match timeout(
        limit,
        AssertUnwindSafe(notifier.notify(alert)).catch_unwind(),
    )
    .await
    {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) => Err(NotifyError::new("the channel failed unexpectedly")),
        Err(_) => Err(NotifyError::new("the channel did not answer in time")),
    }
}

fn default_host_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "this PC".to_owned())
}
