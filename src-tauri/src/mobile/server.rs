use std::{
    collections::{HashMap, VecDeque},
    fmt, io,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, RwLock,
        atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use image::{GrayImage, codecs::jpeg::JpegEncoder};
use serde_json::Value;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{broadcast, mpsc, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::{
    accept_hdr_async_with_config,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
        http::StatusCode,
        protocol::WebSocketConfig,
    },
};

use crate::{
    captcha::session::{CaptchaEvent, CaptchaEventKind},
    capture::Frame,
    detection::geometry::{Placement, Rect},
    input::model::{InputBackend, InputError, Key, MouseButton},
    macro_engine::{
        engine::MacroEngine,
        model::MacroState,
        scheduler::{MacroAck, MacroError},
    },
};

use super::{
    devices::PairedDevices,
    pairing::{PairingOffer, random_token},
    protocol::{
        CAPTCHA_TTL_MS, CaptchaMessageKind, MAX_ANSWER, MAX_COMMAND_BYTES, MAX_DRAG_MS,
        MAX_DRAG_POINTS, MAX_LIVE_TEXT, PROTOCOL_VERSION, error_message, paired_message,
        push_message, ready_message, result_message, state_message, waiting_message,
    },
    relay::{RelayGuard, RelayStatus},
    stream::{FrameDedup, StreamMetrics},
    webrtc::{
        ClientHandle, DEFAULT_MAX_MESSAGE, MobileConnections, OutgoingFrame, SessionHost,
        WebRtcConfig, run_client,
    },
    webrtc_protocol::{
        FRAME_HEADER_LEN, FrameHeader, FrameKind, Ping, SignalingParseError, WebRtcErrorReason,
        control_captcha_message, is_signaling_type, parse_ping, parse_signaling, pong_message,
        with_features,
    },
};

pub const PREFERRED_PORT: u16 = 8765;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HANDSHAKE_FAILURES: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const MAX_DEVICE_ID: usize = 128;
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const JPEG_QUALITIES: [u8; 3] = [88, 75, 60];

type SharedInput = Arc<Mutex<Box<dyn InputBackend>>>;
type PushTester = Arc<dyn Fn(String) -> bool + Send + Sync + 'static>;

#[derive(Debug, Clone)]
pub struct MobileServerConfig {
    pub host: IpAddr,
    pub port: u16,
    pub name: String,
}

impl Default for MobileServerConfig {
    fn default() -> Self {
        Self {
            host: IpAddr::from([0, 0, 0, 0]),
            port: PREFERRED_PORT,
            name: std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .unwrap_or_else(|_| "Nehapcha".to_owned()),
        }
    }
}

#[derive(Debug)]
pub enum MobileError {
    Io(io::Error),
    Image(image::ImageError),
    Input(InputError),
    Rejected(RelayStatus),
    Task(String),
}

impl fmt::Display for MobileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(formatter, "{err}"),
            Self::Image(err) => write!(formatter, "{err}"),
            Self::Input(err) => write!(formatter, "{err}"),
            Self::Rejected(status) => status.fmt(formatter),
            Self::Task(err) => formatter.write_str(err),
        }
    }
}

impl std::error::Error for MobileError {}

impl From<io::Error> for MobileError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<image::ImageError> for MobileError {
    fn from(value: image::ImageError) -> Self {
        Self::Image(value)
    }
}

impl From<InputError> for MobileError {
    fn from(value: InputError) -> Self {
        Self::Input(value)
    }
}

pub struct MobileServer {
    shared: Arc<Shared>,
    port: u16,
    shutdown: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<io::Result<()>>>>,
}

pub type MobileService = MobileServer;

/// A macro request from the desktop. It goes through the same gate as the phone's
/// `macro_toggle`, so a start never races a mobile command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroCommand {
    Start,
    Pause,
    Resume,
    /// What the hotkey does: start when stopped, pause when running, resume when paused.
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDeviceInfo {
    pub id: String,
    pub push_enabled: bool,
}

struct Handshake {
    device_id: String,
    paired: Option<Value>,
}

struct Shared {
    config: MobileServerConfig,
    devices: Mutex<PairedDevices>,
    pairing: Mutex<Option<PairingOffer>>,
    clock_offset_s: AtomicI64,
    interactive: AtomicBool,
    foreground: AtomicBool,
    target_window: RwLock<Option<String>>,
    push_server: RwLock<Option<String>>,
    push_tester: RwLock<Option<PushTester>>,
    engine: Option<Arc<Mutex<MacroEngine>>>,
    input: Option<SharedInput>,
    relay_gate: Mutex<()>,
    session: Mutex<SessionState>,
    clients: Mutex<HashMap<u64, ClientHandle>>,
    next_client: AtomicU64,
    failures: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
    metrics: Mutex<StreamMetrics>,
    webrtc_config: RwLock<WebRtcConfig>,
    next_pc_session: AtomicU64,
    authenticated: AtomicUsize,
    last_webrtc_error: Mutex<Option<String>>,
    revocations: broadcast::Sender<String>,
}

struct SessionState {
    active: bool,
    session_id: u64,
    frame_id: u64,
    placed_since: u64,
    expires_at_ms: u64,
    placement: Placement,
    width: u32,
    height: u32,
    latest_frame: Option<OutgoingFrame>,
    dedup: FrameDedup,
    revision: u64,
}

impl SessionState {
    fn new() -> Self {
        Self {
            active: false,
            session_id: 0,
            frame_id: 0,
            placed_since: 0,
            expires_at_ms: 0,
            placement: Placement::from_dialog(Rect::new(0, 0, 0, 0)),
            width: 0,
            height: 0,
            latest_frame: None,
            dedup: FrameDedup::default(),
            revision: 0,
        }
    }

    fn snapshot(&self, interactive: bool) -> Value {
        if !self.active {
            return waiting_message(interactive);
        }
        control_captcha_message(
            CaptchaMessageKind::Appeared,
            self.session_id,
            self.frame_id,
            self.width,
            self.height,
            interactive,
            self.expires_at_ms,
        )
    }
}

impl MobileServer {
    pub async fn bind(
        config: MobileServerConfig,
        store: PairedDevices,
        engine: Option<MacroEngine>,
    ) -> io::Result<Self> {
        Self::bind_with_input(config, store, engine, None).await
    }

