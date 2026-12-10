use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use reqwest::{Client, StatusCode, Url, redirect};
use serde_json::json;

use super::{
    Alert, AlertKind, ChannelHealth, Clock, Notifier, NotifyError, ntfy_channels::NtfyChannels,
    transport_failure,
};

pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// A captcha waits two minutes, so one more try after a network failure still arrives in time.
const SEND_ATTEMPTS: u32 = 2;
/// ntfy's highest priority: sound and a pop-over even while the phone is in use.
const PRIORITY: u8 = 5;

pub type TopicSource = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// A client that reports a redirect instead of following it: a redirected POST would be replayed
/// as a GET, look delivered and alert nobody.
pub(crate) fn ntfy_client() -> Result<Client, NotifyError> {
    Client::builder()
        .redirect(redirect::Policy::none())
        .timeout(SEND_TIMEOUT)
        .build()
        .map_err(|_| NotifyError::new("could not start the HTTP client"))
}

/// The server address without a trailing slash. Only plain `http(s)` with a host and no
/// credentials, query or fragment is accepted, and nothing is opened before that is checked.
pub fn server_address(value: &str) -> Result<String, NotifyError> {
    parse_server(value).map(|(address, _)| address)
}

pub(crate) fn parse_server(value: &str) -> Result<(String, Url), NotifyError> {
    let invalid = || NotifyError::new("not an http(s) server address");
    let address = value.trim().trim_end_matches('/');
    let url = Url::parse(address).map_err(|_| invalid())?;
    let acceptable = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    if !acceptable {
        return Err(invalid());
    }
    Ok((address.to_owned(), url))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NtfyReport {
    /// Topics a request was made for; topics skipped because the alert expired are not counted.
    pub attempted: usize,
    /// Topics the server accepted.
    pub delivered: usize,
    /// The first reason a topic was not delivered, already free of topic and URL.
    pub failure: Option<String>,
}

pub struct NtfyRequest<'a> {
    pub server: &'a str,
    pub topics: &'a [String],
    pub title: &'a str,
    pub message: &'a str,
    pub expires_at_ms: u64,
}

/// Publishes one alert to each topic and says how many the server took. A topic that fails does
/// not stop the others. The topic travels in the body, never in a URL, proxy log or error.
pub async fn send_ntfy(
    client: &Client,
    clock: &dyn Clock,
    request: &NtfyRequest<'_>,
) -> Result<NtfyReport, NotifyError> {
    let (address, _) = parse_server(request.server)?;
    let url = Url::parse(&format!("{address}/"))
        .map_err(|_| NotifyError::new("not an http(s) server address"))?;
    let mut report = NtfyReport {
        attempted: 0,
        delivered: 0,
        failure: None,
    };
    for topic in request.topics {
        if clock.now_ms() >= request.expires_at_ms {
            report
                .failure
                .get_or_insert_with(|| "the alert expired before it was sent".to_owned());
            break;
        }
        report.attempted += 1;
        let body = json!({
            "topic": topic,
            "title": request.title,
            "message": request.message,
            "priority": PRIORITY,
            "tags": ["rotating_light"],
        });
        for attempt in 1..=SEND_ATTEMPTS {
            match client.post(url.clone()).json(&body).send().await {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        report.delivered += 1;
                    } else {
                        report.failure.get_or_insert_with(|| refusal(status));
                    }
                }
                Err(error) => {
                    if attempt < SEND_ATTEMPTS && clock.now_ms() < request.expires_at_ms {
                        continue;
                    }
                    report
                        .failure
                        .get_or_insert_with(|| transport_failure(&error).to_owned());
                }
            }
            break;
        }
    }
    Ok(report)
}

fn refusal(status: StatusCode) -> String {
    if status == StatusCode::TOO_MANY_REQUESTS {
        "the push server's message limit was reached, try again later".to_owned()
    } else if status.is_redirection() {
        format!(
            "the push server redirected (HTTP {}), check its address",
            status.as_u16()
        )
    } else {
        format!("the push server answered HTTP {}", status.as_u16())
    }
}

fn outcome(report: NtfyReport) -> Result<(), NotifyError> {
    if report.delivered > 0 || (report.attempted == 0 && report.failure.is_none()) {
        return Ok(());
    }
    Err(NotifyError::new(report.failure.unwrap_or_else(|| {
        "the push server did not accept the alert".to_owned()
    })))
}

#[derive(Debug, Clone)]
struct PhoneSettings {
    enabled: bool,
    server: String,
}

/// Alerts the paired phones. Their topics come from `topics`, so the source stays with whoever
/// owns the pairings.
pub struct NtfyNotifier {
    name: String,
    topics: TopicSource,
    settings: Mutex<PhoneSettings>,
    client: Client,
    clock: Arc<dyn Clock>,
}

impl NtfyNotifier {
    pub const NAME: &'static str = "ntfy";

