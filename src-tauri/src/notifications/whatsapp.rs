use std::{
    fmt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::{
    sync::broadcast::{self, error::RecvError},
    task::JoinHandle,
};

use super::{
    Alert, AlertKind, ChannelHealth, Clock, Notifier, NotifyError,
    sidecar::{
        ProcessLauncher, RestartReason, Sidecar, SidecarError, SidecarEvent, SidecarMessage,
        SidecarOptions, SidecarStatus,
    },
};

pub const MAX_TEXT_CHARS: usize = 1000;
/// Upper bound on waiting for `sent`; an alert closer to expiring waits less.
pub const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_PAIR_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_LOGOUT_TIMEOUT: Duration = Duration::from_secs(20);
/// Below the hub's two-second health budget.
pub const DEFAULT_HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);

const EVENT_CAPACITY: usize = 32;
const MAX_MASKED_LEN: usize = 32;

#[derive(Debug, Clone, Copy)]
pub struct WhatsAppTimeouts {
    pub send: Duration,
    pub pair: Duration,
    pub logout: Duration,
    pub health: Duration,
}

impl Default for WhatsAppTimeouts {
    fn default() -> Self {
        Self {
            send: DEFAULT_SEND_TIMEOUT,
            pair: DEFAULT_PAIR_TIMEOUT,
            logout: DEFAULT_LOGOUT_TIMEOUT,
            health: DEFAULT_HEALTH_TIMEOUT,
        }
    }
}

/// What the UI hears about the link. `Debug` hides the QR and the pairing code.
#[derive(Clone, PartialEq, Eq)]
pub enum WhatsAppEvent {
    /// A QR code to show; a new one replaces the previous.
    Qr {
        qr: String,
    },
    PairingCode {
        code: String,
    },
    Ready {
        me_masked: String,
    },
    Disconnected {
        will_reconnect: bool,
    },
    /// The account was unlinked; pairing starts again only on request.
    LoggedOut,
    /// A failure reported by the helper, or `helper_stopped` when its process died.
    Failed {
        code: String,
    },
}

impl fmt::Debug for WhatsAppEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Qr { .. } => formatter.write_str("Qr(<redacted>)"),
            Self::PairingCode { .. } => formatter.write_str("PairingCode(<redacted>)"),
            Self::Ready { me_masked } => formatter
                .debug_struct("Ready")
                .field("me_masked", me_masked)
                .finish(),
            Self::Disconnected { will_reconnect } => formatter
                .debug_struct("Disconnected")
                .field("will_reconnect", will_reconnect)
                .finish(),
            Self::LoggedOut => formatter.write_str("LoggedOut"),
            Self::Failed { code } => formatter
                .debug_struct("Failed")
                .field("code", code)
                .finish(),
        }
    }
}

#[derive(Clone, Default)]
struct Settings {
    enabled: bool,
    /// As typed; validated on every use so an invalid one shows up in `health`.
    recipient: Option<String>,
}

#[derive(Default)]
struct Link {
    /// Set when pairing was abandoned (`disconnected` with `will_reconnect: false`), which the
    /// helper's `health` reports as a plain `disconnected`.
    pairing_abandoned: bool,
}

pub struct WhatsAppNotifier {
    sidecar: Sidecar,
    clock: Arc<dyn Clock>,
    timeouts: WhatsAppTimeouts,
    settings: Mutex<Settings>,
    link: Arc<Mutex<Link>>,
    events: broadcast::Sender<WhatsAppEvent>,
    forwarder: Mutex<Option<JoinHandle<()>>>,
}

impl WhatsAppNotifier {
    pub const NAME: &'static str = "whatsapp";