    pub async fn bind_with_input(
        config: MobileServerConfig,
        store: PairedDevices,
        engine: Option<MacroEngine>,
        input: Option<Box<dyn InputBackend>>,
    ) -> io::Result<Self> {
        let listener = match TcpListener::bind(SocketAddr::new(config.host, config.port)).await {
            Ok(listener) => listener,
            Err(_) if config.port != 0 => {
                TcpListener::bind(SocketAddr::new(config.host, 0)).await?
            }
            Err(err) => return Err(err),
        };
        let port = listener.local_addr()?.port();
        let interactive = false;
        let shared = Arc::new(Shared {
            devices: Mutex::new(store),
            pairing: Mutex::new(None),
            clock_offset_s: AtomicI64::new(0),
            interactive: AtomicBool::new(interactive),
            foreground: AtomicBool::new(false),
            target_window: RwLock::new(None),
            push_server: RwLock::new(None),
            push_tester: RwLock::new(None),
            engine: engine.map(|engine| Arc::new(Mutex::new(engine))),
            input: input.map(|input| Arc::new(Mutex::new(input))),
            relay_gate: Mutex::new(()),
            session: Mutex::new(SessionState::new()),
            clients: Mutex::new(HashMap::new()),
            next_client: AtomicU64::new(1),
            failures: Mutex::new(HashMap::new()),
            metrics: Mutex::new(StreamMetrics::default()),
            webrtc_config: RwLock::new(WebRtcConfig::default()),
            next_pc_session: AtomicU64::new(1),
            authenticated: AtomicUsize::new(0),
            last_webrtc_error: Mutex::new(None),
            revocations: broadcast::channel(16).0,
            config,
        });
        let (shutdown, receiver) = watch::channel(false);
        let task_shared = shared.clone();
        let task = tokio::spawn(async move { serve(listener, task_shared, receiver).await });
        Ok(Self {
            shared,
            port,
            shutdown,
            task: Mutex::new(Some(task)),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn devices_path(&self) -> PathBuf {
        lock(&self.shared.devices).path().to_path_buf()
    }

    pub fn make_pairing(&self, host: &str, now_s: u64) -> PairingOffer {
        let actual_now = system_seconds() as i64;
        self.shared
            .clock_offset_s
            .store(now_s as i64 - actual_now, Ordering::Release);
        let offer = PairingOffer::new(
            format!("ws://{host}:{}/mobile", self.port),
            lock(&self.shared.devices).pc_id(),
            &self.shared.config.name,
            random_token(24),
            now_s.saturating_add(super::pairing::PAIRING_TTL_S),
        );
        *lock(&self.shared.pairing) = Some(offer.clone());
        offer
    }

    pub fn macro_state(&self) -> MacroState {
        self.shared
            .engine
            .as_ref()
            .map(|engine| lock(engine).state())
            .unwrap_or(MacroState::Stopped)
    }

    pub fn is_interactive(&self) -> bool {
        self.shared.interactive.load(Ordering::Acquire)
    }

    pub fn push_topics(&self) -> Vec<String> {
        lock(&self.shared.devices).push_topics()
    }

    pub fn paired_devices(&self) -> Vec<PairedDeviceInfo> {
        lock(&self.shared.devices)
            .devices()
            .into_iter()
            .map(|(id, push_enabled)| PairedDeviceInfo { id, push_enabled })
            .collect()
    }

    /// Unpairs the device and closes its open connection; it must pair again with a new QR.
    pub fn revoke_device(&self, device_id: &str) -> io::Result<bool> {
        let revoked = lock(&self.shared.devices).revoke(device_id)?;
        if revoked {
            let _ = self.shared.revocations.send(device_id.to_owned());
        }
        Ok(revoked)
    }

    /// Sends the current `state` to every open session, e.g. after the macro changed on its own.
    pub fn notify_state(&self) {
        self.broadcast_state();
    }

    #[allow(clippy::await_holding_lock)]
    pub async fn macro_command(&self, command: MacroCommand) -> Result<MacroAck, MobileError> {
        let shared = self.shared.clone();
        let result = run_blocking(move || {
            let _gate = lock(&shared.relay_gate);
            let engine = shared
                .engine
                .as_ref()
                .ok_or_else(|| MobileError::Task("no macro engine".to_owned()))?;
            let state = lock(engine).state();
            let command = match command {
                MacroCommand::Toggle => match state {
                    MacroState::Stopped => MacroCommand::Start,
                    MacroState::Running => MacroCommand::Pause,
                    MacroState::Paused => MacroCommand::Resume,
                    MacroState::PausePending | MacroState::Faulted => {
                        return Err(MobileError::Task(MacroError::Faulted.to_string()));
                    }
                },
                other => other,
            };
            if matches!(command, MacroCommand::Start | MacroCommand::Resume)
                && matches!(state, MacroState::Stopped | MacroState::Paused)
            {
                shared.interactive.store(false, Ordering::Release);
                if let Some(input) = shared.input.as_ref() {
                    lock(input).release_all()?;
                }
            }
            tokio::runtime::Handle::current()
                .block_on(async {
                    match command {
                        MacroCommand::Start => lock(engine).start().await,
                        MacroCommand::Pause => lock(engine).pause().await,
                        MacroCommand::Resume | MacroCommand::Toggle => lock(engine).resume().await,
                    }
                })
                .map_err(|err| MobileError::Task(err.to_string()))
        })
        .await;
        self.broadcast_state();
        result
    }

    /// Puts a new engine in place of the current one, which is shut down first. If that shutdown
    /// cannot confirm the input was released, the old engine stays and the error is returned.
    #[allow(clippy::await_holding_lock)]
    pub async fn replace_macro(&self, replacement: MacroEngine) -> Result<(), MobileError> {
        let shared = self.shared.clone();
        let result = run_blocking(move || {
            let _gate = lock(&shared.relay_gate);
            let engine = shared
                .engine
                .as_ref()
                .ok_or_else(|| MobileError::Task("no macro engine".to_owned()))?;
            let mut current = lock(engine);
            tokio::runtime::Handle::current()
                .block_on(current.shutdown())
                .map_err(|err| MobileError::Task(err.to_string()))?;
            *current = replacement;
            Ok(())
        })
        .await;
        self.broadcast_state();
        result
    }

    pub fn has_viewers(&self) -> bool {
        !lock(&self.shared.clients).is_empty()
    }

    /// Applies to PeerConnections created after the call.
    pub fn set_webrtc_config(&self, config: WebRtcConfig) {
        *write(&self.shared.webrtc_config) = config;
    }

    pub fn connections(&self) -> MobileConnections {
        MobileConnections {
            authenticated: self.shared.authenticated.load(Ordering::Acquire),
            webrtc_open: lock(&self.shared.clients).len(),
            last_error: lock(&self.shared.last_webrtc_error).clone(),
        }
    }

    pub fn metrics(&self) -> StreamMetrics {
        *lock(&self.shared.metrics)
    }

    pub fn set_foreground(&self, foreground: bool) {
        self.shared.foreground.store(foreground, Ordering::Release);
    }

    pub fn set_target_window(&self, title: Option<String>) {
        *write(&self.shared.target_window) = title;
    }

    pub fn set_push_server(&self, server: Option<String>) {
        let changed = *read(&self.shared.push_server) != server;
        if !changed {
            return;
        }
        *write(&self.shared.push_server) = server;
        self.broadcast_state();
    }

    pub fn set_push_tester<F>(&self, tester: F)
    where
        F: Fn(String) -> bool + Send + Sync + 'static,
    {
        *write(&self.shared.push_tester) = Some(Arc::new(tester));
    }

    pub async fn set_interactive(&self, interactive: bool) -> Result<(), MobileError> {
        let shared = self.shared.clone();
        let result = run_blocking(move || {
            let _gate = lock(&shared.relay_gate);
            if interactive == shared.interactive.load(Ordering::Acquire) {
                return Ok(());
            }
            if interactive {
                let state = shared
                    .engine
                    .as_ref()
                    .map(|engine| lock(engine).state())
                    .unwrap_or(MacroState::Stopped);
                if matches!(state, MacroState::Running | MacroState::PausePending)
                    && let Some(engine) = shared.engine.as_ref()
                {
                    tokio::runtime::Handle::current()
                        .block_on(lock(engine).pause())
                        .map_err(|err| MobileError::Task(err.to_string()))?;
                }
            }
            shared.interactive.store(interactive, Ordering::Release);
            if !interactive && let Some(input) = shared.input.as_ref() {
                lock(input).release_all()?;
            }
            Ok(())
        })
        .await;
        self.broadcast_state();
        result
    }

    pub fn publish_appeared(
        &self,
        frame_id: u64,
        frame: &Frame,
        now_ms: u64,
    ) -> Result<(), MobileError> {
        self.publish_appeared_at(frame_id, frame, whole_frame(frame), now_ms)
    }

    pub fn publish_appeared_at(
        &self,
        frame_id: u64,
        frame: &Frame,
        placement: Placement,
        now_ms: u64,
    ) -> Result<(), MobileError> {
        self.begin_session(
            |previous| previous.checked_add(1).unwrap_or(1),
            frame_id,
            frame,
            placement,
            now_ms.saturating_add(CAPTCHA_TTL_MS),
        )?;
        lock(&self.shared.metrics).record_publish(now_ms.saturating_sub(frame.captured_at_ms));
        Ok(())
    }

    pub fn publish_updated(
        &self,
        frame_id: u64,
        frame: &Frame,
        now_ms: u64,
    ) -> Result<(), MobileError> {
        if !lock(&self.shared.session).active {
            return self.publish_appeared(frame_id, frame, now_ms);
        }
        self.publish_updated_at(frame_id, frame, whole_frame(frame), now_ms)
    }

    pub fn publish_updated_at(
        &self,
        frame_id: u64,
        frame: &Frame,
        placement: Placement,
        now_ms: u64,
    ) -> Result<(), MobileError> {
        let limit = self.frame_limit().unwrap_or(DEFAULT_MAX_MESSAGE);
        let Some(jpeg) = encode_fitting(frame, limit)? else {
            lock(&self.shared.metrics).record_drop();
            return Ok(());
        };
        {
            let mut session = lock(&self.shared.session);
            if !session.active {
                return Ok(());
            }
            session.dedup.should_send(&frame.gray);
            self.commit_frame(
                &mut session,
                frame_id,
                frame,
                placement,
                jpeg,
                FrameKind::Updated,
            );
        }
        lock(&self.shared.metrics).record_publish(now_ms.saturating_sub(frame.captured_at_ms));
        Ok(())
    }

    pub fn publish_live(&self, frame_id: u64, frame: &Frame) -> Result<bool, MobileError> {
        self.publish_live_at(frame_id, frame, whole_frame(frame))
    }

    pub fn publish_live_at(
        &self,
        frame_id: u64,
        frame: &Frame,
        placement: Placement,
    ) -> Result<bool, MobileError> {
        let hash = FrameDedup::hash(&frame.gray);
        let (session_id, revision) = {
            let session = lock(&self.shared.session);
            if !session.active || session.dedup.is_duplicate(&hash) {
                return Ok(false);
            }
            (session.session_id, session.revision)
        };
        // Nobody can take a frame right now, so the JPEG would only be thrown away.
        let Some(limit) = self.frame_limit() else {
            lock(&self.shared.metrics).record_drop();
            return Ok(false);
        };
        // Session state only advances once the JPEG exists, so a failed encode
        // neither swallows the frame in dedup nor moves the accepted frame range.
        let Some(jpeg) = encode_fitting(frame, limit)? else {
            lock(&self.shared.metrics).record_drop();
            return Ok(false);
        };
        {
            let mut session = lock(&self.shared.session);
            if !session.active || session.session_id != session_id || session.revision != revision {
                lock(&self.shared.metrics).record_drop();
                return Ok(false);
            }
            session.dedup.remember(hash);
            self.commit_frame(
                &mut session,
                frame_id,
                frame,
                placement,
                jpeg,
                FrameKind::Updated,
            );
        }
        let age = now_millis(&self.shared).saturating_sub(frame.captured_at_ms);
        lock(&self.shared.metrics).record_publish(age);
        Ok(true)
    }

    pub fn publish_gone(&self) -> bool {
        let mut session = lock(&self.shared.session);
        if !session.active {
            return false;
        }
        let interactive = self.shared.interactive.load(Ordering::Acquire);
        let last_frame_id = session.frame_id;
        session.revision = session.revision.wrapping_add(1);
        session.active = false;
        session.frame_id = 0;
        session.placed_since = 0;
        session.latest_frame = None;
        session.dedup.reset();
        let message = control_captcha_message(
            CaptchaMessageKind::Gone,
            session.session_id,
            last_frame_id,
            0,
            0,
            interactive,
            0,
        );
        let gone = (last_frame_id != 0)
            .then(|| FrameHeader::gone(last_frame_id, now_millis(&self.shared)).ok())
            .flatten()
            .map(|header| OutgoingFrame {
                session_id: session.session_id,
                header,
                jpeg: Arc::from(Vec::new()),
            });
        for client in lock(&self.shared.clients).values() {
            client.control(message.clone());
            if let Some(gone) = gone.clone() {
                client.frame(gone);
            }
        }
        true
    }

    pub fn publish_event(
        &self,
        event: &CaptchaEvent,
        frame_id: u64,
        frame: Option<&Frame>,
    ) -> Result<(), MobileError> {
        let placement = frame
            .map(whole_frame)
            .unwrap_or_else(|| Placement::from_dialog(Rect::new(0, 0, 0, 0)));
        self.publish_event_at(event, frame_id, frame, placement)
    }

    /// Like `publish_event`, with `placement` putting the dialog on the screen for taps and clicks.
    pub fn publish_event_at(
        &self,
        event: &CaptchaEvent,
        frame_id: u64,
        frame: Option<&Frame>,
        placement: Placement,
    ) -> Result<(), MobileError> {
        match event.kind {
            CaptchaEventKind::Appeared => {
                let frame = frame.ok_or_else(|| {
                    MobileError::Io(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "an appeared event requires a frame",
                    ))
                })?;
                self.begin_session(
                    |_| event.session_id,
                    frame_id,
                    frame,
                    placement,
                    event.expires_at_ms,
                )
            }
            CaptchaEventKind::Gone => {
                self.publish_gone();
                Ok(())
            }
        }
    }

    fn begin_session(
        &self,
        session_id: impl FnOnce(u64) -> u64,
        frame_id: u64,
        frame: &Frame,
        placement: Placement,
        expires_at_ms: u64,
    ) -> Result<(), MobileError> {
        let limit = self.registered_limit();
        let jpeg = encode_fitting(frame, limit)?;
        let mut session = lock(&self.shared.session);
        let interactive = self.shared.interactive.load(Ordering::Acquire);
        session.session_id = session_id(session.session_id);
        session.revision = session.revision.wrapping_add(1);
        session.active = true;
        session.frame_id = frame_id;
        session.placed_since = frame_id;
        session.expires_at_ms = expires_at_ms;
        session.placement = placement;
        session.width = frame.width;
        session.height = frame.height;
        session.latest_frame = None;
        session.dedup.reset();
        session.dedup.should_send(&frame.gray);
        let message = session.snapshot(interactive);
        for client in lock(&self.shared.clients).values() {
            client.control(message.clone());
        }
        match jpeg {
            Some(jpeg) => self.commit_frame(
                &mut session,
                frame_id,
                frame,
                placement,
                jpeg,
                FrameKind::Appeared,
            ),
            None => lock(&self.shared.metrics).record_drop(),
        }
        Ok(())
    }

    fn commit_frame(
        &self,
        session: &mut SessionState,
        frame_id: u64,
        frame: &Frame,
        placement: Placement,
        jpeg: Vec<u8>,
        kind: FrameKind,
    ) {
        session.revision = session.revision.wrapping_add(1);
        if session.placement != placement {
            session.placed_since = frame_id;
        }
        session.frame_id = frame_id;
        session.placement = placement;
        session.width = frame.width;
        session.height = frame.height;
        let Ok(header) = FrameHeader::new(
            kind,
            frame.width,
            frame.height,
            frame_id,
            frame.captured_at_ms,
        ) else {
            session.latest_frame = None;
            lock(&self.shared.metrics).record_drop();
            return;
        };
        let outgoing = OutgoingFrame {
            session_id: session.session_id,
            header,
            jpeg: Arc::from(jpeg),
        };
        session.latest_frame = Some(outgoing.clone());
        self.broadcast_frame(outgoing);
    }

    /// Smallest message size among clients that can take a frame now, `None` when none can.
    fn frame_limit(&self) -> Option<usize> {
        lock(&self.shared.clients)
            .values()
            .filter(|client| client.can_take_frame())
            .map(ClientHandle::max_message)
            .min()
    }

    fn registered_limit(&self) -> usize {
        lock(&self.shared.clients)
            .values()
            .map(ClientHandle::max_message)
            .min()
            .unwrap_or(DEFAULT_MAX_MESSAGE)
    }

    pub async fn stop(&self) -> io::Result<()> {
        self.shutdown.send(true).ok();
        let task = lock(&self.task).take();
        if let Some(task) = task {
            match task.await {
                Ok(result) => result,
                Err(err) if err.is_cancelled() => Ok(()),
                Err(err) => Err(io::Error::other(err)),
            }?;
        }
        Ok(())
    }

    fn broadcast_state(&self) {
        let message = state_message(
            self.shared.interactive.load(Ordering::Acquire),
            self.macro_name(),
            read(&self.shared.push_server).as_deref(),
        );
        self.broadcast_control(message);
    }

    fn macro_name(&self) -> &'static str {
        let Some(_) = self.shared.engine else {
            return "none";
        };
        match self.macro_state() {
            MacroState::Stopped | MacroState::Paused => "paused",
            MacroState::Running | MacroState::PausePending => "running",
            MacroState::Faulted => "none",
        }
    }

    fn broadcast_control(&self, message: Value) {
        for client in lock(&self.shared.clients).values() {
            client.control(message.clone());
        }
    }

    /// Appeared frames always take the slot; updates skip congested clients.
    fn broadcast_frame(&self, frame: OutgoingFrame) {
        let force = frame.header.kind != FrameKind::Updated;
        let mut dropped = 0;
        for client in lock(&self.shared.clients).values() {
            if (force || client.can_take_frame()) && !client.frame(frame.clone()) {
                continue;
            }
            dropped += 1;
        }
        let mut metrics = lock(&self.shared.metrics);
        for _ in 0..dropped {
            metrics.record_drop();
        }
    }
}

impl Drop for MobileServer {
    fn drop(&mut self) {
        self.shutdown.send(true).ok();
    }
}

async fn serve(
    listener: TcpListener,
    shared: Arc<Shared>,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            accepted = listener.accept() => {
                let (stream, peer) = accepted?;
                let client_shared = shared.clone();
                let client_shutdown = shutdown.clone();
                tasks.spawn(async move {
                    handle_connection(stream, peer, client_shared, client_shutdown).await;
                });
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
        }
    }
    let drain = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(STOP_TIMEOUT, drain).await.is_err() {
        tasks.abort_all();
    }
    Ok(())
}

