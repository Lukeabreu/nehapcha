use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::Value;
use tokio::{
    sync::{Notify, mpsc, watch},
    task::JoinHandle,
    time::Instant,
};

use super::{
    stream::{LatestFrameQueue, PendingFrame},
    webrtc_protocol::{
        CONTROL_LABEL, FRAMES_LABEL, FrameHeader, FrameKind, SignalingMessage, WebRtcErrorReason,
        encode_frame, webrtc_error_message, webrtc_ice_message, webrtc_offer_message,
    },
    webrtc_transport::{
        FrameSend, PeerEvent, PeerEvents, PeerRole, PeerSettings, PeerState, PeerTransport, RtcPeer,
    },
};

/// Size every SCTP implementation accepts when the peer has not said otherwise (RFC 8841).
pub const DEFAULT_MAX_MESSAGE: usize = 65_536;
const CONGESTION_RECHECK: Duration = Duration::from_millis(50);
const MAX_EARLY_CONTROL: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebRtcConfig {
    pub open_timeout: Duration,
    pub disconnect_grace: Duration,
    pub include_loopback: bool,
    pub retry_base: Duration,
    pub retry_max: Duration,
    pub frame_buffer_limit: usize,
}

impl Default for WebRtcConfig {
    fn default() -> Self {
        Self {
            open_timeout: Duration::from_secs(3),
            disconnect_grace: Duration::from_secs(5),
            include_loopback: false,
            retry_base: Duration::from_secs(3),
            retry_max: Duration::from_secs(30),
            frame_buffer_limit: 64 * 1024,
        }
    }
}

impl WebRtcConfig {
    /// Delay before the next PeerConnection after `failures` consecutive failures:
    /// immediate, then `retry_base` doubling up to `retry_max`.
    pub fn retry_delay(&self, failures: u32) -> Duration {
        if failures <= 1 {
            return Duration::ZERO;
        }
        let factor = 1_u32.checked_shl(failures - 2).unwrap_or(u32::MAX);
        self.retry_base
            .checked_mul(factor)
            .unwrap_or(self.retry_max)
            .min(self.retry_max)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MobileConnections {
    pub authenticated: usize,
    pub webrtc_open: usize,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OutgoingFrame {
    pub session_id: u64,
    pub header: FrameHeader,
    pub jpeg: Arc<[u8]>,
}

impl PendingFrame for OutgoingFrame {
    fn replace_unsent(unsent: &Self, mut latest: Self) -> Self {
        if unsent.header.kind == FrameKind::Appeared
            && latest.header.kind == FrameKind::Updated
            && unsent.session_id == latest.session_id
        {
            latest.header.kind = FrameKind::Appeared;
        }
        latest
    }
}

/// Outbound queues of one authenticated client: control messages in order, and at most
/// one pending frame.
#[derive(Clone)]
pub struct ClientHandle {
    inner: Arc<ClientInner>,
}

struct ClientInner {
    queue: Mutex<LatestFrameQueue<OutgoingFrame>>,
    control_ready: Notify,
    frame_ready: Notify,
    congested: AtomicBool,
    max_message: AtomicUsize,
}

impl Default for ClientHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientHandle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(ClientInner {
                queue: Mutex::new(LatestFrameQueue::default()),
                control_ready: Notify::new(),
                frame_ready: Notify::new(),
                congested: AtomicBool::new(false),
                max_message: AtomicUsize::new(DEFAULT_MAX_MESSAGE),
            }),
        }
    }

    pub fn control(&self, message: Value) {
        lock(&self.inner.queue).push_control(message);
        self.inner.control_ready.notify_one();
    }

    /// Returns true when an unsent frame was replaced.
    pub fn frame(&self, frame: OutgoingFrame) -> bool {
        let replaced = lock(&self.inner.queue).push_frame(frame);
        self.inner.frame_ready.notify_one();
        replaced
    }

    pub fn can_take_frame(&self) -> bool {
        !self.inner.congested.load(Ordering::Acquire)
    }

    pub fn max_message(&self) -> usize {
        self.inner.max_message.load(Ordering::Acquire)
    }

    fn reset(&self, max_message: usize) {
        lock(&self.inner.queue).clear();
        self.inner.congested.store(false, Ordering::Release);
        self.inner.max_message.store(max_message, Ordering::Release);
    }

