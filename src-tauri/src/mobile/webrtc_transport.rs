use std::{
    fmt,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use bytes::BytesMut;
use rtc::{
    ice::{mdns::MulticastDnsMode, network_type::NetworkType},
    peer_connection::transport::RTCDtlsRole,
};
use tokio::sync::mpsc;
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent, RTCDataChannelInit},
    peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
        RTCIceCandidateInit, RTCIceGatheringState, RTCPeerConnectionIceEvent,
        RTCPeerConnectionState, RTCSessionDescription, SettingEngineBuilder,
    },
};

use super::webrtc_protocol::{CONTROL_LABEL, FRAMES_LABEL, IceCandidate};

pub type PeerEvents = mpsc::UnboundedReceiver<PeerEvent>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRole {
    Offerer,
    Answerer,
}

#[derive(Debug, Clone)]
pub struct PeerSettings {
    pub include_loopback: bool,
    /// Above this many queued bytes `send_frame` refuses the frame; the buffered-low event
    /// fires once the queue has drained to half of it.
    pub frame_buffer_limit: usize,
}

impl Default for PeerSettings {
    fn default() -> Self {
        Self {
            include_loopback: false,
            frame_buffer_limit: 64 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerState {
    New,
    Connecting,
    Connected,
    Disconnected,
    Failed,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelInfo {
    pub label: String,
    pub ordered: bool,
    pub max_retransmits: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerEvent {
    /// `None` marks the end of local gathering.
    LocalCandidate(Option<IceCandidate>),
    ChannelOpen(ChannelInfo),
    ChannelClosed(String),
    ControlMessage(String),
    FrameMessage(Vec<u8>),
    FramesBufferedLow,
    State(PeerState),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSend {
    Sent,
    Congested,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    ChannelNotOpen(&'static str),
    WrongRole,
    Rtc(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChannelNotOpen(label) => write!(formatter, "data channel {label} is not open"),
            Self::WrongRole => formatter.write_str("operation does not match the peer role"),
            Self::Rtc(err) => formatter.write_str(err),
        }
    }
}

impl std::error::Error for TransportError {}

impl From<webrtc::error::Error> for TransportError {
    fn from(value: webrtc::error::Error) -> Self {
        Self::Rtc(value.to_string())
    }
}

/// Everything the mobile server needs from a WebRTC peer. Nothing outside this file
/// touches the `webrtc` crate, so the implementation can be swapped without the rest
/// of the server noticing.
#[async_trait]
pub trait PeerTransport: Send + Sync {
    fn role(&self) -> PeerRole;
    /// Offerer only: creates (and applies) a local offer.
    async fn create_offer(&self, ice_restart: bool) -> Result<String, TransportError>;
    /// Offerer only: applies the remote answer.
    async fn apply_answer(&self, sdp: &str) -> Result<(), TransportError>;
    /// Answerer only: applies the remote offer and returns the local answer.
    async fn accept_offer(&self, sdp: &str) -> Result<String, TransportError>;
    /// `None` signals the end of remote candidates.
    async fn add_remote_candidate(
        &self,
        candidate: Option<IceCandidate>,
    ) -> Result<(), TransportError>;
    async fn send_control(&self, text: &str) -> Result<(), TransportError>;
    async fn send_frame(&self, message: &[u8]) -> Result<FrameSend, TransportError>;
    async fn buffered_amount(&self) -> usize;
    async fn max_message_size(&self) -> Option<usize>;
    async fn close(&self);
}

#[derive(Default)]
struct Channels {
    control: Option<Arc<dyn DataChannel>>,
    frames: Option<Arc<dyn DataChannel>>,
}

struct Shared {
    events: mpsc::UnboundedSender<PeerEvent>,
    channels: Mutex<Channels>,
    mid: Mutex<String>,
    frame_low_threshold: u32,
    open_channels: AtomicU8,
    closed: AtomicBool,
}

impl Shared {
    fn emit(&self, event: PeerEvent) {
        let _ = self.events.send(event);
    }

    fn channel(&self, label: &'static str) -> Result<Arc<dyn DataChannel>, TransportError> {
        let channels = lock(&self.channels);
        let channel = if label == CONTROL_LABEL {
            channels.control.clone()
        } else {
            channels.frames.clone()
        };
        channel.ok_or(TransportError::ChannelNotOpen(label))
    }

    fn remember_mid(&self, sdp: &str) {
        if let Some(mid) = sdp
            .lines()
            .find_map(|line| line.trim_end().strip_prefix("a=mid:"))
        {
            *lock(&self.mid) = mid.to_owned();
        }
    }
}

struct Handler {
    shared: Arc<Shared>,
}

#[async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        let Ok(init) = event.candidate.to_json() else {
            return;
        };
        let mid = lock(&self.shared.mid).clone();
        self.shared
            .emit(PeerEvent::LocalCandidate(Some(IceCandidate {
                candidate: init.candidate,
                sdp_mid: Some(mid),
                sdp_mline_index: Some(0),
            })));
    }

    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            self.shared.emit(PeerEvent::LocalCandidate(None));
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        let state = match state {
            RTCPeerConnectionState::Connecting => PeerState::Connecting,
            RTCPeerConnectionState::Connected => PeerState::Connected,
            RTCPeerConnectionState::Disconnected => PeerState::Disconnected,
            RTCPeerConnectionState::Failed => PeerState::Failed,
            RTCPeerConnectionState::Closed => PeerState::Closed,
            _ => PeerState::New,
        };
        self.shared.emit(PeerEvent::State(state));
    }

    async fn on_data_channel(&self, data_channel: Arc<dyn DataChannel>) {
        // Returning promptly unblocks the connection driver, so labels are read in a task.
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let Ok(label) = data_channel.label().await else {
                return;
            };
            let label = match label.as_str() {
                CONTROL_LABEL => CONTROL_LABEL,
                FRAMES_LABEL => FRAMES_LABEL,
                _ => {
                    let _ = data_channel.close().await;
                    return;
                }
            };
            if label == FRAMES_LABEL {
                let _ = data_channel
                    .set_buffered_amount_low_threshold(shared.frame_low_threshold)
                    .await;
            }
            {
                let mut channels = lock(&shared.channels);
                if label == CONTROL_LABEL {
                    channels.control = Some(data_channel.clone());
                } else {
                    channels.frames = Some(data_channel.clone());
                }
            }
            poll_channel(shared, data_channel, label).await;
        });
    }
}