async fn handle_connection(
    stream: TcpStream,
    peer: SocketAddr,
    shared: Arc<Shared>,
    mut shutdown: watch::Receiver<bool>,
) {
    let callback = |request: &Request, response: Response| {
        if request.uri().path() == "/mobile" {
            Ok(response)
        } else {
            let mut response = ErrorResponse::new(Some("Not Found".to_owned()));
            *response.status_mut() = StatusCode::NOT_FOUND;
            Err(response)
        }
    };
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_COMMAND_BYTES);
    config.max_frame_size = Some(MAX_COMMAND_BYTES);
    let Ok(mut websocket) = accept_hdr_async_with_config(stream, callback, Some(config)).await
    else {
        return;
    };
    if handshake_limited(&shared, peer.ip()) {
        return;
    }
    let first = match tokio::time::timeout(HANDSHAKE_TIMEOUT, websocket.next()).await {
        Ok(Some(Ok(Message::Text(message)))) => message.to_string(),
        Ok(Some(Ok(Message::Binary(message)))) => match String::from_utf8(message.to_vec()) {
            Ok(message) => message,
            Err(_) => return,
        },
        _ => return,
    };
    let handshake = match authenticate(&shared, &first) {
        Ok(handshake) => handshake,
        Err(status) => {
            record_handshake_failure(&shared, peer.ip());
            let _ = websocket
                .send(Message::Text(error_message(status).to_string().into()))
                .await;
            let _ = websocket.close(None).await;
            return;
        }
    };

    if let Some(paired) = handshake.paired
        && websocket
            .send(Message::Text(paired.to_string().into()))
            .await
            .is_err()
    {
        return;
    }
    let _authenticated = AuthenticatedGuard::new(&shared);
    let client_id = shared.next_client.fetch_add(1, Ordering::Relaxed);
    let push_topic = lock(&shared.devices).push_topic(&handshake.device_id);
    let ready = with_features(ready_message(
        lock(&shared.devices).pc_id(),
        &shared.config.name,
        shared.interactive.load(Ordering::Acquire),
        macro_name(&shared),
        read(&shared.push_server).as_deref(),
        push_topic.as_deref(),
    ));
    if websocket
        .send(Message::Text(ready.to_string().into()))
        .await
        .is_err()
    {
        return;
    }

    let (mut sink, mut source) = websocket.split();
    let (ws_out, mut outgoing) = mpsc::unbounded_channel::<Value>();
    let (signal_tx, signal_rx) = mpsc::unbounded_channel();
    let host: Arc<dyn SessionHost> = Arc::new(ClientHost {
        shared: shared.clone(),
        device_id: handshake.device_id.clone(),
    });
    let config = read(&shared.webrtc_config).clone();
    let manager = run_client(
        config,
        host,
        client_id,
        signal_rx,
        ws_out.clone(),
        shutdown.clone(),
    );
    let writer = async move {
        while let Some(message) = outgoing.recv().await {
            if sink
                .send(Message::Text(message.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
        let _ = sink.close().await;
    };
    let mut revocations = shared.revocations.subscribe();
    let revoked_device = handshake.device_id.clone();
    let reader = async move {
        loop {
            let raw = tokio::select! {
                _ = shutdown.changed() => break,
                revoked = revocations.recv() => match revoked {
                    Ok(device_id) if device_id == revoked_device => break,
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                incoming = source.next() => match incoming {
                    Some(Ok(Message::Text(raw))) => raw.to_string(),
                    Some(Ok(Message::Binary(raw))) => match String::from_utf8(raw.to_vec()) {
                        Ok(raw) => raw,
                        Err(_) => continue,
                    },
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => continue,
                },
            };
            let Ok(message) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let is_signaling = message
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(is_signaling_type);
            if !is_signaling {
                let _ = ws_out.send(result_message("use_webrtc"));
                continue;
            }
            match parse_signaling(&message) {
                Ok(signal) => {
                    if signal_tx.send(signal).is_err() {
                        break;
                    }
                }
                Err(SignalingParseError::Invalid | SignalingParseError::NotSignaling) => {}
            }
        }
    };
    tokio::join!(reader, manager, writer);
}

struct AuthenticatedGuard {
    shared: Arc<Shared>,
}

impl AuthenticatedGuard {
    fn new(shared: &Arc<Shared>) -> Self {
        shared.authenticated.fetch_add(1, Ordering::AcqRel);
        Self {
            shared: shared.clone(),
        }
    }
}

impl Drop for AuthenticatedGuard {
    fn drop(&mut self) {
        self.shared.authenticated.fetch_sub(1, Ordering::AcqRel);
    }
}

struct ClientHost {
    shared: Arc<Shared>,
    device_id: String,
}

#[async_trait]
impl SessionHost for ClientHost {
    fn next_pc_session(&self) -> u64 {
        self.shared.next_pc_session.fetch_add(1, Ordering::AcqRel)
    }

    fn open_session(&self, client_id: u64, client: &ClientHandle) {
        register_client(&self.shared, client_id, client);
    }

    fn close_session(&self, client_id: u64) {
        lock(&self.shared.clients).remove(&client_id);
    }

    async fn handle_control(&self, client: &ClientHandle, raw: &str) {
        if raw.len() > MAX_COMMAND_BYTES {
            client.control(result_message("invalid"));
            return;
        }
        if !lock(&self.shared.devices).is_paired(&self.device_id) {
            client.control(result_message("unauthorized"));
            return;
        }
        handle_command(&self.shared, client, &self.device_id, raw).await;
    }

    fn record_error(&self, reason: WebRtcErrorReason) {
        *lock(&self.shared.last_webrtc_error) = Some(reason.as_str().to_owned());
    }

    fn record_drop(&self) {
        lock(&self.shared.metrics).record_drop();
    }
}

fn authenticate(shared: &Arc<Shared>, raw: &str) -> Result<Handshake, &'static str> {
    let message = serde_json::from_str::<Value>(raw).map_err(|_| "unauthorized")?;
    if message.get("v").and_then(Value::as_u64) != Some(u64::from(PROTOCOL_VERSION)) {
        return Err("unauthorized");
    }
    let pc_id = lock(&shared.devices).pc_id().to_owned();
    if message.get("pc_id").and_then(Value::as_str) != Some(pc_id.as_str()) {
        return Err("unauthorized");
    }
    let device_id = message
        .get("device_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.chars().count() <= MAX_DEVICE_ID)
        .ok_or("unauthorized")?;
    match message.get("type").and_then(Value::as_str) {
        Some("pair") => {
            let token = message
                .get("pairing_token")
                .and_then(Value::as_str)
                .ok_or("pairing_failed")?;
            let valid = {
                let pairing = lock(&shared.pairing);
                pairing.as_ref().is_some_and(|offer| {
                    !offer.is_expired(now_seconds(shared))
                        && constant_time_eq(offer.pairing_token.as_bytes(), token.as_bytes())
                })
            };
            if !valid {
                return Err("pairing_failed");
            }
            let auth_token = random_token(32);
            lock(&shared.devices)
                .pair(device_id, &auth_token)
                .map_err(|_| "pairing_failed")?;
            let paired = paired_message(
                &pc_id,
                &shared.config.name,
                &auth_token,
                shared.interactive.load(Ordering::Acquire),
            );
            Ok(Handshake {
                device_id: device_id.to_owned(),
                paired: Some(paired),
            })
        }
        Some("auth") => {
            let token = message
                .get("token")
                .and_then(Value::as_str)
                .ok_or("unauthorized")?;
            if !lock(&shared.devices).authenticate(device_id, token) {
                return Err("unauthorized");
            }
            Ok(Handshake {
                device_id: device_id.to_owned(),
                paired: None,
            })
        }
        _ => Err("unauthorized"),
    }
}

async fn handle_command(shared: &Arc<Shared>, client: &ClientHandle, device_id: &str, raw: &str) {
    let message = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(object)) => Value::Object(object),
        _ => {
            client.control(result_message("invalid"));
            return;
        }
    };
    match parse_ping(&message) {
        Ping::Valid(t) => {
            client.control(pong_message(t));
            return;
        }
        Ping::NotPing => {}
        Ping::MissingTime => {
            client.control(result_message("invalid"));
            return;
        }
    }
    match message.get("type").and_then(Value::as_str) {
        Some("push_register") => {
            let result = lock(&shared.devices).enable_push(device_id);
            match result {
                Ok(topic) => client.control(push_message(Some(&topic))),
                Err(_) => client.control(result_message("error")),
            }
        }
        Some("push_unregister") => {
            let result = lock(&shared.devices).disable_push(device_id);
            match result {
                Ok(()) => client.control(push_message(None)),
                Err(_) => client.control(result_message("error")),
            }
        }
        Some("macro_toggle") => {
            client.control(result_message(macro_toggle(shared).await));
        }
        Some("push_test") => {
            let topic = lock(&shared.devices).push_topic(device_id);
            let tester = read(&shared.push_tester).clone();
            let status = match (topic, tester) {
                (Some(topic), Some(tester)) => {
                    match run_blocking(move || Ok(tester(topic))).await {
                        Ok(true) => "sent",
                        Ok(false) => "push_failed",
                        Err(_) => "push_failed",
                    }
                }
                _ => "push_off",
            };
            client.control(result_message(status));
        }
        _ => {
            let command = match MobileCommand::parse(&message) {
                Ok(command) => command,
                Err(()) => {
                    client.control(result_message("invalid"));
                    return;
                }
            };
            let requested_session = match message.get("session_id") {
                None => None,
                Some(value) => match value.as_u64() {
                    Some(session_id) => Some(session_id),
                    None => {
                        client.control(result_message("invalid"));
                        return;
                    }
                },
            };
            let status = validate_and_execute(shared, command, requested_session).await;
            client.control(result_message(status));
        }
    }
}

#[allow(clippy::await_holding_lock)]
async fn macro_toggle(shared: &Arc<Shared>) -> &'static str {
    let shared = shared.clone();
    match run_blocking(move || {
        let _gate = lock(&shared.relay_gate);
        let Some(engine) = shared.engine.as_ref() else {
            return Ok("macro_off");
        };
        let state = lock(engine).state();
        if matches!(state, MacroState::Faulted | MacroState::PausePending) {
            return Ok("macro_off");
        }
        if matches!(state, MacroState::Stopped | MacroState::Paused) {
            shared.interactive.store(false, Ordering::Release);
            if let Some(input) = shared.input.as_ref() {
                lock(input).release_all()?;
            }
        }
        tokio::runtime::Handle::current()
            .block_on(async {
                match state {
                    MacroState::Stopped => lock(engine).start().await,
                    MacroState::Running => lock(engine).pause().await,
                    MacroState::Paused => lock(engine).resume().await,
                    MacroState::PausePending | MacroState::Faulted => {
                        Err(crate::macro_engine::scheduler::MacroError::Faulted)
                    }
                }
            })
            .map_err(|err| MobileError::Task(err.to_string()))?;
        Ok("sent")
    })
    .await
    {
        Ok(status) => status,
        Err(_) => "error",
    }
}

