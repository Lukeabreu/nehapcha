use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::{
    devices::PairedDevices,
    server::{MobileServer, MobileServerConfig},
    webrtc::WebRtcConfig,
    webrtc_protocol::{
        FrameHeader, FrameKind, SignalingMessage, decode_frame, parse_signaling,
        webrtc_answer_message, webrtc_ice_message, webrtc_ready_message,
    },
    webrtc_transport::{PeerEvent, PeerRole, PeerSettings, PeerTransport, RtcPeer},
};
use crate::{
    input::model::{InputBackend, InputError, Key, MouseButton},
    macro_engine::{
        engine::MacroEngine,
        model::{MacroAction, MacroDefinition, MacroState, RepeatMode},
    },
};

async fn bind(store: PairedDevices, engine: Option<MacroEngine>) -> MobileServer {
    let server = MobileServer::bind(config(), store, engine).await.unwrap();
    loopback(&server);
    server
}

fn loopback(server: &MobileServer) {
    server.set_webrtc_config(WebRtcConfig {
        include_loopback: true,
        ..WebRtcConfig::default()
    });
}

fn config() -> MobileServerConfig {
    MobileServerConfig {
        host: "127.0.0.1".parse().unwrap(),
        port: 0,
        name: "TEST-PC".to_owned(),
    }
}