    pub fn new(sidecar: Sidecar, clock: Arc<dyn Clock>) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Self {
            sidecar,
            clock,
            timeouts: WhatsAppTimeouts::default(),
            settings: Mutex::new(Settings::default()),
            link: Arc::new(Mutex::new(Link::default())),
            events,
            forwarder: Mutex::new(None),
        }
    }

    /// The helper bundled with the app, keeping the linked account in `auth_dir`. The directory
    /// must be private to the user and outside any repository.
    pub fn bundled(auth_dir: &Path, clock: Arc<dyn Clock>) -> Result<Self, NotifyError> {
        let launcher = ProcessLauncher::bundled(auth_dir)
            .map_err(|_| NotifyError::new("could not locate the WhatsApp helper"))?;
        Ok(Self::new(
            Sidecar::new(Arc::new(launcher), SidecarOptions::default()),
            clock,
        ))
    }

    pub fn with_timeouts(mut self, timeouts: WhatsAppTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Applies the saved settings. Turning the channel on starts the helper; turning it off asks
    /// it to shut down.
    pub fn configure(&self, enabled: bool, recipient: Option<&str>) {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner) = Settings {
            enabled,
            recipient: recipient
                .map(str::trim)
                .filter(|recipient| !recipient.is_empty())
                .map(str::to_owned),
        };
        if enabled {
            let _ = self.ensure_running();
        } else {
            self.sidecar.stop();
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<WhatsAppEvent> {
        self.events.subscribe()
    }

    /// Starts linking with a QR code. The code, and every renewal of it, arrives as
    /// `WhatsAppEvent::Qr`; `Ready` follows once it is scanned.
    pub async fn pair_qr(&self) -> Result<(), NotifyError> {
        self.ensure_running()?;
        self.link().pairing_abandoned = false;
        let mut fields = Map::new();
        fields.insert("method".to_owned(), Value::from("qr"));
        let reply = self
            .sidecar
            .request("pair", fields, Some(self.timeouts.pair))
            .await
            .map_err(pair_failure)?;
        expect_event(&reply, "qr")
    }

    /// Starts linking with a pairing code for `phone`; the code arrives as
    /// `WhatsAppEvent::PairingCode`.
    pub async fn pair_code(&self, phone: &str) -> Result<(), NotifyError> {
        let phone = phone_digits(phone)
            .ok_or_else(|| NotifyError::new("the phone number must have 8 to 15 digits"))?;
        self.ensure_running()?;
        self.link().pairing_abandoned = false;
        let mut fields = Map::new();
        fields.insert("method".to_owned(), Value::from("code"));
        fields.insert("phone".to_owned(), Value::from(phone));
        let reply = self
            .sidecar
            .request("pair", fields, Some(self.timeouts.pair))
            .await
            .map_err(pair_failure)?;
        expect_event(&reply, "pairing_code")
    }

    /// Unlinks the account and deletes its saved state.
    pub async fn logout(&self) -> Result<(), NotifyError> {
        self.ensure_running()?;
        self.sidecar
            .request("logout", Map::new(), Some(self.timeouts.logout))
            .await
            .map_err(|error| request_failure(&error, "log out of WhatsApp"))?;
        self.link().pairing_abandoned = false;
        Ok(())
    }

    /// Stops the helper and waits for it to exit (killed after the grace period).
    pub async fn shutdown(&self) {
        self.sidecar.shutdown().await;
    }

    fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn link(&self) -> std::sync::MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ensure_running(&self) -> Result<(), NotifyError> {
        {
            let mut forwarder = self
                .forwarder
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if forwarder.is_none() {
                let handle = tokio::runtime::Handle::try_current()
                    .map_err(|_| NotifyError::new("could not start the WhatsApp helper"))?;
                *forwarder = Some(handle.spawn(forward_events(
                    self.sidecar.subscribe(),
                    self.events.clone(),
                    Arc::clone(&self.link),
                )));
            }
        }
        self.sidecar
            .start()
            .map_err(|_| NotifyError::new("could not start the WhatsApp helper"))
    }

    async fn send(&self, to: &str, alert: &Alert) -> Result<(), NotifyError> {
        let now = self.clock.now_ms();
        if now >= alert.expires_at_ms {
            return Err(NotifyError::new("the alert expired before it was sent"));
        }
        let remaining = Duration::from_millis(alert.expires_at_ms - now);
        let wait = remaining.min(self.timeouts.send);
        let mut fields = Map::new();
        fields.insert("to".to_owned(), Value::from(to));
        fields.insert("text".to_owned(), Value::from(message_text(alert)));
        fields.insert("expires_at_ms".to_owned(), Value::from(alert.expires_at_ms));
        // Never resent after a timeout: the helper may still deliver it, and a second copy would
        // be a duplicate alert.
        match self.sidecar.request("send", fields, Some(wait)).await {
            Ok(reply) if reply.event() == "sent" => Ok(()),
            Ok(_) => Err(NotifyError::new(
                "the WhatsApp helper gave an unexpected answer",
            )),
            Err(error) => Err(send_failure(&error)),
        }
    }

    async fn link_health(&self) -> ChannelHealth {
        match self.sidecar.status() {
            SidecarStatus::Stopped => {
                return ChannelHealth::error("the WhatsApp helper is not running");
            }
            SidecarStatus::Starting => {
                return ChannelHealth::degraded("the WhatsApp helper is starting");
            }
            SidecarStatus::Restarting(RestartReason::LaunchFailed) => {
                return ChannelHealth::error("could not start the WhatsApp helper; retrying");
            }
            SidecarStatus::Restarting(RestartReason::Exited) => {
                return ChannelHealth::error("the WhatsApp helper stopped; restarting it");
            }
            SidecarStatus::Running => {}
        }
        let reply = match self
            .sidecar
            .request("health", Map::new(), Some(self.timeouts.health))
            .await
        {
            Ok(reply) if reply.event() == "health" => reply,
            _ => return ChannelHealth::error("the WhatsApp helper did not answer"),
        };
        let queued = reply.u64_field("queued").unwrap_or(0);
        match reply.str_field("state").unwrap_or_default() {
            "ready" => ChannelHealth::ok(),
            "connecting" => ChannelHealth::degraded(waiting("connecting to WhatsApp", queued)),
            "disconnected" if self.link().pairing_abandoned => {
                ChannelHealth::unconfigured("WhatsApp pairing did not finish; pair again")
            }
            "disconnected" => ChannelHealth::degraded(waiting("reconnecting to WhatsApp", queued)),
            "qr" => ChannelHealth::unconfigured("WhatsApp pairing is in progress"),
            "logged_out" => ChannelHealth::unconfigured("WhatsApp was logged out; pair again"),
            "idle" => ChannelHealth::unconfigured("WhatsApp is not linked; pair this device"),
            _ => ChannelHealth::error("the WhatsApp helper gave an unexpected answer"),
        }
    }
}

impl fmt::Debug for WhatsAppNotifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let settings = self.settings();
        formatter
            .debug_struct("WhatsAppNotifier")
            .field("enabled", &settings.enabled)
            .field(
                "recipient",
                &settings.recipient.as_deref().map(mask_recipient),
            )
            .field("status", &self.sidecar.status())
            .finish_non_exhaustive()
    }
}