async fn validate_and_execute(
    shared: &Arc<Shared>,
    command: MobileCommand,
    requested_session: Option<u64>,
) -> &'static str {
    let shared = shared.clone();
    let command_frame = command.frame_id();
    match run_blocking(move || {
        let _gate = lock(&shared.relay_gate);
        validate_command(&shared, requested_session, command_frame)?;
        let input = shared
            .input
            .as_ref()
            .ok_or_else(|| MobileError::Task("mobile input backend is unavailable".to_owned()))?;
        let mut input = lock(input);
        let result = command.execute(&shared, &mut input, requested_session, command_frame);
        if result.is_err() {
            let _ = input.release_all();
        }
        result?;
        Ok("sent")
    })
    .await
    {
        Ok(status) => status,
        Err(MobileError::Rejected(status)) => status.as_str(),
        Err(_) => "error",
    }
}

fn validate_command(
    shared: &Arc<Shared>,
    requested_session: Option<u64>,
    command_frame: u64,
) -> Result<Placement, MobileError> {
    let session = lock(&shared.session);
    if !shared.interactive.load(Ordering::Acquire) {
        return Err(MobileError::Rejected(RelayStatus::StreamOff));
    }
    if !session.active || now_millis(shared) >= session.expires_at_ms {
        return Err(MobileError::Rejected(RelayStatus::Stale));
    }
    let macro_state = shared
        .engine
        .as_ref()
        .map(|engine| lock(engine).state())
        .unwrap_or(MacroState::Stopped);
    RelayGuard::new(
        session.session_id,
        session.frame_id,
        macro_state,
        shared.interactive.load(Ordering::Acquire),
        shared.foreground.load(Ordering::Acquire),
    )
    .with_placed_since(session.placed_since)
    .validate(
        requested_session.unwrap_or(session.session_id),
        command_frame,
    )
    .map_err(MobileError::Rejected)?;
    Ok(session.placement)
}