async fn poll_channel(shared: Arc<Shared>, channel: Arc<dyn DataChannel>, label: &'static str) {
    while let Some(event) = channel.poll().await {
        match event {
            DataChannelEvent::OnOpen => {
                shared.open_channels.fetch_add(1, Ordering::AcqRel);
                let ordered = channel.ordered().await.unwrap_or(false);
                let max_retransmits = channel.max_retransmits().await.ok().flatten();
                shared.emit(PeerEvent::ChannelOpen(ChannelInfo {
                    label: label.to_owned(),
                    ordered,
                    max_retransmits,
                }));
            }
            DataChannelEvent::OnMessage(message) => {
                if label == CONTROL_LABEL && message.is_string {
                    if let Ok(text) = String::from_utf8(message.data.to_vec()) {
                        shared.emit(PeerEvent::ControlMessage(text));
                    }
                } else if label == FRAMES_LABEL && !message.is_string {
                    shared.emit(PeerEvent::FrameMessage(message.data.to_vec()));
                }
            }
            DataChannelEvent::OnBufferedAmountLow if label == FRAMES_LABEL => {
                shared.emit(PeerEvent::FramesBufferedLow);
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
    shared.emit(PeerEvent::ChannelClosed(label.to_owned()));
}

// webrtc 0.21.3 queues the SCTP INIT and the DCEP OPEN while handling core events, after
// the driver flushed its writes, so they wait for the 1 s SCTP retransmission timer and the
// channels open about 2 s late. Any call that wakes the driver flushes them; raising the
// high threshold to its default is such a call and changes nothing else.
async fn kick_driver_until_open(shared: Arc<Shared>, channel: Arc<dyn DataChannel>) {
    let started = tokio::time::Instant::now();
    while shared.open_channels.load(Ordering::Acquire) < 2
        && !shared.closed.load(Ordering::Acquire)
        && started.elapsed() < KICK_WINDOW
    {
        tokio::time::sleep(KICK_INTERVAL).await;
        if channel
            .set_buffered_amount_high_threshold(u32::MAX)
            .await
            .is_err()
        {
            return;
        }
    }
}

const KICK_INTERVAL: Duration = Duration::from_millis(10);
const KICK_WINDOW: Duration = Duration::from_secs(30);

pub struct RtcPeer {
    role: PeerRole,
    connection: Box<dyn PeerConnection>,
    shared: Arc<Shared>,
    frame_buffer_limit: usize,
}

impl RtcPeer {
    pub async fn new(
        role: PeerRole,
        settings: PeerSettings,
    ) -> Result<(Self, PeerEvents), TransportError> {
        let (events, receiver) = mpsc::unbounded_channel();
        let frame_buffer_limit = settings.frame_buffer_limit.max(2);
        let frame_low_threshold = u32::try_from(frame_buffer_limit / 2).unwrap_or(u32::MAX);
        let shared = Arc::new(Shared {
            events,
            channels: Mutex::new(Channels::default()),
            mid: Mutex::new("0".to_owned()),
            frame_low_threshold,
            open_channels: AtomicU8::new(0),
            closed: AtomicBool::new(false),
        });
        let setting_engine = SettingEngineBuilder::new()
            .with_network_types(vec![NetworkType::Udp4])
            .with_multicast_dns_mode(MulticastDnsMode::Disabled)
            .with_include_loopback_candidate(settings.include_loopback);
        // The DTLS client starts SCTP. As answerer, take the server role so the offerer,
        // whose driver is kicked below, sends the INIT.
        let setting_engine = match role {
            PeerRole::Offerer => setting_engine,
            PeerRole::Answerer => setting_engine.with_answering_dtls_role(RTCDtlsRole::Server),
        }
        .build();
        // A wildcard expands to every non-loopback IPv4 interface, so loopback has to be
        // bound explicitly when it is wanted.
        let mut udp_addrs = vec!["0.0.0.0:0".to_owned()];
        if settings.include_loopback {
            udp_addrs.push("127.0.0.1:0".to_owned());
        }
        let connection = PeerConnectionBuilder::new()
            .with_configuration(RTCConfigurationBuilder::new().build())
            .with_setting_engine(setting_engine)
            .with_handler(Arc::new(Handler {
                shared: shared.clone(),
            }))
            .with_udp_addrs(udp_addrs)
            .build()
            .await?;
        let connection: Box<dyn PeerConnection> = Box::new(connection);

        if role == PeerRole::Offerer {
            let control = connection
                .create_data_channel(
                    CONTROL_LABEL,
                    Some(RTCDataChannelInit {
                        ordered: true,
                        ..Default::default()
                    }),
                )
                .await?;
            let frames = connection
                .create_data_channel(
                    FRAMES_LABEL,
                    Some(RTCDataChannelInit {
                        ordered: false,
                        max_retransmits: Some(0),
                        ..Default::default()
                    }),
                )
                .await?;
            frames
                .set_buffered_amount_low_threshold(frame_low_threshold)
                .await?;
            {
                let mut channels = lock(&shared.channels);
                channels.control = Some(control.clone());
                channels.frames = Some(frames.clone());
            }
            tokio::spawn(poll_channel(shared.clone(), control.clone(), CONTROL_LABEL));
            tokio::spawn(poll_channel(shared.clone(), frames, FRAMES_LABEL));
            tokio::spawn(kick_driver_until_open(shared.clone(), control));
        }

        Ok((
            Self {
                role,
                connection,
                shared,
                frame_buffer_limit,
            },
            receiver,
        ))
    }
}

#[async_trait]
impl PeerTransport for RtcPeer {
    fn role(&self) -> PeerRole {
        self.role
    }

    async fn create_offer(&self, ice_restart: bool) -> Result<String, TransportError> {
        if self.role != PeerRole::Offerer {
            return Err(TransportError::WrongRole);
        }
        if ice_restart {
            self.connection.restart_ice().await?;
        }
        let offer = self.connection.create_offer(None).await?;
        let sdp = offer.sdp.clone();
        self.shared.remember_mid(&sdp);
        self.connection.set_local_description(offer).await?;
        Ok(sdp)
    }

    async fn apply_answer(&self, sdp: &str) -> Result<(), TransportError> {
        if self.role != PeerRole::Offerer {
            return Err(TransportError::WrongRole);
        }
        let answer = RTCSessionDescription::answer(sdp.to_owned())?;
        self.connection.set_remote_description(answer).await?;
        Ok(())
    }

    async fn accept_offer(&self, sdp: &str) -> Result<String, TransportError> {
        if self.role != PeerRole::Answerer {
            return Err(TransportError::WrongRole);
        }
        let offer = RTCSessionDescription::offer(sdp.to_owned())?;
        self.connection.set_remote_description(offer).await?;
        let answer = self.connection.create_answer(None).await?;
        let sdp = answer.sdp.clone();
        self.shared.remember_mid(&sdp);
        self.connection.set_local_description(answer).await?;
        Ok(sdp)
    }

    async fn add_remote_candidate(
        &self,
        candidate: Option<IceCandidate>,
    ) -> Result<(), TransportError> {
        let Some(candidate) = candidate else {
            return Ok(());
        };
        if candidate.candidate.is_empty() {
            return Ok(());
        }
        self.connection
            .add_ice_candidate(RTCIceCandidateInit {
                candidate: candidate.candidate,
                sdp_mid: candidate.sdp_mid,
                sdp_mline_index: candidate.sdp_mline_index,
                ..Default::default()
            })
            .await?;
        Ok(())
    }

    async fn send_control(&self, text: &str) -> Result<(), TransportError> {
        self.shared.channel(CONTROL_LABEL)?.send_text(text).await?;
        Ok(())
    }

    async fn send_frame(&self, message: &[u8]) -> Result<FrameSend, TransportError> {
        let frames = self.shared.channel(FRAMES_LABEL)?;
        if frames.outstanding_bytes().await? >= self.frame_buffer_limit {
            return Ok(FrameSend::Congested);
        }
        frames.send(BytesMut::from(message)).await?;
        Ok(FrameSend::Sent)
    }

    async fn buffered_amount(&self) -> usize {
        match self.shared.channel(FRAMES_LABEL) {
            Ok(frames) => frames.outstanding_bytes().await.unwrap_or(0),
            Err(_) => 0,
        }
    }

    async fn max_message_size(&self) -> Option<usize> {
        let sctp = self.connection.sctp().await?;
        sctp.max_message_size()
            .await
            .ok()
            .and_then(|size| usize::try_from(size).ok())
    }

    async fn close(&self) {
        self.shared.closed.store(true, Ordering::Release);
        let _ = self.connection.close().await;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