impl Drop for WhatsAppNotifier {
    fn drop(&mut self) {
        if let Some(forwarder) = self
            .forwarder
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            forwarder.abort();
        }
        // Dropping the sidecar asks the helper to shut down.
    }
}

#[async_trait]
impl Notifier for WhatsAppNotifier {
    fn name(&self) -> &str {
        Self::NAME
    }

    async fn notify(&self, alert: &Alert) -> Result<(), NotifyError> {
        let settings = self.settings();
        if !settings.enabled {
            return Ok(());
        }
        let Some(recipient) = settings.recipient else {
            return Ok(());
        };
        let to = normalize_recipient(&recipient).ok_or_else(invalid_recipient)?;
        if self.clock.now_ms() >= alert.expires_at_ms {
            return Err(NotifyError::new("the alert expired before it was sent"));
        }
        self.ensure_running()?;
        self.send(&to, alert).await
    }

    async fn health(&self) -> ChannelHealth {
        let settings = self.settings();
        if !settings.enabled {
            return ChannelHealth::disabled("WhatsApp alerts are off");
        }
        let Some(recipient) = settings.recipient else {
            return ChannelHealth::unconfigured("no WhatsApp recipient is configured");
        };
        if normalize_recipient(&recipient).is_none() {
            return ChannelHealth::unconfigured(invalid_recipient().message());
        }
        self.link_health().await
    }
}

/// The recipient as the helper expects it: 8 to 15 digits (a leading `+`, spaces and hyphens are
/// dropped), or a group JID `<digits>[-<digits>]@g.us`. Same rule as the helper's.
pub fn normalize_recipient(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(local) = raw.strip_suffix("@g.us") {
        let mut parts = local.split('-');
        let valid = parts.next().is_some_and(all_digits)
            && parts.next().is_none_or(all_digits)
            && parts.next().is_none();
        return valid.then(|| raw.to_owned());
    }
    phone_digits(raw)
}

/// Keeps the first two and the last two digits, as in `55*******99`.
pub fn mask_recipient(raw: &str) -> String {
    match normalize_recipient(raw) {
        Some(recipient) => match recipient.strip_suffix("@g.us") {
            Some(local) => format!("{}@g.us", mask_digits(local)),
            None => mask_digits(&recipient),
        },
        None => "<invalid>".to_owned(),
    }
}