fn emit_input(
    shared: &Arc<Shared>,
    input: &mut Box<dyn InputBackend>,
    requested_session: Option<u64>,
    command_frame: u64,
    operation: impl FnOnce(&mut Box<dyn InputBackend>, Placement) -> Result<(), InputError>,
) -> Result<(), MobileError> {
    let placement = validate_command(shared, requested_session, command_frame)?;
    if let Some(target) = read(&shared.target_window).as_deref() {
        let focused = input
            .foreground_window_title()?
            .is_some_and(|title| title.to_lowercase().contains(&target.to_lowercase()));
        if !focused {
            return Err(MobileError::Rejected(RelayStatus::NotFocused));
        }
    }
    operation(input, placement)?;
    Ok(())
}

#[derive(Debug)]
enum MobileCommand {
    Answer {
        frame_id: u64,
        text: String,
    },
    Click {
        frame_id: u64,
        x: f64,
        y: f64,
    },
    Drag {
        frame_id: u64,
        points: Vec<DragPoint>,
    },
    FocusInput {
        frame_id: u64,
    },
    Confirm {
        frame_id: u64,
    },
    Text {
        frame_id: u64,
        text: String,
    },
    Key {
        frame_id: u64,
        key: Key,
    },
}

#[derive(Debug)]
struct DragPoint {
    x: f64,
    y: f64,
    at_ms: Option<u64>,
}