    pub fn new(topics: TopicSource, clock: Arc<dyn Clock>) -> Result<Self, NotifyError> {
        Ok(Self {
            name: Self::NAME.to_owned(),
            topics,
            settings: Mutex::new(PhoneSettings {
                enabled: false,
                server: String::new(),
            }),
            client: ntfy_client()?,
            clock,
        })
    }

    pub fn configure(&self, enabled: bool, server: &str) {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner) = PhoneSettings {
            enabled,
            server: server.to_owned(),
        };
    }

    fn settings(&self) -> PhoneSettings {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl fmt::Debug for NtfyNotifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NtfyNotifier")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Notifier for NtfyNotifier {
    fn name(&self) -> &str {
        &self.name
    }

    async fn notify(&self, alert: &Alert) -> Result<(), NotifyError> {
        let settings = self.settings();
        if !settings.enabled {
            return Ok(());
        }
        // Every registered phone is alerted, connected or not: a suspended phone keeps its socket
        // for a while and would otherwise be skipped.
        let topics = (self.topics)();
        if topics.is_empty() {
            return Ok(());
        }
        let (title, message) = phone_text(alert);
        let report = send_ntfy(
            &self.client,
            self.clock.as_ref(),
            &NtfyRequest {
                server: &settings.server,
                topics: &topics,
                title,
                message: &message,
                expires_at_ms: alert.expires_at_ms,
            },
        )
        .await?;
        outcome(report)
    }

    async fn health(&self) -> ChannelHealth {
        let settings = self.settings();
        if !settings.enabled {
            return ChannelHealth::disabled("remote alerts are off");
        }
        if server_address(&settings.server).is_err() {
            return ChannelHealth::error("the push server address is not a valid http(s) address");
        }
        if (self.topics)().is_empty() {
            return ChannelHealth::unconfigured("no paired phone has remote alerts on");
        }
        ChannelHealth::ok()
    }
}

fn phone_text(alert: &Alert) -> (&'static str, String) {
    match alert.kind {
        AlertKind::Appeared => (
            "Captcha appeared",
            format!(
                "{} needs a captcha solved. Open Neha Captcha.",
                alert.host_name
            ),
        ),
        AlertKind::Test => (
            "Test alert",
            format!("Remote alerts from {} reach this phone.", alert.host_name),
        ),
    }
}

fn channel_text(alert: &Alert) -> (&'static str, String) {
    match alert.kind {
        AlertKind::Appeared => (
            "Captcha appeared",
            format!("{} needs a captcha solved.", alert.host_name),
        ),
        AlertKind::Test => (
            "Test alert",
            format!("Alerts from {} reach this channel.", alert.host_name),
        ),
    }
}

/// Alerts the ntfy channels created on the desktop, which do not depend on the mobile app.
pub struct NtfyChannelsNotifier {
    channels: Arc<Mutex<NtfyChannels>>,
    client: Client,
    clock: Arc<dyn Clock>,
}

impl NtfyChannelsNotifier {
    pub const NAME: &'static str = "ntfy-channels";

    pub fn new(
        channels: Arc<Mutex<NtfyChannels>>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, NotifyError> {
        Ok(Self {
            channels,
            client: ntfy_client()?,
            clock,
        })
    }

    /// Enabled channels as (server, topics), one entry per server.
    fn targets(&self) -> Vec<(String, Vec<String>)> {
        let channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        let mut targets: Vec<(String, Vec<String>)> = Vec::new();
        for channel in channels.list().iter().filter(|channel| channel.enabled) {
            let topic = channel.topic().to_owned();
            match targets
                .iter_mut()
                .find(|(server, _)| *server == channel.server)
            {
                Some((_, topics)) => topics.push(topic),
                None => targets.push((channel.server.clone(), vec![topic])),
            }
        }
        targets
    }
}

impl fmt::Debug for NtfyChannelsNotifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NtfyChannelsNotifier")
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Notifier for NtfyChannelsNotifier {
    fn name(&self) -> &str {
        Self::NAME
    }

    async fn notify(&self, alert: &Alert) -> Result<(), NotifyError> {
        let (title, message) = channel_text(alert);
        let mut total = NtfyReport {
            attempted: 0,
            delivered: 0,
            failure: None,
        };
        for (server, topics) in self.targets() {
            let report = send_ntfy(
                &self.client,
                self.clock.as_ref(),
                &NtfyRequest {
                    server: &server,
                    topics: &topics,
                    title,
                    message: &message,
                    expires_at_ms: alert.expires_at_ms,
                },
            )
            .await;
            match report {
                Ok(report) => {
                    total.attempted += report.attempted;
                    total.delivered += report.delivered;
                    if total.failure.is_none() {
                        total.failure = report.failure;
                    }
                }
                Err(error) => {
                    total
                        .failure
                        .get_or_insert_with(|| error.message().to_owned());
                }
            }
        }
        outcome(total)
    }

    async fn health(&self) -> ChannelHealth {
        if self.targets().is_empty() {
            return ChannelHealth::unconfigured("no ntfy channel is enabled");
        }
        ChannelHealth::ok()
    }
}