fn phone_digits(raw: &str) -> Option<String> {
    let digits: String = raw
        .trim()
        .chars()
        .filter(|character| !matches!(character, '+' | ' ' | '-'))
        .collect();
    ((8..=15).contains(&digits.len()) && all_digits(&digits)).then_some(digits)
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn mask_digits(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    if characters.len() <= 4 {
        return "*".repeat(characters.len());
    }
    let last = characters.len() - 2;
    characters
        .iter()
        .enumerate()
        .map(|(index, &character)| {
            if index < 2 || index >= last {
                character
            } else {
                '*'
            }
        })
        .collect()
}

/// The helper already masks its own number; anything that is not a digit or `*` is dropped, and a
/// value with no mask at all is masked here.
fn masked_me(me: Option<&str>) -> String {
    let kept: String = me
        .unwrap_or_default()
        .chars()
        .filter(|character| character.is_ascii_digit() || *character == '*')
        .take(MAX_MASKED_LEN)
        .collect();
    if kept.contains('*') {
        kept
    } else {
        mask_digits(&kept)
    }
}

fn message_text(alert: &Alert) -> String {
    let text = match alert.kind {
        AlertKind::Appeared => format!(
            "Captcha appeared: {} needs a captcha solved.",
            alert.host_name
        ),
        AlertKind::Test => format!("Test alert from Neha Captcha on {}.", alert.host_name),
    };
    if text.chars().count() <= MAX_TEXT_CHARS {
        text
    } else {
        text.chars().take(MAX_TEXT_CHARS).collect()
    }
}

/// The QR code or pairing code itself reaches the UI as an event, in order with its renewals.
fn expect_event(reply: &SidecarMessage, event: &str) -> Result<(), NotifyError> {
    if reply.event() == event {
        Ok(())
    } else {
        Err(NotifyError::new(
            "the WhatsApp helper gave an unexpected answer",
        ))
    }
}

fn waiting(message: &str, queued: u64) -> String {
    if queued == 0 {
        message.to_owned()
    } else {
        format!("{message}; {queued} alert(s) waiting")
    }
}

fn invalid_recipient() -> NotifyError {
    NotifyError::new("the WhatsApp recipient must be 8 to 15 digits or a group id ending in @g.us")
}

fn send_failure(error: &SidecarError) -> NotifyError {
    match error {
        SidecarError::Rejected { code } => NotifyError::new(match code.as_str() {
            "not_connected" => "WhatsApp is not connected",
            "invalid_recipient" => "WhatsApp refused the recipient",
            "expired" => "the alert expired before it was sent",
            "timeout" => "WhatsApp did not confirm the message in time",
            "invalid_command" => "the WhatsApp helper rejected the message",
            _ => "the WhatsApp helper could not send the message",
        }),
        SidecarError::Timeout => NotifyError::new("WhatsApp did not confirm the message in time"),
        other => request_failure(other, "send the WhatsApp message"),
    }
}

fn pair_failure(error: SidecarError) -> NotifyError {
    match &error {
        SidecarError::Rejected { code } => NotifyError::new(match code.as_str() {
            "timeout" => "WhatsApp did not offer a pairing code in time",
            "invalid_command" => {
                "WhatsApp is already linked or the request was refused; log out first"
            }
            "not_connected" => "could not reach WhatsApp to pair",
            _ => "the WhatsApp helper could not start pairing",
        }),
        SidecarError::Timeout => NotifyError::new("WhatsApp did not offer a pairing code in time"),
        other => request_failure(other, "start pairing"),
    }
}

fn request_failure(error: &SidecarError, action: &str) -> NotifyError {
    NotifyError::new(match error {
        SidecarError::NotRunning | SidecarError::NoRuntime => {
            format!("could not {action}: the WhatsApp helper is not running")
        }
        SidecarError::Stopped => format!("could not {action}: the WhatsApp helper stopped"),
        SidecarError::Timeout => format!("could not {action}: the WhatsApp helper did not answer"),
        SidecarError::Rejected { code } => format!("could not {action} ({code})"),
    })
}

async fn forward_events(
    mut source: broadcast::Receiver<SidecarEvent>,
    sink: broadcast::Sender<WhatsAppEvent>,
    link: Arc<Mutex<Link>>,
) {
    loop {
        let event = match source.recv().await {
            Ok(event) => event,
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        };
        let mapped = match event {
            SidecarEvent::Message(message) => map_message(&message, &link),
            // The requester already gets a failed reply as an error.
            SidecarEvent::Reply(message) if message.event() == "error" => None,
            SidecarEvent::Reply(message) => map_message(&message, &link),
            SidecarEvent::Exited => Some(WhatsAppEvent::Failed {
                code: "helper_stopped".to_owned(),
            }),
        };
        if let Some(mapped) = mapped {
            let _ = sink.send(mapped);
        }
    }
}

fn map_message(message: &SidecarMessage, link: &Mutex<Link>) -> Option<WhatsAppEvent> {
    let mut link = link.lock().unwrap_or_else(PoisonError::into_inner);
    match message.event() {
        "qr" => message
            .str_field("qr")
            .map(|qr| WhatsAppEvent::Qr { qr: qr.to_owned() }),
        "pairing_code" => message
            .str_field("code")
            .map(|code| WhatsAppEvent::PairingCode {
                code: code.to_owned(),
            }),
        "ready" => {
            link.pairing_abandoned = false;
            Some(WhatsAppEvent::Ready {
                me_masked: masked_me(message.str_field("me")),
            })
        }
        "disconnected" => {
            let will_reconnect = message.bool_field("will_reconnect").unwrap_or(false);
            link.pairing_abandoned = !will_reconnect;
            Some(WhatsAppEvent::Disconnected { will_reconnect })
        }
        "logged_out" => {
            link.pairing_abandoned = false;
            Some(WhatsAppEvent::LoggedOut)
        }
        "error" => Some(WhatsAppEvent::Failed {
            code: message.error_code(),
        }),
        _ => None,
    }
}