impl MobileCommand {
    fn parse(message: &Value) -> Result<Self, ()> {
        let frame_id = message
            .get("frame_id")
            .and_then(Value::as_u64)
            .filter(|id| *id > 0)
            .ok_or(())?;
        match message.get("type").and_then(Value::as_str) {
            Some("answer") => {
                let text = message
                    .get("answer")
                    .and_then(Value::as_str)
                    .ok_or(())?
                    .trim();
                if text.is_empty() || text.chars().count() > MAX_ANSWER || !typeable(text) {
                    return Err(());
                }
                Ok(Self::Answer {
                    frame_id,
                    text: text.to_owned(),
                })
            }
            Some("click") => {
                let (x, y) = point(message)?;
                Ok(Self::Click { frame_id, x, y })
            }
            Some("drag") => {
                let points = message.get("points").and_then(Value::as_array).ok_or(())?;
                if !(2..=MAX_DRAG_POINTS).contains(&points.len()) {
                    return Err(());
                }
                let points = points
                    .iter()
                    .map(|value| {
                        let (x, y) = point(value)?;
                        let at_ms = match value.get("t") {
                            None => None,
                            Some(value) => {
                                let at = value
                                    .as_f64()
                                    .filter(|at| {
                                        at.is_finite() && *at >= 0.0 && *at <= MAX_DRAG_MS as f64
                                    })
                                    .ok_or(())?;
                                Some(at as u64)
                            }
                        };
                        Ok(DragPoint { x, y, at_ms })
                    })
                    .collect::<Result<Vec<_>, ()>>()?;
                Ok(Self::Drag { frame_id, points })
            }
            Some("focus_input") => Ok(Self::FocusInput { frame_id }),
            Some("confirm") => Ok(Self::Confirm { frame_id }),
            Some("text") => {
                let text = message.get("text").and_then(Value::as_str).ok_or(())?;
                if text.is_empty() || text.chars().count() > MAX_LIVE_TEXT || !typeable(text) {
                    return Err(());
                }
                Ok(Self::Text {
                    frame_id,
                    text: text.to_owned(),
                })
            }
            Some("key") => {
                let key = match message.get("key").and_then(Value::as_str) {
                    Some("backspace") => Key::Backspace,
                    Some("enter") => Key::Enter,
                    Some("tab") => Key::Tab,
                    Some("esc") => Key::Escape,
                    _ => return Err(()),
                };
                Ok(Self::Key { frame_id, key })
            }
            _ => Err(()),
        }
    }