async fn receive_json(
    stream: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
) -> Value {
    let message = stream.next().await.unwrap().unwrap();
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

async fn pair(server: &MobileServer) -> String {
    let store = PairedDevices::load(&server.devices_path()).unwrap();
    let offer = server.make_pairing("127.0.0.1", 1_790_000_000);
    let url = format!("ws://127.0.0.1:{}/mobile", server.port());
    let (mut stream, _) = connect_async(url).await.unwrap();
    stream
        .send(Message::Text(
            json!({
                "type": "pair",
                "v": 1,
                "pc_id": store.pc_id(),
                "device_id": "phone-1",
                "device_name": "iPhone",
                "pairing_token": offer.pairing_token,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let paired = receive_json(&mut stream).await;
    assert_eq!(paired["type"], "paired");
    assert!(paired["interactive"].is_boolean());
    let ready = receive_json(&mut stream).await;
    assert_eq!(ready["type"], "ready");
    let mut peer = open_webrtc(stream).await;
    let waiting = peer.receive_snapshot().await;
    assert!(matches!(
        waiting["type"].as_str(),
        Some("waiting" | "captcha")
    ));
    paired["auth_token"].as_str().unwrap().to_owned()
}

/// The mobile side of a WebRTC session: a Rust answerer on loopback, with the WebSocket
/// kept open for signaling.
struct MobilePeer {
    pc_session: u64,
    peer: Arc<RtcPeer>,
    control: tokio::sync::mpsc::UnboundedReceiver<Value>,
    frames: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    signaling: tokio::sync::mpsc::UnboundedReceiver<Value>,
    pump: tokio::task::JoinHandle<()>,
}

impl Drop for MobilePeer {
    fn drop(&mut self) {
        self.pump.abort();
    }
}

impl MobilePeer {
    async fn receive(&mut self) -> Value {
        tokio::time::timeout(Duration::from_secs(10), self.control.recv())
            .await
            .expect("control message")
            .expect("control channel open")
    }

    /// Skips the `state` the desktop sends first on open and returns the snapshot.
    async fn receive_snapshot(&mut self) -> Value {
        assert_eq!(self.receive().await["type"], "state");
        self.receive().await
    }

    async fn send(&self, message: Value) {
        self.peer.send_control(&message.to_string()).await.unwrap();
    }

    async fn receive_frame(&mut self) -> (FrameHeader, Vec<u8>) {
        let message = tokio::time::timeout(Duration::from_secs(10), self.frames.recv())
            .await
            .expect("frame message")
            .expect("frames channel open");
        let (header, jpeg) = decode_frame(&message).unwrap();
        (header, jpeg.to_vec())
    }

    /// Next WebSocket message that is not an ICE candidate.
    async fn receive_ws(&mut self) -> Value {
        tokio::time::timeout(Duration::from_secs(10), self.signaling.recv())
            .await
            .expect("websocket message")
            .expect("websocket open")
    }

    async fn receive_result(&mut self) -> Value {
        loop {
            let message = self.receive().await;
            if message["type"] == "result" {
                return message;
            }
        }
    }
}

async fn open_webrtc(mut stream: ClientStream) -> MobilePeer {
    stream
        .send(Message::Text(webrtc_ready_message(true).to_string().into()))
        .await
        .unwrap();
    let (pc_session, offer) = loop {
        let message = receive_json(&mut stream).await;
        if let Ok(SignalingMessage::Offer {
            pc_session, sdp, ..
        }) = parse_signaling(&message)
        {
            break (pc_session, sdp);
        }
    };
    let (peer, mut events) = RtcPeer::new(
        PeerRole::Answerer,
        PeerSettings {
            include_loopback: true,
            ..PeerSettings::default()
        },
    )
    .await
    .unwrap();
    let peer = Arc::new(peer);
    let answer = peer.accept_offer(&offer).await.unwrap();
    stream
        .send(Message::Text(
            webrtc_answer_message(pc_session, &answer)
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let (control_tx, control) = tokio::sync::mpsc::unbounded_channel();
    let (frames_tx, frames) = tokio::sync::mpsc::unbounded_channel();
    let (signaling_tx, signaling) = tokio::sync::mpsc::unbounded_channel();
    let (open_tx, open_rx) = tokio::sync::oneshot::channel();
    let pump_peer = peer.clone();
    let pump = tokio::spawn(async move {
        let mut open_tx = Some(open_tx);
        let mut open_channels = 0;
        loop {
            tokio::select! {
                incoming = stream.next() => {
                    let Some(Ok(Message::Text(raw))) = incoming else { return };
                    let message: Value = serde_json::from_str(raw.as_str()).unwrap();
                    if let Ok(SignalingMessage::Ice { candidate, .. }) = parse_signaling(&message) {
                        let _ = pump_peer.add_remote_candidate(candidate).await;
                    } else {
                        let _ = signaling_tx.send(message);
                    }
                }
                event = events.recv() => match event {
                    Some(PeerEvent::LocalCandidate(candidate)) => {
                        let message = webrtc_ice_message(pc_session, candidate.as_ref());
                        let _ = stream.send(Message::Text(message.to_string().into())).await;
                    }
                    Some(PeerEvent::ChannelOpen(_)) => {
                        open_channels += 1;
                        if open_channels == 2 && let Some(open_tx) = open_tx.take() {
                            let _ = open_tx.send(());
                        }
                    }
                    Some(PeerEvent::ControlMessage(raw)) => {
                        let _ = control_tx.send(serde_json::from_str(&raw).unwrap());
                    }
                    Some(PeerEvent::FrameMessage(message)) => {
                        let _ = frames_tx.send(message);
                    }
                    Some(_) => {}
                    None => return,
                },
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(10), open_rx)
        .await
        .expect("both data channels open")
        .unwrap();
    MobilePeer {
        pc_session,
        peer,
        control,
        frames,
        signaling,
        pump,
    }
}

type ClientStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn authenticate(server: &MobileServer, token: &str) -> MobilePeer {
    open_webrtc(authenticate_socket(server, token).await).await
}

async fn authenticate_socket(server: &MobileServer, token: &str) -> ClientStream {
    let store = PairedDevices::load(&server.devices_path()).unwrap();
    let url = format!("ws://127.0.0.1:{}/mobile", server.port());
    let (mut stream, _) = connect_async(url).await.unwrap();
    stream
        .send(Message::Text(
            json!({
                "type": "auth", "v": 1, "pc_id": store.pc_id(), "device_id": "phone-1", "token": token,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    assert_eq!(receive_json(&mut stream).await["type"], "ready");
    stream
}

#[tokio::test]
async fn real_socket_pairs_authenticates_and_rejects_bad_tokens() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    let token = pair(&server).await;
    let store = PairedDevices::load(&server.devices_path()).unwrap();
    let url = format!("ws://127.0.0.1:{}/mobile", server.port());

    let (mut stream, _) = connect_async(&url).await.unwrap();
    stream.send(Message::Text(json!({
        "type": "auth", "v": 1, "pc_id": store.pc_id(), "device_id": "phone-1", "token": token,
    }).to_string().into())).await.unwrap();
    assert_eq!(receive_json(&mut stream).await["type"], "ready");
    let mut peer = open_webrtc(stream).await;
    assert_eq!(peer.receive_snapshot().await["type"], "waiting");

    let (mut bad, _) = connect_async(&url).await.unwrap();
    bad.send(Message::Text(json!({
        "type": "auth", "v": 1, "pc_id": store.pc_id(), "device_id": "phone-1", "token": "wrong",
    }).to_string().into())).await.unwrap();
    assert_eq!(
        receive_json(&mut bad).await,
        json!({"type": "error", "status": "unauthorized"})
    );
    server.stop().await.unwrap();
}

struct NoopBackend;

impl InputBackend for NoopBackend {
    fn key_down(&mut self, _key: Key) -> Result<(), InputError> {
        Ok(())
    }
    fn key_up(&mut self, _key: Key) -> Result<(), InputError> {
        Ok(())
    }
    fn mouse_down(&mut self, _button: MouseButton) -> Result<(), InputError> {
        Ok(())
    }
    fn mouse_up(&mut self, _button: MouseButton) -> Result<(), InputError> {
        Ok(())
    }
    fn mouse_move(&mut self, _x: i32, _y: i32, _relative: bool) -> Result<(), InputError> {
        Ok(())
    }
    fn release_all(&mut self) -> Result<(), InputError> {
        Ok(())
    }
    fn health(&mut self) -> Result<(), InputError> {
        Ok(())
    }
    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        Ok(None)
    }
}

#[tokio::test]
async fn macro_toggle_uses_the_internal_engine() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let engine = MacroEngine::new(
        MacroDefinition {
            hotkey: "F10".to_owned(),
            actions: vec![MacroAction::Delay {
                duration_ms: 60_000,
            }],
            repeat: RepeatMode::Once,
            target_window: None,
        },
        Box::new(NoopBackend),
    );
    let server = bind(store, Some(engine)).await;
    let token = pair(&server).await;
    let store = PairedDevices::load(&server.devices_path()).unwrap();
    let url = format!("ws://127.0.0.1:{}/mobile", server.port());
    let (mut stream, _) = connect_async(url).await.unwrap();
    stream.send(Message::Text(json!({
        "type": "auth", "v": 1, "pc_id": store.pc_id(), "device_id": "phone-1", "token": token,
    }).to_string().into())).await.unwrap();
    assert_eq!(receive_json(&mut stream).await["type"], "ready");
    let mut peer = open_webrtc(stream).await;
    assert_eq!(peer.receive_snapshot().await["type"], "waiting");

    peer.send(json!({"type": "macro_toggle"})).await;
    assert_eq!(
        peer.receive().await,
        json!({"type": "result", "status": "sent"})
    );
    assert_eq!(server.macro_state(), MacroState::Running);
    peer.send(json!({"type": "macro_toggle"})).await;
    assert_eq!(
        peer.receive().await,
        json!({"type": "result", "status": "sent"})
    );
    assert_eq!(server.macro_state(), MacroState::Paused);

    server.stop().await.unwrap();
}

#[tokio::test]
async fn reconnect_uses_current_interactive_state_in_captcha_snapshot() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    server.set_interactive(true).await.unwrap();
    server
        .publish_appeared(
            31,
            &crate::capture::Frame {
                width: 1,
                height: 1,
                gray: vec![0],
                captured_at_ms: 1_000,
                origin_x: 0,
                origin_y: 0,
            },
            1_000,
        )
        .unwrap();
    server.set_interactive(false).await.unwrap();
    let token = pair(&server).await;

    let mut peer = authenticate(&server, &token).await;
    let snapshot = peer.receive_snapshot().await;

    assert_eq!(snapshot["type"], "captcha");
    assert_eq!(snapshot["interactive"], false);
    server.stop().await.unwrap();
}

#[derive(Clone, Copy)]
enum RaceRole {
    Macro,
    Relay,
}

struct RaceBackend {
    role: RaceRole,
    macro_started: Arc<AtomicBool>,
    click_after_macro: Arc<AtomicBool>,
}

impl RaceBackend {
    fn record(&self) {
        match self.role {
            RaceRole::Macro => {
                self.macro_started.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(50));
            }
            RaceRole::Relay => {
                if self.macro_started.load(Ordering::SeqCst) {
                    self.click_after_macro.store(true, Ordering::SeqCst);
                }
            }
        }
    }
}

impl InputBackend for RaceBackend {
    fn key_down(&mut self, _key: Key) -> Result<(), InputError> {
        self.record();
        Ok(())
    }
    fn key_up(&mut self, _key: Key) -> Result<(), InputError> {
        Ok(())
    }
    fn mouse_down(&mut self, _button: MouseButton) -> Result<(), InputError> {
        self.record();
        Ok(())
    }
    fn mouse_up(&mut self, _button: MouseButton) -> Result<(), InputError> {
        Ok(())
    }
    fn mouse_move(&mut self, _x: i32, _y: i32, _relative: bool) -> Result<(), InputError> {
        Ok(())
    }
    fn release_all(&mut self) -> Result<(), InputError> {
        Ok(())
    }
    fn health(&mut self) -> Result<(), InputError> {
        Ok(())
    }
    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        Ok(None)
    }
}

#[tokio::test]
async fn click_never_executes_after_macro_starts() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let macro_started = Arc::new(AtomicBool::new(false));
    let click_after_macro = Arc::new(AtomicBool::new(false));
    let engine = MacroEngine::new(
        MacroDefinition {
            hotkey: "F10".to_owned(),
            actions: vec![
                MacroAction::Key {
                    key: Key::A,
                    pressed: true,
                },
                MacroAction::Delay {
                    duration_ms: 60_000,
                },
            ],
            repeat: RepeatMode::Once,
            target_window: None,
        },
        Box::new(RaceBackend {
            role: RaceRole::Macro,
            macro_started: macro_started.clone(),
            click_after_macro: click_after_macro.clone(),
        }),
    );
    let server = MobileServer::bind_with_input(
        config(),
        store,
        Some(engine),
        Some(Box::new(RaceBackend {
            role: RaceRole::Relay,
            macro_started: macro_started.clone(),
            click_after_macro: click_after_macro.clone(),
        })),
    )
    .await
    .unwrap();
    loopback(&server);
    server.set_interactive(true).await.unwrap();
    server
        .publish_appeared(
            31,
            &crate::capture::Frame {
                width: 1,
                height: 1,
                gray: vec![0],
                captured_at_ms: 1_000,
                origin_x: 0,
                origin_y: 0,
            },
            1_000,
        )
        .unwrap();
    let token = pair(&server).await;
    let mut click = authenticate(&server, &token).await;
    let mut toggle = authenticate(&server, &token).await;

    let (click_result, toggle_result) = tokio::join!(
        async {
            click
                .send(json!({"type": "click", "frame_id": 31, "x": 0.5, "y": 0.5}))
                .await;
            click.receive_result().await
        },
        async {
            toggle.send(json!({"type": "macro_toggle"})).await;
            toggle.receive_result().await
        },
    );

    assert_eq!(click_result["type"], "result");
    assert_eq!(toggle_result["status"], "sent");
    assert!(!click_after_macro.load(Ordering::SeqCst));
    server.stop().await.unwrap();
}

fn gray_frame(width: u32, height: u32, gray: Vec<u8>) -> crate::capture::Frame {
    crate::capture::Frame {
        width,
        height,
        gray,
        captured_at_ms: 1_000,
        origin_x: 0,
        origin_y: 0,
    }
}

#[tokio::test]
async fn failed_live_encode_does_not_consume_dedup() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    server
        .publish_appeared(1, &gray_frame(1, 1, vec![0]), 1_000)
        .unwrap();
    let token = pair(&server).await;
    let mut viewer = authenticate(&server, &token).await;
    // The client counts as a viewer once the desktop has registered it, which the
    // snapshot proves.
    viewer.receive_snapshot().await;

    assert!(server.publish_live(2, &gray_frame(2, 1, vec![7])).is_err());

    assert!(server.publish_live(3, &gray_frame(1, 1, vec![7])).unwrap());
    server.stop().await.unwrap();
}

#[tokio::test]
async fn captcha_frames_flow_over_data_channels() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    let token = pair(&server).await;
    let mut peer = authenticate(&server, &token).await;
    assert_eq!(peer.receive_snapshot().await["type"], "waiting");

    server
        .publish_appeared(5, &gray_frame(4, 2, vec![10; 8]), 1_000)
        .unwrap();
    let appeared = peer.receive().await;
    assert_eq!(
        (&appeared["event"], &appeared["frame_id"]),
        (&json!("appeared"), &json!(5))
    );
    assert!(appeared.get("image").is_none());
    let (header, jpeg) = peer.receive_frame().await;
    assert_eq!(
        (header.kind, header.width, header.height, header.frame_id),
        (FrameKind::Appeared, 4, 2, 5)
    );
    assert_eq!(jpeg[..2], [0xFF, 0xD8]);

    assert!(
        server
            .publish_live(6, &gray_frame(4, 2, vec![200; 8]))
            .unwrap()
    );
    let (header, _) = peer.receive_frame().await;
    assert_eq!((header.kind, header.frame_id), (FrameKind::Updated, 6));

    assert!(server.publish_gone());
    let gone = peer.receive().await;
    assert_eq!(gone["event"], "gone");
    // The phone keeps a picture newer than this as the next session's first frame.
    assert_eq!(gone["frame_id"], 6);
    let (header, jpeg) = peer.receive_frame().await;
    assert_eq!((header.kind, header.frame_id), (FrameKind::Gone, 6));
    assert!(jpeg.is_empty());
    server.stop().await.unwrap();
}

#[tokio::test]
async fn websocket_only_carries_signaling_after_auth() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    let token = pair(&server).await;
    let store = PairedDevices::load(&server.devices_path()).unwrap();
    let url = format!("ws://127.0.0.1:{}/mobile", server.port());
    let (mut stream, _) = connect_async(url).await.unwrap();
    stream.send(Message::Text(json!({
        "type": "auth", "v": 1, "pc_id": store.pc_id(), "device_id": "phone-1", "token": token,
    }).to_string().into())).await.unwrap();

    let ready = receive_json(&mut stream).await;
    assert_eq!(ready["features"], json!(["webrtc"]));
    stream
        .send(Message::Text(
            json!({"type": "macro_toggle"}).to_string().into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        receive_json(&mut stream).await,
        json!({"type": "result", "status": "use_webrtc"})
    );
    let mut peer = open_webrtc(stream).await;
    assert_eq!(peer.receive_snapshot().await["type"], "waiting");
    server.stop().await.unwrap();
}

#[tokio::test]
async fn reconnect_resends_snapshot_and_latest_jpeg_on_a_newer_pc_session() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    let token = pair(&server).await;
    let mut first = authenticate(&server, &token).await;
    first.receive_snapshot().await;
    server
        .publish_appeared(5, &gray_frame(4, 2, vec![10; 8]), 1_000)
        .unwrap();
    first.receive_frame().await;
    let first_session = first.pc_session;
    drop(first);

    let mut second = authenticate(&server, &token).await;
    let snapshot = second.receive_snapshot().await;
    let (header, jpeg) = second.receive_frame().await;

    assert!(second.pc_session > first_session);
    assert_eq!(
        (&snapshot["event"], &snapshot["frame_id"]),
        (&json!("appeared"), &json!(5))
    );
    assert!(snapshot.get("image").is_none());
    assert_eq!((header.frame_id, header.width, header.height), (5, 4, 2));
    assert_eq!(jpeg[..2], [0xFF, 0xD8]);
    server.stop().await.unwrap();
}

#[tokio::test]
async fn unanswered_offer_times_out_and_is_replaced_at_once() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    let token = pair(&server).await;
    server.set_webrtc_config(WebRtcConfig {
        include_loopback: true,
        open_timeout: Duration::from_millis(300),
        ..WebRtcConfig::default()
    });
    let mut stream = authenticate_socket(&server, &token).await;
    stream
        .send(Message::Text(webrtc_ready_message(true).to_string().into()))
        .await
        .unwrap();

    let mut offers = Vec::new();
    let mut errors = Vec::new();
    while offers.len() < 2 {
        let message = receive_json(&mut stream).await;
        match message["type"].as_str() {
            Some("webrtc_offer") => offers.push(message["pc_session"].as_u64().unwrap()),
            Some("webrtc_error") => errors.push(message),
            _ => {}
        }
    }

    assert_eq!(
        errors,
        [
            json!({"type": "webrtc_error", "v": 1, "pc_session": offers[0], "reason": "open_timeout"})
        ]
    );
    assert!(offers[1] > offers[0]);
    assert_eq!(
        server.connections().last_error.as_deref(),
        Some("open_timeout")
    );
    server.stop().await.unwrap();
}

#[tokio::test]
async fn closed_peer_is_reported_and_replaced() {
    let directory = tempdir().unwrap();
    let store = PairedDevices::load(&directory.path().join("paired_devices.json")).unwrap();
    let server = bind(store, None).await;
    let token = pair(&server).await;
    let mut peer = authenticate(&server, &token).await;
    peer.receive_snapshot().await;
    assert_eq!(server.connections().webrtc_open, 1);

    peer.peer.close().await;

    let error = peer.receive_ws().await;
    assert_eq!(error["type"], "webrtc_error");
    assert_eq!(error["pc_session"], peer.pc_session);
    let offer = peer.receive_ws().await;
    assert_eq!(offer["type"], "webrtc_offer");
    assert!(offer["pc_session"].as_u64().unwrap() > peer.pc_session);
    assert_eq!(server.connections().webrtc_open, 0);
    server.stop().await.unwrap();
}
