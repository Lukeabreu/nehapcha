//! Owns every service and connects them: one captcha event reaches the phone, the notification
//! hub, the sound and the macro, and a failing service only shows up as health or an event.

use std::{
    fs,
    net::{IpAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;

use crate::{
    audio::player::{AlertAudio, RodioAudio},
    captcha::session::{CaptchaEvent, CaptchaEventKind, FrameIds, SessionIds},
    capture::MonitorInfo,
    config::{
        self, AppConfig, CaptureMode, InputBackendKind, Locale,
        model::{
            MAX_MONITOR_NAME_CHARS, MAX_STREAM_FPS, MAX_VOLUME, MIN_INTERVAL_MS, is_valid_hotkey,
        },
    },
    hotkey::HotkeyListener,
    input::model::{InputBackend, SharedInput, SharedInputBackend, UnavailableInput},
    macro_engine::{
        control::{MacroCommand, MacroControl},
        engine::MacroEngine,
        model::{MacroAction, MacroDefinition, MacroState, RepeatMode},
    },
    mobile::{
        devices::PairedDevices,
        server::{MobileServer, MobileServerConfig},
    },
    monitor::{Monitor, MonitorMessage, MonitorSettings},
    notifications::{
        ChannelHealth, Clock, NotifyError, SystemClock, TEST_ALERT_TTL_MS,
        hub::NotificationHub,
        ntfy::{NtfyChannelsNotifier, NtfyNotifier, NtfyRequest, send_ntfy, server_address},
        ntfy_channels::{NtfyChannelSummary, NtfyChannels, TelegramSettings, WhatsappSettings},
        secrets::KeyringSecretStore,
        telegram::TelegramNotifier,
        whatsapp::{WhatsAppEvent, WhatsAppNotifier, mask_recipient, normalize_recipient},
    },
};

pub const EVENT_CAPTCHA: &str = "captcha://event";
pub const EVENT_MACRO: &str = "macro://state";
pub const EVENT_MOBILE: &str = "mobile://state";
pub const EVENT_HEALTH: &str = "notification://health";
pub const EVENT_AUDIO_ERROR: &str = "audio://error";
pub const EVENT_WHATSAPP: &str = "whatsapp://event";

const ALERT_WAV: &[u8] = include_bytes!("../../assets/alert.wav");
const SECRET_SERVICE: &str = "Nehapcha";
const MAX_MACRO_ACTIONS: usize = 1024;
const MAX_DELAY_MS: u64 = 3_600_000;
const MAX_REPEAT_SECONDS: u64 = 3_600;
const MAX_TITLE_CHARS: usize = 256;

type CommandResult<T> = Result<T, String>;

// ---------------------------------------------------------------------------------------------
// Views sent to the UI. None of them carries a captcha image, a token, a full topic or auth state.

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectorStatus {
    pub running: bool,
    pub captcha_present: bool,
    pub session_id: Option<u64>,
    pub last_error: Option<String>,
    /// The configured monitor is gone and the primary one is captured instead.
    pub monitor_fallback: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaEventView {
    pub kind: CaptchaEventKind,
    pub session_id: u64,
    pub occurred_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaPayload {
    pub detector: DetectorStatus,
    pub event: Option<CaptchaEventView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MacroStateView {
    Stopped,
    Running,
    PausePending,
    Paused,
    Faulted,
    Unavailable,
}

impl From<MacroState> for MacroStateView {
    fn from(state: MacroState) -> Self {
        match state {
            MacroState::Stopped => Self::Stopped,
            MacroState::Running => Self::Running,
            MacroState::PausePending => Self::PausePending,
            MacroState::Paused => Self::Paused,
            MacroState::Faulted => Self::Faulted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroStatePayload {
    pub state: MacroStateView,
    pub hotkey_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroSnapshot {
    pub definition: MacroDefinition,
    pub state: MacroStatePayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub id: String,
    pub push_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileView {
    pub available: bool,
    pub error: Option<String>,
    pub port: Option<u16>,
    pub interactive: bool,
    pub authenticated: usize,
    pub webrtc_open: usize,
    pub last_webrtc_error: Option<String>,
    pub devices: Vec<DeviceView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingView {
    /// The `neha-captcha-pair` JSON drawn as the QR; it holds a short-lived pairing token.
    pub payload: String,
    pub url: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthView {
    pub channel: String,
    #[serde(flatten)]
    pub health: ChannelHealth,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhonePushView {
    pub enabled: bool,
    pub server: String,
    pub phones_with_alerts: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramView {
    pub enabled: bool,
    pub chat_id_masked: Option<String>,
    pub token_saved: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppView {
    pub available: bool,
    pub enabled: bool,
    pub recipient_masked: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationsView {
    pub phone_push: PhonePushView,
    pub channels: Vec<NtfyChannelSummary>,
    pub channels_error: Option<String>,
    pub telegram: TelegramView,
    pub whatsapp: WhatsAppView,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum WhatsAppEventView {
    Qr { qr: String },
    PairingCode { code: String },
    Ready { me_masked: String },
    Disconnected { will_reconnect: bool },
    LoggedOut,
    Failed { code: String },
}

impl From<WhatsAppEvent> for WhatsAppEventView {
    fn from(event: WhatsAppEvent) -> Self {
        match event {
            WhatsAppEvent::Qr { qr } => Self::Qr { qr },
            WhatsAppEvent::PairingCode { code } => Self::PairingCode { code },
            WhatsAppEvent::Ready { me_masked } => Self::Ready { me_masked },
            WhatsAppEvent::Disconnected { will_reconnect } => Self::Disconnected { will_reconnect },
            WhatsAppEvent::LoggedOut => Self::LoggedOut,
            WhatsAppEvent::Failed { code } => Self::Failed { code },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioErrorPayload {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundSettings {
    pub enabled: bool,
    pub volume: u32,
    pub repeat_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSettings {
    pub mode: CaptureMode,
    pub window_title: String,
    pub interval_ms: u64,
    /// A monitor name from `capture_monitors`; `None` is the Windows primary monitor.
    pub monitor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub locale: Locale,
    pub sound: SoundSettings,
    pub capture: CaptureSettings,
    pub stream_fps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputView {
    pub backend: InputBackendKind,
    /// False off Windows, where no backend can type.
    pub supported: bool,
    /// Why the chosen backend is not connected; nothing types until it is fixed.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub settings: SettingsView,
    pub config_warnings: Vec<String>,
    pub detector: DetectorStatus,
    #[serde(rename = "macro")]
    pub macro_snapshot: MacroSnapshot,
    pub mobile: MobileView,
    pub input: InputView,
    pub notifications: NotificationsView,
    pub health: Vec<HealthView>,
    pub audio_error: Option<String>,
}

// ---------------------------------------------------------------------------------------------

struct AppPaths {
    config: PathBuf,
    macro_definition: PathBuf,
    sound: PathBuf,
}

struct AudioSlot {
    player: Option<AlertAudio>,
    error: Option<String>,
}

struct InputSlot {
    backend: InputBackendKind,
    /// The VIIPER connection the macro and the phone share, while VIIPER is connected.
    viiper: Option<SharedInput>,
    error: Option<String>,
}

struct DetectorSlot {
    generation: u64,
    monitor: Option<Monitor>,
    status: DetectorStatus,
}

struct Inner {
    app: AppHandle,
    paths: AppPaths,
    host_name: String,
    config: Arc<Mutex<AppConfig>>,
    config_write: Mutex<()>,
    config_warnings: Vec<String>,
    macro_definition: Mutex<MacroDefinition>,
    macro_control: Arc<MacroControl>,
    input: Mutex<InputSlot>,
    /// Held while an engine is built and installed, so a macro save cannot undo an input switch.
    input_switch: tokio::sync::Mutex<()>,
    mobile: Option<Arc<MobileServer>>,
    mobile_error: Mutex<Option<String>>,
    hub: NotificationHub,
    phone_push: Arc<NtfyNotifier>,
    channels: Option<Arc<Mutex<NtfyChannels>>>,
    channels_error: Option<String>,
    telegram: Arc<TelegramNotifier>,
    whatsapp: Option<Arc<WhatsAppNotifier>>,
    audio: Mutex<AudioSlot>,
    detector: Mutex<DetectorSlot>,
    session_ids: SessionIds,
    frame_ids: FrameIds,
    monitor_tx: mpsc::UnboundedSender<(u64, MonitorMessage)>,
    hotkey: Mutex<Option<HotkeyListener>>,
    hotkey_error: Mutex<Option<String>>,
    hotkey_tx: mpsc::UnboundedSender<()>,
}

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

impl AppState {
    /// Must run inside the Tauri async runtime: the hub, the mobile server and the macro
    /// scheduler spawn their tasks on it.
    pub async fn start(app: AppHandle) -> Self {
        let data_dir = config::legacy::default_destination_dir()
            .or_else(|| app.path().app_data_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let _ = fs::create_dir_all(&data_dir);
        let paths = AppPaths {
            config: data_dir.join("config.toml"),
            macro_definition: data_dir.join("macro.json"),
            sound: data_dir.join("sounds").join("alert.wav"),
        };
        let mut config_warnings = Vec::new();
        import_legacy_once(&data_dir, &paths.config, &mut config_warnings);
        let app_config = match config::load_or_default(&paths.config) {
            Ok(loaded) => {
                config_warnings.extend(
                    loaded
                        .warnings
                        .iter()
                        .map(|warning| format!("{}: {}", warning.field, warning.message)),
                );
                loaded.config
            }
            Err(error) => {
                config_warnings.push(format!("{error}; defaults are in use until it is fixed"));
                AppConfig::default()
            }
        };
        let mut definition = load_macro(&paths.macro_definition);
        definition.hotkey = app_config.r#macro.hotkey.clone();
        let _ = install_default_sound(&paths.sound);

        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let server_config = MobileServerConfig::default();
        let host_name = server_config.name.clone();
        let input_backend = app_config.input.backend;
        let (input_set, input_error) = match tauri::async_runtime::spawn_blocking(move || {
            connect_input(input_backend)
        })
        .await
        {
            Ok(Ok(set)) => (set, None),
            Ok(Err(error)) => (InputSet::unavailable(&error), Some(error)),
            Err(_) => {
                let error = "the input could not be started".to_owned();
                (InputSet::unavailable(&error), Some(error))
            }
        };
        let macro_control = Arc::new(MacroControl::with_shared_input(
            MacroEngine::new(definition.clone(), input_set.engine),
            Some(input_set.phone),
        ));
        let input = InputSlot {
            backend: input_backend,
            viiper: input_set.viiper,
            error: input_error,
        };
        let (mobile, mobile_error) =
            match PairedDevices::load(&data_dir.join("paired_devices.json")) {
                Ok(devices) => {
                    match MobileServer::bind_with_control(
                        server_config,
                        devices,
                        Some(macro_control.clone()),
                    )
                    .await
                    {
                        Ok(server) => (Some(Arc::new(server)), None),
                        Err(_) => (None, Some("the mobile server could not listen".to_owned())),
                    }
                }
                Err(_) => (
                    None,
                    Some("paired_devices.json could not be read; it was left untouched".to_owned()),
                ),
            };
        let config = Arc::new(Mutex::new(app_config.clone()));
        if let Some(mobile) = mobile.as_ref() {
            mobile.set_foreground(cfg!(windows));
            apply_mobile_config(mobile, &app_config);
            let _ = mobile.set_interactive(app_config.mobile.interactive).await;
            install_push_tester(mobile, config.clone(), clock.clone(), host_name.clone());
        }

        let hub = NotificationHub::new(clock.clone());
        hub.set_host_name(host_name.clone());
        let topics_source = mobile.clone();
        let phone_push = Arc::new(
            NtfyNotifier::new(
                Arc::new(move || {
                    topics_source
                        .as_ref()
                        .map(|mobile| mobile.push_topics())
                        .unwrap_or_default()
                }),
                clock.clone(),
            )
            .expect("the HTTP client must start"),
        );
        phone_push.configure(
            app_config.notifications.push_enabled,
            &app_config.notifications.push_server,
        );
        hub.register(phone_push.clone());

        let (channels, channels_error) =
            match NtfyChannels::load(&data_dir.join("notification_channels.json")) {
                Ok(channels) => (Some(Arc::new(Mutex::new(channels))), None),
                Err(_) => (
                    None,
                    Some(
                        "notification_channels.json could not be read; it was left untouched"
                            .to_owned(),
                    ),
                ),
            };
        let (telegram_settings, whatsapp_settings) = channels
            .as_ref()
            .map(|channels| {
                let channels = lock(channels);
                (channels.telegram().clone(), channels.whatsapp().clone())
            })
            .unwrap_or_default();
        if let Some(channels) = channels.as_ref()
            && let Ok(notifier) = NtfyChannelsNotifier::new(channels.clone(), clock.clone())
        {
            hub.register(Arc::new(notifier));
        }
        let telegram = Arc::new(
            TelegramNotifier::new(
                Arc::new(KeyringSecretStore::new(SECRET_SERVICE)),
                clock.clone(),
            )
            .expect("the HTTP client must start"),
        );
        telegram.configure(
            telegram_settings.enabled,
            telegram_settings.chat_id.as_deref(),
        );
        hub.register(telegram.clone());

        let whatsapp = whatsapp_notifier(&data_dir.join("whatsapp-auth"), clock.clone());
        if let Some(whatsapp) = whatsapp.as_ref() {
            whatsapp.configure(
                whatsapp_settings.enabled,
                whatsapp_settings.recipient.as_deref(),
            );
            hub.register(whatsapp.clone());
        }

        let audio = match build_audio(&app_config, &paths.sound) {
            Ok(player) => AudioSlot {
                player: Some(player),
                error: None,
            },
            Err(message) => AudioSlot {
                player: None,
                error: Some(message),
            },
        };

        let (monitor_tx, monitor_rx) = mpsc::unbounded_channel();
        let (hotkey_tx, hotkey_rx) = mpsc::unbounded_channel();
        let state = Self {
            inner: Arc::new(Inner {
                app,
                paths,
                host_name,
                config,
                config_write: Mutex::new(()),
                config_warnings,
                macro_definition: Mutex::new(definition.clone()),
                macro_control,
                input: Mutex::new(input),
                input_switch: tokio::sync::Mutex::new(()),
                mobile,
                mobile_error: Mutex::new(mobile_error),
                hub,
                phone_push,
                channels,
                channels_error,
                telegram,
                whatsapp,
                audio: Mutex::new(audio),
                detector: Mutex::new(DetectorSlot {
                    generation: 0,
                    monitor: None,
                    status: DetectorStatus {
                        running: false,
                        captcha_present: false,
                        session_id: None,
                        last_error: None,
                        monitor_fallback: false,
                    },
                }),
                session_ids: SessionIds::starting_after(now_ms()),
                frame_ids: FrameIds::default(),
                monitor_tx,
                hotkey: Mutex::new(None),
                hotkey_error: Mutex::new(None),
                hotkey_tx,
            }),
        };
        state.register_hotkey(&definition.hotkey);
        state.spawn_background(monitor_rx, hotkey_rx);
        state
    }

    fn emit<T: Serialize + Clone>(&self, event: &str, payload: T) {
        let _ = self.inner.app.emit(event, payload);
    }

    fn mobile(&self) -> CommandResult<&Arc<MobileServer>> {
        self.inner.mobile.as_ref().ok_or_else(|| {
            lock(&self.inner.mobile_error)
                .clone()
                .unwrap_or_else(|| "the mobile server is not running".to_owned())
        })
    }

    fn config(&self) -> AppConfig {
        lock(&self.inner.config).clone()
    }

    fn update_config(&self, change: impl FnOnce(&mut AppConfig)) -> CommandResult<AppConfig> {
        // Read, change and write as one step, so two saves never drop each other's change.
        let _writing = lock(&self.inner.config_write);
        let mut updated = self.config();
        change(&mut updated);
        config::save_atomic(&self.inner.paths.config, &updated)
            .map_err(|_| "the settings could not be saved".to_owned())?;
        *lock(&self.inner.config) = updated.clone();
        Ok(updated)
    }

    // -- background ---------------------------------------------------------------------------

    fn spawn_background(
        &self,
        mut monitor_rx: mpsc::UnboundedReceiver<(u64, MonitorMessage)>,
        mut hotkey_rx: mpsc::UnboundedReceiver<()>,
    ) {
        let state = self.clone();
        tauri::async_runtime::spawn(async move {
            while let Some((generation, message)) = monitor_rx.recv().await {
                state.on_monitor(generation, message).await;
            }
        });

        let state = self.clone();
        tauri::async_runtime::spawn(async move {
            while hotkey_rx.recv().await.is_some() {
                let _ = state.macro_command(MacroCommand::Toggle).await;
            }
        });

        let state = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut last_macro = None;
            let mut last_mobile = None;
            let mut last_health = None;
            let mut tick: u64 = 0;
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                tick = tick.wrapping_add(1);
                let macro_state = state.macro_state();
                if last_macro.as_ref() != Some(&macro_state) {
                    if last_macro.is_some()
                        && let Ok(mobile) = state.mobile()
                    {
                        mobile.notify_state();
                    }
                    state.emit(EVENT_MACRO, macro_state.clone());
                    last_macro = Some(macro_state);
                }
                if tick.is_multiple_of(5) {
                    state.tick_audio();
                }
                if tick.is_multiple_of(10) {
                    let mobile = state.mobile_view();
                    if last_mobile.as_ref() != Some(&mobile) {
                        state.emit(EVENT_MOBILE, mobile.clone());
                        last_mobile = Some(mobile);
                    }
                }
                if tick.is_multiple_of(50) {
                    let health = state.health().await;
                    if last_health.as_ref() != Some(&health) {
                        state.emit(EVENT_HEALTH, health.clone());
                        last_health = Some(health);
                    }
                }
            }
        });

        if let Some(whatsapp) = self.inner.whatsapp.as_ref() {
            let mut events = whatsapp.subscribe();
            let state = self.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(event) => state.emit(EVENT_WHATSAPP, WhatsAppEventView::from(event)),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }
    }

    async fn on_monitor(&self, generation: u64, message: MonitorMessage) {
        let mut event_view = None;
        {
            let mut slot = lock(&self.inner.detector);
            if slot.generation != generation {
                return;
            }
            match &message {
                MonitorMessage::Event(event) => {
                    let appeared = event.kind == CaptchaEventKind::Appeared;
                    slot.status.captcha_present = appeared;
                    slot.status.session_id = appeared.then_some(event.session_id);
                    event_view = Some(CaptchaEventView {
                        kind: event.kind,
                        session_id: event.session_id,
                        occurred_at_ms: event.occurred_at_ms,
                        expires_at_ms: event.expires_at_ms,
                    });
                }
                MonitorMessage::CaptureFailed(error) => {
                    slot.status.last_error = Some(error.clone())
                }
                MonitorMessage::CaptureRecovered => slot.status.last_error = None,
                MonitorMessage::MonitorFallback(fallback) => {
                    slot.status.monitor_fallback = *fallback
                }
                MonitorMessage::MobileFailed(error) => {
                    *lock(&self.inner.mobile_error) = Some(error.clone());
                }
                MonitorMessage::Stopped(error) => {
                    slot.status.running = false;
                    slot.status.captcha_present = false;
                    slot.status.session_id = None;
                    slot.status.monitor_fallback = false;
                    if error.is_some() {
                        slot.status.last_error = error.clone();
                    }
                    slot.monitor.take();
                }
            }
        }
        if let MonitorMessage::Event(event) = &message {
            self.dispatch(event).await;
        }
        if matches!(message, MonitorMessage::MobileFailed(_)) {
            self.emit(EVENT_MOBILE, self.mobile_view());
            return;
        }
        self.emit(
            EVENT_CAPTCHA,
            CaptchaPayload {
                detector: self.detector_status(),
                event: event_view,
            },
        );
    }

    /// The phone was told by the detector thread already; the rest happens here, each part on
    /// its own so one failure leaves the others working.
    async fn dispatch(&self, event: &CaptchaEvent) {
        let pause = (event.kind == CaptchaEventKind::Appeared).then(|| {
            let state = self.clone();
            tauri::async_runtime::spawn(async move {
                if matches!(state.inner.macro_control.state(), MacroState::Running) {
                    let _ = state.macro_command(MacroCommand::Pause).await;
                }
            })
        });
        self.inner.hub.publish(event);
        if self.config().audio.enabled {
            let result = {
                let mut audio = lock(&self.inner.audio);
                audio.player.as_mut().map(|player| player.on_event(event))
            };
            if let Some(Err(error)) = result {
                self.audio_failed(error.to_string());
            }
        }
        if let Some(pause) = pause {
            let _ = pause.await;
        }
    }

    fn tick_audio(&self) {
        let result = {
            let mut audio = lock(&self.inner.audio);
            audio.player.as_mut().map(|player| player.tick(now_ms()))
        };
        if let Some(Err(error)) = result {
            self.audio_failed(error.to_string());
        }
    }

    fn audio_failed(&self, message: String) {
        lock(&self.inner.audio).error = Some(message.clone());
        self.emit(EVENT_AUDIO_ERROR, AudioErrorPayload { message });
    }

    fn register_hotkey(&self, hotkey: &str) {
        let mut slot = lock(&self.inner.hotkey);
        slot.take();
        let sender = self.inner.hotkey_tx.clone();
        match HotkeyListener::listen(hotkey, move || {
            let _ = sender.send(());
        }) {
            Ok(listener) => {
                *slot = Some(listener);
                *lock(&self.inner.hotkey_error) = None;
            }
            Err(error) => *lock(&self.inner.hotkey_error) = Some(error.to_string()),
        }
    }

    pub async fn shutdown(&self) {
        let monitor = lock(&self.inner.detector).monitor.take();
        if let Some(monitor) = monitor {
            let _ = tauri::async_runtime::spawn_blocking(move || monitor.stop()).await;
        }
        lock(&self.inner.hotkey).take();
        if matches!(self.inner.macro_control.state(), MacroState::Running) {
            let _ = self.inner.macro_control.command(MacroCommand::Pause).await;
        }
        let viiper = lock(&self.inner.input).viiper.take();
        if let Some(viiper) = viiper {
            let _ = tauri::async_runtime::spawn_blocking(move || close_input(&viiper)).await;
        }
        if let Ok(mobile) = self.mobile() {
            let _ = mobile.stop().await;
        }
        if let Some(whatsapp) = self.inner.whatsapp.as_ref() {
            whatsapp.shutdown().await;
        }
    }

    // -- snapshot -------------------------------------------------------------------------------

    pub async fn snapshot(&self) -> AppSnapshot {
        AppSnapshot {
            settings: self.settings(),
            config_warnings: self.inner.config_warnings.clone(),
            detector: self.detector_status(),
            macro_snapshot: self.macro_snapshot(),
            mobile: self.mobile_view(),
            input: self.input_view(),
            notifications: self.notifications(),
            health: self.health().await,
            audio_error: lock(&self.inner.audio).error.clone(),
        }
    }

    // -- settings -------------------------------------------------------------------------------

    pub fn settings(&self) -> SettingsView {
        let config = self.config();
        SettingsView {
            locale: config.locale,
            sound: SoundSettings {
                enabled: config.audio.enabled,
                volume: config.audio.volume,
                repeat_seconds: config.audio.repeat_seconds,
            },
            capture: CaptureSettings {
                mode: config.capture.mode,
                window_title: config.capture.window_title,
                interval_ms: config.capture.interval_ms,
                monitor: config.capture.monitor,
            },
            stream_fps: config.mobile.stream_fps,
        }
    }

    pub async fn update_settings(&self, settings: SettingsView) -> CommandResult<SettingsView> {
        if settings.sound.volume > MAX_VOLUME {
            return Err("the volume must be between 0 and 100".to_owned());
        }
        if settings.sound.repeat_seconds > MAX_REPEAT_SECONDS {
            return Err("the repeat interval must be at most 3600 seconds".to_owned());
        }
        if settings.capture.interval_ms < MIN_INTERVAL_MS || settings.capture.interval_ms > 10_000 {
            return Err("the capture interval must be between 50 and 10000 ms".to_owned());
        }
        if settings.stream_fps > MAX_STREAM_FPS {
            return Err("the stream rate must be between 0 and 30 fps".to_owned());
        }
        let title = settings.capture.window_title.trim().to_owned();
        if title.contains('\0') || title.chars().count() > MAX_TITLE_CHARS {
            return Err("the window title is not valid".to_owned());
        }
        if settings.capture.mode == CaptureMode::Window && title.is_empty() {
            return Err("window capture needs a window title".to_owned());
        }
        let monitor = settings
            .capture
            .monitor
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        if monitor.as_deref().is_some_and(|name| {
            name.contains('\0') || name.chars().count() > MAX_MONITOR_NAME_CHARS
        }) {
            return Err("the monitor is not valid".to_owned());
        }
        let previous = self.config();
        let updated = self.update_config(|config| {
            config.locale = settings.locale;
            config.audio.enabled = settings.sound.enabled;
            config.audio.volume = settings.sound.volume;
            config.audio.repeat_seconds = settings.sound.repeat_seconds;
            config.capture.mode = settings.capture.mode;
            config.capture.window_title = title.clone();
            config.capture.interval_ms = settings.capture.interval_ms;
            config.capture.monitor = monitor.clone();
            config.mobile.stream_fps = settings.stream_fps;
        })?;
        if previous.audio != updated.audio {
            let mut audio = lock(&self.inner.audio);
            let result = if audio.player.is_none() {
                build_audio(&updated, &self.inner.paths.sound).map(|player| {
                    audio.player = Some(player);
                })
            } else {
                // Only an output that already failed is recreated; the player keeps the alert.
                let fresh_output = audio.error.is_some().then(RodioAudio::new);
                match audio.player.as_mut() {
                    Some(player) => {
                        let mut result = player
                            .reconfigure(&updated.audio, self.inner.paths.sound.clone(), now_ms())
                            .map_err(|error| error.to_string());
                        match fresh_output {
                            Some(Ok(output)) => player.replace_output(Box::new(output)),
                            Some(Err(error)) => result = Err(error.to_string()),
                            None => {}
                        }
                        if !updated.audio.enabled {
                            let _ = player.stop();
                        }
                        result
                    }
                    None => Ok(()),
                }
            };
            match result {
                Ok(()) => audio.error = None,
                Err(message) => {
                    audio.error = Some(message.clone());
                    drop(audio);
                    self.emit(EVENT_AUDIO_ERROR, AudioErrorPayload { message });
                }
            }
        }
        if let Ok(mobile) = self.mobile() {
            apply_mobile_config(mobile, &updated);
        }
        let capture_changed = previous.capture != updated.capture
            || previous.mobile.stream_fps != updated.mobile.stream_fps;
        if capture_changed && self.detector_status().running {
            self.stop_detector().await;
            self.start_detector()?;
        }
        Ok(self.settings())
    }

    pub fn test_sound(&self) -> CommandResult<()> {
        let audio = lock(&self.inner.audio);
        match audio.player.as_ref() {
            Some(player) => player.test().map_err(|error| error.to_string()),
            None => Err(audio
                .error
                .clone()
                .unwrap_or_else(|| "no sound output".to_owned())),
        }
    }

    pub fn stop_sound(&self) -> CommandResult<()> {
        let mut audio = lock(&self.inner.audio);
        match audio.player.as_mut() {
            Some(player) => player.stop().map_err(|error| error.to_string()),
            None => Ok(()),
        }
    }

    // -- detector -------------------------------------------------------------------------------

    /// Blocking: Windows enumerates the monitors.
    pub fn monitors(&self) -> CommandResult<Vec<MonitorInfo>> {
        crate::capture::list_monitors().map_err(|error| error.to_string())
    }

    pub fn detector_status(&self) -> DetectorStatus {
        lock(&self.inner.detector).status.clone()
    }

    pub fn start_detector(&self) -> CommandResult<DetectorStatus> {
        let config = self.config();
        let status = {
            let mut slot = lock(&self.inner.detector);
            if slot.monitor.is_some() {
                return Ok(slot.status.clone());
            }
            slot.generation = slot.generation.wrapping_add(1);
            let monitor = Monitor::start(
                slot.generation,
                MonitorSettings {
                    mode: config.capture.mode,
                    window_title: config.capture.window_title.clone(),
                    monitor: config.capture.monitor.clone(),
                    interval_ms: config.capture.interval_ms,
                    stream_fps: config.mobile.stream_fps,
                    host_name: self.inner.host_name.clone(),
                    session_ids: self.inner.session_ids.clone(),
                    frame_ids: self.inner.frame_ids.clone(),
                },
                self.inner.mobile.clone(),
                self.inner.monitor_tx.clone(),
            )?;
            slot.monitor = Some(monitor);
            slot.status = DetectorStatus {
                running: true,
                captcha_present: false,
                session_id: None,
                last_error: None,
                monitor_fallback: false,
            };
            slot.status.clone()
        };
        self.emit_detector();
        Ok(status)
    }

    pub async fn stop_detector(&self) -> DetectorStatus {
        let monitor = {
            let mut slot = lock(&self.inner.detector);
            slot.generation = slot.generation.wrapping_add(1);
            slot.status.running = false;
            slot.status.captcha_present = false;
            slot.status.session_id = None;
            slot.status.monitor_fallback = false;
            slot.monitor.take()
        };
        if let Some(monitor) = monitor {
            let _ = tauri::async_runtime::spawn_blocking(move || monitor.stop()).await;
        }
        // Without a detector nobody would ever say the captcha went away.
        if let Ok(mobile) = self.mobile() {
            mobile.publish_gone();
        }
        if let Some(player) = lock(&self.inner.audio).player.as_mut() {
            let _ = player.stop();
        }
        self.emit_detector();
        self.detector_status()
    }

    fn emit_detector(&self) {
        self.emit(
            EVENT_CAPTCHA,
            CaptchaPayload {
                detector: self.detector_status(),
                event: None,
            },
        );
    }

    // -- macro ----------------------------------------------------------------------------------

    pub fn macro_state(&self) -> MacroStatePayload {
        MacroStatePayload {
            state: self.inner.macro_control.state().into(),
            hotkey_error: lock(&self.inner.hotkey_error).clone(),
        }
    }

    fn emit_macro_state(&self) {
        if let Ok(mobile) = self.mobile() {
            mobile.notify_state();
        }
        self.emit(EVENT_MACRO, self.macro_state());
    }

    pub fn macro_snapshot(&self) -> MacroSnapshot {
        MacroSnapshot {
            definition: lock(&self.inner.macro_definition).clone(),
            state: self.macro_state(),
        }
    }

    pub async fn save_macro(&self, definition: MacroDefinition) -> CommandResult<MacroSnapshot> {
        validate_macro(&definition)?;
        if !matches!(
            self.inner.macro_control.state(),
            MacroState::Stopped | MacroState::Paused
        ) {
            return Err("stop the macro before changing it".to_owned());
        }
        let _switch = self.inner.input_switch.lock().await;
        let engine = MacroEngine::new(definition.clone(), self.engine_input());
        self.inner
            .macro_control
            .replace(engine, None)
            .await
            .map_err(|error| error.to_string())?;
        let previous_hotkey = lock(&self.inner.macro_definition).hotkey.clone();
        *lock(&self.inner.macro_definition) = definition.clone();
        if previous_hotkey != definition.hotkey {
            self.register_hotkey(&definition.hotkey);
        }
        self.emit_macro_state();
        let body = serde_json::to_vec_pretty(&definition)
            .map_err(|_| "the macro could not be saved".to_owned())?;
        config::store::write_bytes_atomic(&self.inner.paths.macro_definition, &body)
            .map_err(|_| "the macro is active but could not be saved to disk".to_owned())?;
        let hotkey = definition.hotkey.clone();
        self.update_config(|config| config.r#macro.hotkey = hotkey)?;
        Ok(self.macro_snapshot())
    }

    pub async fn macro_command(&self, command: MacroCommand) -> CommandResult<MacroStatePayload> {
        let result = self.inner.macro_control.command(command).await;
        self.emit_macro_state();
        result.map_err(|error| error.to_string())?;
        Ok(self.macro_state())
    }

    /// Stopping drops the running engine after it releases every key, then starts a fresh one.
    pub async fn stop_macro(&self) -> CommandResult<MacroStatePayload> {
        let _switch = self.inner.input_switch.lock().await;
        let definition = lock(&self.inner.macro_definition).clone();
        let engine = MacroEngine::new(definition, self.engine_input());
        let result = self.inner.macro_control.replace(engine, None).await;
        self.emit_macro_state();
        result.map_err(|error| error.to_string())?;
        Ok(self.macro_state())
    }

    // -- input ----------------------------------------------------------------------------------

    pub fn input_view(&self) -> InputView {
        input_view(&lock(&self.inner.input))
    }

    /// A new engine's input: the current backend, or one that refuses when it is not connected.
    fn engine_input(&self) -> Box<dyn InputBackend> {
        let slot = lock(&self.inner.input);
        match (slot.backend, slot.viiper.as_ref(), slot.error.as_deref()) {
            (_, _, Some(error)) => Box::new(UnavailableInput::new(error)),
            (InputBackendKind::Viiper, Some(viiper), None) => {
                Box::new(SharedInputBackend(viiper.clone()))
            }
            (InputBackendKind::Viiper, None, None) => {
                Box::new(UnavailableInput::new("VIIPER is not connected"))
            }
            (InputBackendKind::SendInput, _, None) => send_input(),
        }
    }

    /// Choosing the backend that is already connected changes nothing; choosing it again after
    /// it failed tries to connect once more.
    pub async fn set_input_backend(&self, backend: InputBackendKind) -> CommandResult<InputView> {
        let _switch = self.inner.input_switch.lock().await;
        {
            let slot = lock(&self.inner.input);
            if slot.backend == backend && slot.error.is_none() {
                return Ok(input_view(&slot));
            }
        }
        if !matches!(
            self.inner.macro_control.state(),
            MacroState::Stopped | MacroState::Paused
        ) {
            return Err("stop or pause the macro before changing the input".to_owned());
        }
        let set = tauri::async_runtime::spawn_blocking(move || connect_input(backend))
            .await
            .map_err(|_| "the input could not be started".to_owned())??;
        let definition = lock(&self.inner.macro_definition).clone();
        let engine = MacroEngine::new(definition, set.engine);
        if let Err(error) = self
            .inner
            .macro_control
            .replace(engine, Some(set.phone))
            .await
        {
            if let Some(viiper) = set.viiper {
                let _ = tauri::async_runtime::spawn_blocking(move || close_input(&viiper)).await;
            }
            self.emit_macro_state();
            return Err(error.to_string());
        }
        let previous = {
            let mut slot = lock(&self.inner.input);
            slot.backend = backend;
            slot.error = None;
            std::mem::replace(&mut slot.viiper, set.viiper)
        };
        if let Some(previous) = previous {
            let _ = tauri::async_runtime::spawn_blocking(move || close_input(&previous)).await;
        }
        self.emit_macro_state();
        self.update_config(|config| config.input.backend = backend)
            .map_err(|_| "the input changed but could not be saved to disk".to_owned())?;
        Ok(self.input_view())
    }

    // -- mobile ---------------------------------------------------------------------------------

    pub fn mobile_view(&self) -> MobileView {
        let error = lock(&self.inner.mobile_error).clone();
        match self.inner.mobile.as_ref() {
            Some(mobile) => {
                let connections = mobile.connections();
                MobileView {
                    available: true,
                    error,
                    port: Some(mobile.port()),
                    interactive: mobile.is_interactive(),
                    authenticated: connections.authenticated,
                    webrtc_open: connections.webrtc_open,
                    last_webrtc_error: connections.last_error,
                    devices: mobile
                        .paired_devices()
                        .into_iter()
                        .map(|device| DeviceView {
                            id: device.id,
                            push_enabled: device.push_enabled,
                        })
                        .collect(),
                }
            }
            None => MobileView {
                available: false,
                error,
                port: None,
                interactive: false,
                authenticated: 0,
                webrtc_open: 0,
                last_webrtc_error: None,
                devices: Vec::new(),
            },
        }
    }

    pub fn pairing_offer(&self) -> CommandResult<PairingView> {
        let mobile = self.mobile()?;
        let host = lan_address().ok_or_else(|| "no local network address was found".to_owned())?;
        let offer = mobile.make_pairing(&host.to_string(), now_ms() / 1_000);
        Ok(PairingView {
            payload: offer.to_json().to_string(),
            url: offer.url.clone(),
            expires_at: offer.expires_at,
        })
    }

    pub fn revoke_device(&self, device_id: &str) -> CommandResult<MobileView> {
        let revoked = self
            .mobile()?
            .revoke_device(device_id)
            .map_err(|_| "the device could not be removed".to_owned())?;
        if !revoked {
            return Err("that device is not paired".to_owned());
        }
        let view = self.mobile_view();
        self.emit(EVENT_MOBILE, view.clone());
        Ok(view)
    }

    pub async fn set_interactive(&self, interactive: bool) -> CommandResult<MobileView> {
        let result = self.mobile()?.set_interactive(interactive).await;
        let view = self.mobile_view();
        self.emit(EVENT_MOBILE, view.clone());
        self.emit_macro_state();
        result.map_err(|error| error.to_string())?;
        let applied = view.interactive;
        self.update_config(|config| config.mobile.interactive = applied)
            .map_err(|_| "phone typing changed but could not be saved".to_owned())?;
        Ok(view)
    }

    // -- notifications --------------------------------------------------------------------------

    pub fn notifications(&self) -> NotificationsView {
        let config = self.config();
        let (channels, telegram, whatsapp) = match self.inner.channels.as_ref() {
            Some(channels) => {
                let channels = lock(channels);
                (
                    channels
                        .list()
                        .iter()
                        .map(|channel| channel.summary())
                        .collect(),
                    channels.telegram().clone(),
                    channels.whatsapp().clone(),
                )
            }
            None => (
                Vec::new(),
                TelegramSettings::default(),
                WhatsappSettings::default(),
            ),
        };
        NotificationsView {
            phone_push: PhonePushView {
                enabled: config.notifications.push_enabled,
                server: config.notifications.push_server,
                phones_with_alerts: self
                    .inner
                    .mobile
                    .as_ref()
                    .map(|mobile| mobile.push_topics().len())
                    .unwrap_or(0),
            },
            channels,
            channels_error: self.inner.channels_error.clone(),
            telegram: TelegramView {
                enabled: telegram.enabled,
                chat_id_masked: telegram.chat_id.as_deref().map(mask_chat_id),
                token_saved: self.inner.telegram.has_token(),
            },
            whatsapp: WhatsAppView {
                available: self.inner.whatsapp.is_some(),
                enabled: whatsapp.enabled,
                recipient_masked: whatsapp.recipient.as_deref().map(mask_recipient),
            },
        }
    }

    pub async fn health(&self) -> Vec<HealthView> {
        self.inner
            .hub
            .health()
            .await
            .into_iter()
            .map(|(channel, health)| HealthView { channel, health })
            .collect()
    }

    async fn after_notification_change(&self) -> NotificationsView {
        let health = self.health().await;
        self.emit(EVENT_HEALTH, health);
        self.notifications()
    }

    fn channels(&self) -> CommandResult<&Arc<Mutex<NtfyChannels>>> {
        self.inner.channels.as_ref().ok_or_else(|| {
            self.inner
                .channels_error
                .clone()
                .unwrap_or_else(|| "notification channels are unavailable".to_owned())
        })
    }

    pub async fn configure_phone_push(
        &self,
        enabled: bool,
        server: String,
    ) -> CommandResult<NotificationsView> {
        let server = server_address(&server).map_err(|error| error.to_string())?;
        let updated = self.update_config(|config| {
            config.notifications.push_enabled = enabled;
            config.notifications.push_server = server.clone();
        })?;
        self.inner.phone_push.configure(enabled, &server);
        if let Ok(mobile) = self.mobile() {
            apply_mobile_config(mobile, &updated);
        }
        Ok(self.after_notification_change().await)
    }

    pub async fn create_channel(
        &self,
        name: String,
        server: String,
    ) -> CommandResult<NotificationsView> {
        lock(self.channels()?)
            .create(name.trim(), &server)
            .map_err(|error| channel_error(&error))?;
        Ok(self.after_notification_change().await)
    }

    pub async fn rotate_channel(&self, id: String) -> CommandResult<NotificationsView> {
        lock(self.channels()?)
            .rotate(&id)
            .map_err(|error| channel_error(&error))?;
        Ok(self.after_notification_change().await)
    }

    pub async fn remove_channel(&self, id: String) -> CommandResult<NotificationsView> {
        lock(self.channels()?)
            .remove(&id)
            .map_err(|error| channel_error(&error))?;
        Ok(self.after_notification_change().await)
    }

    pub async fn set_channel_enabled(
        &self,
        id: String,
        enabled: bool,
    ) -> CommandResult<NotificationsView> {
        lock(self.channels()?)
            .set_enabled(&id, enabled)
            .map_err(|error| channel_error(&error))?;
        Ok(self.after_notification_change().await)
    }

    /// The full `ntfy://` link for the copy button and the QR; it is never sent in an event.
    pub fn channel_subscribe_url(&self, id: &str) -> CommandResult<String> {
        lock(self.channels()?)
            .subscribe_url(id)
            .map_err(|error| channel_error(&error))
    }

    pub async fn set_telegram_token(&self, token: String) -> CommandResult<NotificationsView> {
        self.inner
            .telegram
            .set_token(&token)
            .map_err(|error| error.to_string())?;
        Ok(self.after_notification_change().await)
    }

    pub async fn clear_telegram_token(&self) -> CommandResult<NotificationsView> {
        self.inner
            .telegram
            .clear_token()
            .map_err(|error| error.to_string())?;
        Ok(self.after_notification_change().await)
    }

    pub async fn verify_telegram(&self) -> CommandResult<NotificationsView> {
        let result = self.inner.telegram.verify().await;
        let view = self.after_notification_change().await;
        result.map_err(|error| error.to_string())?;
        Ok(view)
    }

    pub async fn configure_telegram(
        &self,
        enabled: bool,
        chat_id: Option<String>,
    ) -> CommandResult<NotificationsView> {
        let settings = {
            let mut channels = lock(self.channels()?);
            let mut settings = channels.telegram().clone();
            settings.enabled = enabled;
            if let Some(chat_id) = chat_id {
                let chat_id = chat_id.trim();
                if chat_id.chars().count() > 64 || chat_id.chars().any(char::is_whitespace) {
                    return Err("the chat id is not valid".to_owned());
                }
                settings.chat_id = (!chat_id.is_empty()).then(|| chat_id.to_owned());
            }
            channels
                .set_telegram(settings.clone())
                .map_err(|error| channel_error(&error))?;
            settings
        };
        self.inner
            .telegram
            .configure(settings.enabled, settings.chat_id.as_deref());
        Ok(self.after_notification_change().await)
    }

    fn whatsapp(&self) -> CommandResult<&Arc<WhatsAppNotifier>> {
        self.inner
            .whatsapp
            .as_ref()
            .ok_or_else(|| "the WhatsApp helper is unavailable".to_owned())
    }

    pub async fn configure_whatsapp(
        &self,
        enabled: bool,
        recipient: Option<String>,
    ) -> CommandResult<NotificationsView> {
        let whatsapp = self.whatsapp()?.clone();
        let settings = {
            let mut channels = lock(self.channels()?);
            let mut settings = channels.whatsapp().clone();
            settings.enabled = enabled;
            if let Some(recipient) = recipient {
                let recipient = recipient.trim();
                if !recipient.is_empty() && normalize_recipient(recipient).is_none() {
                    return Err(
                        "the recipient must be 8 to 15 digits or a group id ending in @g.us"
                            .to_owned(),
                    );
                }
                settings.recipient = (!recipient.is_empty()).then(|| recipient.to_owned());
            }
            channels
                .set_whatsapp(settings.clone())
                .map_err(|error| channel_error(&error))?;
            settings
        };
        whatsapp.configure(settings.enabled, settings.recipient.as_deref());
        Ok(self.after_notification_change().await)
    }

    pub async fn whatsapp_pair_qr(&self) -> CommandResult<()> {
        self.whatsapp()?
            .pair_qr()
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn whatsapp_pair_code(&self, phone: String) -> CommandResult<()> {
        self.whatsapp()?
            .pair_code(&phone)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn whatsapp_logout(&self) -> CommandResult<NotificationsView> {
        self.whatsapp()?
            .logout()
            .await
            .map_err(|error| error.to_string())?;
        Ok(self.after_notification_change().await)
    }

    pub async fn test_channel(&self, channel: String) -> CommandResult<Vec<HealthView>> {
        let result = self.inner.hub.test(&channel).await;
        let health = self.health().await;
        self.emit(EVENT_HEALTH, health.clone());
        result.map_err(|error: NotifyError| error.to_string())?;
        Ok(health)
    }
}

// ---------------------------------------------------------------------------------------------

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> u64 {
    SystemClock.now_ms()
}

fn channel_error(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "that channel no longer exists".to_owned(),
        std::io::ErrorKind::InvalidInput => error.to_string(),
        _ => "the notification settings could not be saved".to_owned(),
    }
}

fn mask_chat_id(chat_id: &str) -> String {
    let chars: Vec<char> = chat_id.chars().collect();
    let keep = chars.len().min(3);
    let hidden = chars.len() - keep;
    "*".repeat(hidden) + &chars[hidden..].iter().collect::<String>()
}

/// The address phones on the LAN reach this PC at. Connecting a UDP socket only picks the
/// route; nothing is sent.
fn lan_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("10.254.254.254:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_unspecified() && !address.is_loopback()).then_some(address)
}

fn apply_mobile_config(mobile: &MobileServer, config: &AppConfig) {
    let title = config.capture.window_title.trim();
    mobile.set_target_window(
        (config.capture.mode == CaptureMode::Window && !title.is_empty()).then(|| title.to_owned()),
    );
    mobile.set_push_server(
        config
            .notifications
            .push_enabled
            .then(|| config.notifications.push_server.clone()),
    );
}

fn install_push_tester(
    mobile: &MobileServer,
    config: Arc<Mutex<AppConfig>>,
    clock: Arc<dyn Clock>,
    host_name: String,
) {
    let Ok(client) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
    else {
        return;
    };
    mobile.set_push_tester(move |topic| {
        let (enabled, server) = {
            let config = lock(&config);
            (
                config.notifications.push_enabled,
                config.notifications.push_server.clone(),
            )
        };
        if !enabled {
            return false;
        }
        let topics = [topic];
        let message = format!("Remote alerts from {host_name} reach this phone.");
        // The mobile server calls this from a blocking thread inside the runtime.
        tokio::runtime::Handle::current()
            .block_on(send_ntfy(
                &client,
                clock.as_ref(),
                &NtfyRequest {
                    server: &server,
                    topics: &topics,
                    title: "Test alert",
                    message: &message,
                    expires_at_ms: clock.now_ms().saturating_add(TEST_ALERT_TTL_MS),
                },
            ))
            .is_ok_and(|report| report.delivered > 0)
    });
}

fn whatsapp_notifier(auth_dir: &Path, clock: Arc<dyn Clock>) -> Option<Arc<WhatsAppNotifier>> {
    if fs::create_dir_all(auth_dir).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(auth_dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(debug_assertions)]
    {
        use crate::notifications::sidecar::{ProcessLauncher, Sidecar, SidecarOptions};
        let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../sidecars/whatsapp/dist/whatsapp-sidecar.cjs");
        if bundle.is_file() {
            let launcher = ProcessLauncher::new(
                "node",
                [
                    bundle.into_os_string(),
                    "--auth-dir".into(),
                    auth_dir.as_os_str().to_owned(),
                ],
            );
            return Some(Arc::new(WhatsAppNotifier::new(
                Sidecar::new(Arc::new(launcher), SidecarOptions::default()),
                clock,
            )));
        }
    }
    WhatsAppNotifier::bundled(auth_dir, clock)
        .ok()
        .map(Arc::new)
}

fn build_audio(config: &AppConfig, default_sound: &Path) -> CommandResult<AlertAudio> {
    let output = RodioAudio::new().map_err(|error| error.to_string())?;
    Ok(AlertAudio::new(
        config.audio.clone(),
        default_sound.to_path_buf(),
        Box::new(output),
    ))
}

fn install_default_sound(path: &Path) -> std::io::Result<()> {
    if fs::read(path).is_ok_and(|current| current == ALERT_WAV) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, ALERT_WAV)
}

fn load_macro(path: &Path) -> MacroDefinition {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<MacroDefinition>(&bytes).ok())
        .filter(|definition| validate_macro(definition).is_ok())
        .unwrap_or_default()
}

/// Imports the old app's settings and pairings on the first start only, so the old install is
/// read once and never written.
fn import_legacy_once(data_dir: &Path, config_path: &Path, warnings: &mut Vec<String>) {
    if config_path.exists() {
        return;
    }
    let Some(source) = config::legacy::installed_source_dir().filter(|source| source.is_dir())
    else {
        return;
    };
    match config::import_legacy(&source, data_dir) {
        Ok(report) => warnings.extend(
            report
                .warnings
                .iter()
                .map(|warning| format!("{}: {}", warning.field, warning.message)),
        ),
        Err(_) => warnings.push("the previous app's settings could not be imported".to_owned()),
    }
}

fn validate_macro(definition: &MacroDefinition) -> CommandResult<()> {
    if !is_valid_hotkey(&definition.hotkey) {
        return Err("the hotkey is not supported".to_owned());
    }
    if definition.actions.len() > MAX_MACRO_ACTIONS {
        return Err(format!(
            "a macro can have at most {MAX_MACRO_ACTIONS} actions"
        ));
    }
    for action in &definition.actions {
        if let MacroAction::Delay { duration_ms } = action
            && *duration_ms > MAX_DELAY_MS
        {
            return Err("a delay can be at most one hour".to_owned());
        }
    }
    // Without a wait, a loop would send input as fast as the CPU allows.
    if definition.repeat == RepeatMode::Loop
        && !definition
            .actions
            .iter()
            .any(|action| matches!(action, MacroAction::Delay { duration_ms } if *duration_ms > 0))
    {
        return Err("a looping macro needs at least one delay".to_owned());
    }
    if let Some(title) = definition.target_window.as_deref()
        && (title.contains('\0') || title.chars().count() > MAX_TITLE_CHARS)
    {
        return Err("the target window title is not valid".to_owned());
    }
    Ok(())
}

/// Where the VIIPER server listens; the app does not start it.
#[cfg(windows)]
const VIIPER_ADDRESS: ([u8; 4], u16) = ([127, 0, 0, 1], 3242);

/// The input for `kind`: what the macro engine owns, what phone commands use and, for VIIPER,
/// the connection both share, which must be closed when it is replaced. Blocking.
fn connect_input(kind: InputBackendKind) -> CommandResult<InputSet> {
    match kind {
        InputBackendKind::SendInput => Ok(InputSet {
            engine: send_input(),
            phone: Arc::new(Mutex::new(send_input())),
            viiper: None,
        }),
        InputBackendKind::Viiper => {
            let shared = connect_viiper()?;
            Ok(InputSet {
                engine: Box::new(SharedInputBackend(shared.clone())),
                phone: shared.clone(),
                viiper: Some(shared),
            })
        }
    }
}

struct InputSet {
    engine: Box<dyn InputBackend>,
    phone: SharedInput,
    viiper: Option<SharedInput>,
}

impl InputSet {
    /// Used when the chosen backend cannot connect, so nothing types with another one.
    fn unavailable(reason: &str) -> Self {
        Self {
            engine: Box::new(UnavailableInput::new(reason)),
            phone: Arc::new(Mutex::new(Box::new(UnavailableInput::new(reason)))),
            viiper: None,
        }
    }
}

#[cfg(windows)]
fn send_input() -> Box<dyn InputBackend> {
    Box::new(crate::input::send_input::SendInputBackend::new())
}

#[cfg(not(windows))]
fn send_input() -> Box<dyn InputBackend> {
    Box::new(UnavailableInput::new(
        "keyboard and mouse input is only available on Windows",
    ))
}

#[cfg(windows)]
fn connect_viiper() -> CommandResult<SharedInput> {
    let (ip, port) = VIIPER_ADDRESS;
    let backend = crate::input::viiper::ViiperBackend::connect((ip, port).into())
        .map_err(|error| format!("VIIPER did not answer on 127.0.0.1:{port}: {error}"))?;
    Ok(Arc::new(Mutex::new(Box::new(backend))))
}

#[cfg(not(windows))]
fn connect_viiper() -> CommandResult<SharedInput> {
    Err("VIIPER is only available on Windows".to_owned())
}

fn input_view(slot: &InputSlot) -> InputView {
    InputView {
        backend: slot.backend,
        supported: cfg!(windows),
        error: slot.error.clone(),
    }
}

/// Removes the VIIPER bus; blocking, as it talks to the VIIPER server.
fn close_input(shared: &SharedInput) {
    lock(shared).close();
}