    fn frame_id(&self) -> u64 {
        match self {
            Self::Answer { frame_id, .. }
            | Self::Click { frame_id, .. }
            | Self::Drag { frame_id, .. }
            | Self::FocusInput { frame_id }
            | Self::Confirm { frame_id }
            | Self::Text { frame_id, .. }
            | Self::Key { frame_id, .. } => *frame_id,
        }
    }

    fn execute(
        self,
        shared: &Arc<Shared>,
        input: &mut Box<dyn InputBackend>,
        requested_session: Option<u64>,
        command_frame: u64,
    ) -> Result<(), MobileError> {
        match self {
            Self::Answer { text, .. } => {
                click_at(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |placement| placement.input,
                )?;
                emit_input(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |input, _| input.key_down(Key::Control),
                )?;
                emit_input(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |input, _| input.key_down(Key::A),
                )?;
                emit_input(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |input, _| input.key_up(Key::A),
                )?;
                emit_input(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |input, _| input.key_up(Key::Control),
                )?;
                type_text(shared, input, requested_session, command_frame, &text)?;
                tap(shared, input, requested_session, command_frame, Key::Enter)
            }
            Self::Click { x, y, .. } => click_at(
                shared,
                input,
                requested_session,
                command_frame,
                |placement| absolute_point(placement.rect, x, y),
            ),
            Self::Drag { points, .. } => {
                let first = &points[0];
                emit_input(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |input, placement| {
                        let (x, y) = absolute_point(placement.rect, first.x, first.y);
                        input.mouse_move(x, y, false)
                    },
                )?;
                emit_input(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |input, _| input.mouse_down(MouseButton::Left),
                )?;
                let started = Instant::now();
                for point in &points[1..] {
                    if let Some(at_ms) = point.at_ms {
                        let target = Duration::from_millis(at_ms);
                        std::thread::sleep(target.saturating_sub(started.elapsed()));
                    }
                    emit_input(
                        shared,
                        input,
                        requested_session,
                        command_frame,
                        |input, placement| {
                            let (x, y) = absolute_point(placement.rect, point.x, point.y);
                            input.mouse_move(x, y, false)
                        },
                    )?;
                }
                emit_input(
                    shared,
                    input,
                    requested_session,
                    command_frame,
                    |input, _| input.mouse_up(MouseButton::Left),
                )
            }
            Self::FocusInput { .. } => click_at(
                shared,
                input,
                requested_session,
                command_frame,
                |placement| placement.input,
            ),
            Self::Confirm { .. } => click_at(
                shared,
                input,
                requested_session,
                command_frame,
                |placement| placement.confirm,
            ),
            Self::Text { text, .. } => {
                type_text(shared, input, requested_session, command_frame, &text)
            }
            Self::Key { key, .. } => tap(shared, input, requested_session, command_frame, key),
        }
    }
}

fn point(value: &Value) -> Result<(f64, f64), ()> {
    let x = value.get("x").and_then(Value::as_f64).ok_or(())?;
    let y = value.get("y").and_then(Value::as_f64).ok_or(())?;
    if !x.is_finite() || !y.is_finite() || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return Err(());
    }
    Ok((x, y))
}

fn absolute_point(rect: Rect, x: f64, y: f64) -> (i32, i32) {
    let width = rect.width.saturating_sub(1);
    let height = rect.height.saturating_sub(1);
    (
        rect.x + (x * f64::from(width)).round() as i32,
        rect.y + (y * f64::from(height)).round() as i32,
    )
}

fn whole_frame(frame: &Frame) -> Placement {
    Placement::from_dialog(Rect::new(
        frame.origin_x,
        frame.origin_y,
        frame.width,
        frame.height,
    ))
}