    fn clear(&self) {
        lock(&self.inner.queue).clear();
    }

    fn pop_control(&self) -> Option<Value> {
        lock(&self.inner.queue).pop_control()
    }

    fn pop_frame(&self) -> Option<OutgoingFrame> {
        lock(&self.inner.queue).pop_frame()
    }

    fn restore_frame(&self, frame: OutgoingFrame) -> bool {
        let mut queue = lock(&self.inner.queue);
        let replaced = queue.pending_frames() > 0;
        queue.restore_frame(frame);
        replaced
    }

    fn set_congested(&self, congested: bool) {
        self.inner.congested.store(congested, Ordering::Release);
        if !congested {
            self.inner.frame_ready.notify_one();
        }
    }
}

/// What the per-client WebRTC manager needs from the mobile server.
#[async_trait]
pub trait SessionHost: Send + Sync + 'static {
    fn next_pc_session(&self) -> u64;
    /// Registers the client for broadcasts and queues `state`, the snapshot and the latest
    /// JPEG, all inside the session critical section.
    fn open_session(&self, client_id: u64, client: &ClientHandle);
    fn close_session(&self, client_id: u64);
    async fn handle_control(&self, client: &ClientHandle, raw: &str);
    fn record_error(&self, reason: WebRtcErrorReason);
    fn record_drop(&self);
}

struct ActivePeer {
    pc_session: u64,
    transport: Arc<dyn PeerTransport>,
    events: PeerEvents,
    control_open: bool,
    frames_open: bool,
    open: bool,
    open_deadline: Option<Instant>,
    restart_at: Option<Instant>,
    senders: Vec<JoinHandle<()>>,
    early_control: Vec<String>,
}

struct Manager {
    config: WebRtcConfig,
    host: Arc<dyn SessionHost>,
    client_id: u64,
    client: ClientHandle,
    ws_out: mpsc::UnboundedSender<Value>,
    commands: mpsc::UnboundedSender<String>,
    peer: Option<ActivePeer>,
    failures: u32,
    retry_at: Option<Instant>,
}

/// Drives the PeerConnections of one authenticated WebSocket client until the socket
/// closes or the server stops.
pub async fn run_client(
    config: WebRtcConfig,
    host: Arc<dyn SessionHost>,
    client_id: u64,
    mut signaling: mpsc::UnboundedReceiver<SignalingMessage>,
    ws_out: mpsc::UnboundedSender<Value>,
    mut shutdown: watch::Receiver<bool>,
) {
    let client = ClientHandle::new();
    let (commands, mut command_queue) = mpsc::unbounded_channel::<String>();
    // Commands run one at a time in arrival order, away from the signaling loop, so a
    // long drag or macro toggle never stalls ICE or timers.
    let command_task = {
        let host = host.clone();
        let client = client.clone();
        tokio::spawn(async move {
            while let Some(raw) = command_queue.recv().await {
                host.handle_control(&client, &raw).await;
            }
        })
    };
    let mut manager = Manager {
        config,
        host,
        client_id,
        client,
        ws_out,
        commands,
        peer: None,
        failures: 0,
        retry_at: None,
    };
    loop {
        let deadline = manager.next_deadline();
        tokio::select! {
            _ = shutdown.changed() => break,
            message = signaling.recv() => match message {
                Some(message) => manager.on_signal(message).await,
                None => break,
            },
            event = next_event(&mut manager.peer) => manager.on_peer_event(event).await,
            _ = sleep_until(deadline) => manager.on_timer().await,
        }
    }
    manager.close_peer().await;
    drop(manager);
    command_task.abort();
    let _ = command_task.await;
}