/// Moves to the screen point `at` picks from the current placement, then clicks there.
fn click_at(
    shared: &Arc<Shared>,
    input: &mut Box<dyn InputBackend>,
    requested_session: Option<u64>,
    command_frame: u64,
    at: impl Fn(&Placement) -> (i32, i32),
) -> Result<(), MobileError> {
    emit_input(
        shared,
        input,
        requested_session,
        command_frame,
        |input, placement| {
            let (x, y) = at(&placement);
            input.mouse_move(x, y, false)
        },
    )?;
    emit_input(
        shared,
        input,
        requested_session,
        command_frame,
        |input, _| input.mouse_down(MouseButton::Left),
    )?;
    emit_input(
        shared,
        input,
        requested_session,
        command_frame,
        |input, _| input.mouse_up(MouseButton::Left),
    )
}

fn tap(
    shared: &Arc<Shared>,
    input: &mut Box<dyn InputBackend>,
    requested_session: Option<u64>,
    command_frame: u64,
    key: Key,
) -> Result<(), MobileError> {
    emit_input(
        shared,
        input,
        requested_session,
        command_frame,
        |input, _| input.key_down(key),
    )?;
    emit_input(
        shared,
        input,
        requested_session,
        command_frame,
        |input, _| input.key_up(key),
    )
}

fn type_text(
    shared: &Arc<Shared>,
    input: &mut Box<dyn InputBackend>,
    requested_session: Option<u64>,
    command_frame: u64,
    text: &str,
) -> Result<(), MobileError> {
    for character in text.chars() {
        let (key, shift) = key_for_character(character).ok_or_else(|| {
            InputError::Unsupported(format!(
                "mobile text contains unsupported character {character:?}"
            ))
        })?;
        if shift {
            emit_input(
                shared,
                input,
                requested_session,
                command_frame,
                |input, _| input.key_down(Key::Shift),
            )?;
        }
        tap(shared, input, requested_session, command_frame, key)?;
        if shift {
            emit_input(
                shared,
                input,
                requested_session,
                command_frame,
                |input, _| input.key_up(Key::Shift),
            )?;
        }
    }
    Ok(())
}

/// Checked before any input so a text with a character that has no key never clears the field
/// and stops halfway.
fn typeable(text: &str) -> bool {
    text.chars()
        .all(|character| key_for_character(character).is_some())
}

fn key_for_character(character: char) -> Option<(Key, bool)> {
    let key = match character.to_ascii_uppercase() {
        'A' => Key::A,
        'B' => Key::B,
        'C' => Key::C,
        'D' => Key::D,
        'E' => Key::E,
        'F' => Key::F,
        'G' => Key::G,
        'H' => Key::H,
        'I' => Key::I,
        'J' => Key::J,
        'K' => Key::K,
        'L' => Key::L,
        'M' => Key::M,
        'N' => Key::N,
        'O' => Key::O,
        'P' => Key::P,
        'Q' => Key::Q,
        'R' => Key::R,
        'S' => Key::S,
        'T' => Key::T,
        'U' => Key::U,
        'V' => Key::V,
        'W' => Key::W,
        'X' => Key::X,
        'Y' => Key::Y,
        'Z' => Key::Z,
        '0' => Key::Num0,
        '1' => Key::Num1,
        '2' => Key::Num2,
        '3' => Key::Num3,
        '4' => Key::Num4,
        '5' => Key::Num5,
        '6' => Key::Num6,
        '7' => Key::Num7,
        '8' => Key::Num8,
        '9' => Key::Num9,
        ' ' => Key::Space,
        _ => return None,
    };
    Some((key, character.is_ascii_uppercase()))
}

/// JPEG at the first quality whose frame message fits `limit`, `None` when none does.
fn encode_fitting(frame: &Frame, limit: usize) -> Result<Option<Vec<u8>>, MobileError> {
    for quality in JPEG_QUALITIES {
        let jpeg = encode_jpeg(frame, quality)?;
        if jpeg.len() + FRAME_HEADER_LEN <= limit {
            return Ok(Some(jpeg));
        }
    }
    Ok(None)
}

fn encode_jpeg(frame: &Frame, quality: u8) -> Result<Vec<u8>, MobileError> {
    let image =
        GrayImage::from_raw(frame.width, frame.height, frame.gray.clone()).ok_or_else(|| {
            MobileError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "gray frame length does not match dimensions",
            ))
        })?;
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(&image)?;
    Ok(jpeg)
}

fn macro_name(shared: &Arc<Shared>) -> &'static str {
    let Some(engine) = shared.engine.as_ref() else {
        return "none";
    };
    match lock(engine).state() {
        MacroState::Stopped | MacroState::Paused => "paused",
        MacroState::Running | MacroState::PausePending => "running",
        MacroState::Faulted => "none",
    }
}

fn handshake_limited(shared: &Arc<Shared>, address: IpAddr) -> bool {
    let mut failures = lock(&shared.failures);
    let now = Instant::now();
    if let Some(history) = failures.get_mut(&address) {
        while history
            .front()
            .is_some_and(|at| now.duration_since(*at) > FAILURE_WINDOW)
        {
            history.pop_front();
        }
        return history.len() >= MAX_HANDSHAKE_FAILURES;
    }
    false
}

fn record_handshake_failure(shared: &Arc<Shared>, address: IpAddr) {
    let mut failures = lock(&shared.failures);
    if failures.len() >= 256
        && !failures.contains_key(&address)
        && let Some(oldest) = failures.keys().next().cloned()
    {
        failures.remove(&oldest);
    }
    failures
        .entry(address)
        .or_default()
        .push_back(Instant::now());
}

// The interactive flag, the snapshot and the registration are read and written under the
// session lock, and the queued snapshot precedes any broadcast the client can receive, so a
// concurrent publish or `set_interactive` either is already in the snapshot or reaches this
// client afterwards.
fn register_client(shared: &Arc<Shared>, client_id: u64, client: &ClientHandle) {
    let macro_state = macro_name(shared);
    let push_server = read(&shared.push_server).clone();
    let session = lock(&shared.session);
    let interactive = shared.interactive.load(Ordering::Acquire);
    client.control(state_message(
        interactive,
        macro_state,
        push_server.as_deref(),
    ));
    client.control(session.snapshot(interactive));
    if session.active
        && let Some(frame) = session.latest_frame.clone()
    {
        client.frame(frame);
    }
    lock(&shared.clients).insert(client_id, client.clone());
}

fn now_seconds(shared: &Arc<Shared>) -> u64 {
    (system_seconds() as i64 + shared.clock_offset_s.load(Ordering::Acquire)).max(0) as u64
}

fn now_millis(shared: &Arc<Shared>) -> u64 {
    let offset_ms = shared
        .clock_offset_s
        .load(Ordering::Acquire)
        .saturating_mul(1_000);
    (system_millis() as i64 + offset_ms).max(0) as u64
}

fn system_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn system_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

async fn run_blocking<T, F>(operation: F) -> Result<T, MobileError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, MobileError> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|err| MobileError::Task(err.to_string()))?
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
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