async fn next_event(peer: &mut Option<ActivePeer>) -> PeerEvent {
    if let Some(peer) = peer.as_mut()
        && let Some(event) = peer.events.recv().await
    {
        return event;
    }
    std::future::pending().await
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

impl Manager {
    fn next_deadline(&self) -> Option<Instant> {
        let peer = self.peer.as_ref();
        [
            self.retry_at,
            peer.and_then(|peer| peer.open_deadline),
            peer.and_then(|peer| peer.restart_at),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn send_ws(&self, message: Value) {
        let _ = self.ws_out.send(message);
    }

    async fn on_signal(&mut self, message: SignalingMessage) {
        match message {
            SignalingMessage::Ready { .. } => {
                self.failures = 0;
                self.retry_at = None;
                self.start_peer().await;
            }
            SignalingMessage::Answer { pc_session, sdp } => {
                let Some(peer) = self
                    .peer
                    .as_ref()
                    .filter(|peer| peer.pc_session == pc_session)
                else {
                    return;
                };
                if peer.transport.apply_answer(&sdp).await.is_err() {
                    self.fail(WebRtcErrorReason::Internal).await;
                }
            }
            SignalingMessage::Ice {
                pc_session,
                candidate,
            } => {
                if let Some(peer) = self
                    .peer
                    .as_ref()
                    .filter(|peer| peer.pc_session == pc_session)
                {
                    // IPv6, `.local` and malformed candidates are refused by the transport;
                    // the session carries on with the usable ones.
                    let _ = peer.transport.add_remote_candidate(candidate).await;
                }
            }
            SignalingMessage::Offer { .. } | SignalingMessage::Error { .. } => {}
        }
    }

    async fn start_peer(&mut self) {
        self.close_peer().await;
        let pc_session = self.host.next_pc_session();
        let settings = PeerSettings {
            include_loopback: self.config.include_loopback,
            frame_buffer_limit: self.config.frame_buffer_limit,
        };
        let (transport, events) = match RtcPeer::new(PeerRole::Offerer, settings).await {
            Ok((peer, events)) => (Arc::new(peer) as Arc<dyn PeerTransport>, events),
            Err(_) => {
                self.report(pc_session, WebRtcErrorReason::Internal);
                self.schedule_retry();
                return;
            }
        };
        let offer = match transport.create_offer(false).await {
            Ok(offer) => offer,
            Err(_) => {
                transport.close().await;
                self.report(pc_session, WebRtcErrorReason::Internal);
                self.schedule_retry();
                return;
            }
        };
        self.send_ws(webrtc_offer_message(pc_session, &offer, false));
        self.peer = Some(ActivePeer {
            pc_session,
            transport,
            events,
            control_open: false,
            frames_open: false,
            open: false,
            open_deadline: Some(Instant::now() + self.config.open_timeout),
            restart_at: None,
            senders: Vec::new(),
            early_control: Vec::new(),
        });
    }

    async fn on_peer_event(&mut self, event: PeerEvent) {
        let Some(peer) = self.peer.as_mut() else {
            return;
        };
        match event {
            PeerEvent::LocalCandidate(candidate) => {
                let message = webrtc_ice_message(peer.pc_session, candidate.as_ref());
                self.send_ws(message);
            }
            PeerEvent::ChannelOpen(info) => {
                match info.label.as_str() {
                    CONTROL_LABEL => peer.control_open = true,
                    FRAMES_LABEL => peer.frames_open = true,
                    _ => {}
                }
                if peer.control_open && peer.frames_open && !peer.open {
                    self.open_session().await;
                }
            }
            PeerEvent::ChannelClosed(_) => {
                if peer.open || peer.control_open || peer.frames_open {
                    self.fail(WebRtcErrorReason::Closed).await;
                }
            }
            PeerEvent::ControlMessage(raw) => {
                if peer.open {
                    let _ = self.commands.send(raw);
                } else if peer.early_control.len() < MAX_EARLY_CONTROL {
                    // `control` can deliver before `frames` reports open here.
                    peer.early_control.push(raw);
                }
            }
            PeerEvent::FrameMessage(_) => {}
            PeerEvent::FramesBufferedLow => self.client.set_congested(false),
            PeerEvent::State(PeerState::Connected) => peer.restart_at = None,
            PeerEvent::State(PeerState::Disconnected) => {
                if peer.restart_at.is_none() {
                    peer.restart_at = Some(Instant::now() + self.config.disconnect_grace);
                }
            }
            PeerEvent::State(PeerState::Failed) => self.fail(WebRtcErrorReason::Failed).await,
            PeerEvent::State(PeerState::Closed) => self.fail(WebRtcErrorReason::Closed).await,
            PeerEvent::State(PeerState::New | PeerState::Connecting) => {}
        }
    }

    async fn open_session(&mut self) {
        let Some(peer) = self.peer.as_mut() else {
            return;
        };
        let max_message = peer
            .transport
            .max_message_size()
            .await
            .unwrap_or(DEFAULT_MAX_MESSAGE);
        peer.open = true;
        peer.open_deadline = None;
        self.failures = 0;
        self.retry_at = None;
        self.client.reset(max_message);
        self.host.open_session(self.client_id, &self.client);
        for raw in peer.early_control.drain(..) {
            let _ = self.commands.send(raw);
        }
        peer.senders.push(tokio::spawn(send_control(
            peer.transport.clone(),
            self.client.clone(),
        )));
        peer.senders.push(tokio::spawn(send_frames(
            peer.transport.clone(),
            self.client.clone(),
            self.host.clone(),
            self.config.frame_buffer_limit,
        )));
    }

    async fn on_timer(&mut self) {
        let now = Instant::now();
        if self.retry_at.is_some_and(|at| at <= now) {
            self.retry_at = None;
            self.start_peer().await;
            return;
        }
        let Some(peer) = self.peer.as_mut() else {
            return;
        };
        if peer.open_deadline.is_some_and(|at| at <= now) {
            self.fail(WebRtcErrorReason::OpenTimeout).await;
            return;
        }
        if peer.restart_at.is_some_and(|at| at <= now) {
            // Re-armed so a link that stays down gets another restart after the grace.
            peer.restart_at = Some(now + self.config.disconnect_grace);
            let pc_session = peer.pc_session;
            match peer.transport.create_offer(true).await {
                Ok(offer) => self.send_ws(webrtc_offer_message(pc_session, &offer, true)),
                Err(_) => self.fail(WebRtcErrorReason::Failed).await,
            }
        }
    }

    async fn fail(&mut self, reason: WebRtcErrorReason) {
        let Some(pc_session) = self.peer.as_ref().map(|peer| peer.pc_session) else {
            return;
        };
        self.report(pc_session, reason);
        self.close_peer().await;
        self.schedule_retry();
    }

    fn report(&self, pc_session: u64, reason: WebRtcErrorReason) {
        self.send_ws(webrtc_error_message(pc_session, reason));
        self.host.record_error(reason);
    }

    fn schedule_retry(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.retry_at = Some(Instant::now() + self.config.retry_delay(self.failures));
    }

    async fn close_peer(&mut self) {
        let Some(peer) = self.peer.take() else {
            return;
        };
        if peer.open {
            self.host.close_session(self.client_id);
        }
        for sender in &peer.senders {
            sender.abort();
        }
        self.client.clear();
        peer.transport.close().await;
    }
}

async fn send_control(transport: Arc<dyn PeerTransport>, client: ClientHandle) {
    loop {
        let ready = client.inner.control_ready.notified();
        if let Some(message) = client.pop_control() {
            if transport.send_control(&message.to_string()).await.is_err() {
                return;
            }
            continue;
        }
        ready.await;
    }
}

async fn send_frames(
    transport: Arc<dyn PeerTransport>,
    client: ClientHandle,
    host: Arc<dyn SessionHost>,
    buffer_limit: usize,
) {
    loop {
        let ready = client.inner.frame_ready.notified();
        if !client.can_take_frame() {
            // The buffered-low event normally clears congestion; the recheck covers a
            // queue that drained without crossing the threshold.
            tokio::select! {
                _ = ready => {}
                _ = tokio::time::sleep(CONGESTION_RECHECK) => {
                    if transport.buffered_amount().await < buffer_limit {
                        client.set_congested(false);
                    }
                }
            }
            continue;
        }
        let Some(frame) = client.pop_frame() else {
            ready.await;
            continue;
        };
        let message = encode_frame(&frame.header, &frame.jpeg);
        if message.len() > client.max_message() {
            host.record_drop();
            continue;
        }
        match transport.send_frame(&message).await {
            Ok(FrameSend::Sent) => {}
            Ok(FrameSend::Congested) => {
                if client.restore_frame(frame) {
                    host.record_drop();
                }
                client.set_congested(true);
            }
            Err(_) => return,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
