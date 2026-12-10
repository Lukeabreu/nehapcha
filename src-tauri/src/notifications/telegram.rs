use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use reqwest::{Client, StatusCode, redirect};
use serde_json::json;

use super::{
    Alert, AlertKind, ChannelHealth, Clock, Notifier, NotifyError,
    secrets::{Secret, SecretStore},
    transport_failure,
};

pub const DEFAULT_API_BASE: &str = "https://api.telegram.org";
pub const TOKEN_KEY: &str = "telegram-bot-token";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ATTEMPTS: u32 = 3;
/// A transport failure or a 5xx is tried once more; a captcha waits two minutes, so it still fits.
const TRANSIENT_ATTEMPTS: u32 = 2;
const DEFAULT_RETRY_AFTER_S: u64 = 1;
const MAX_ERROR_BODY: usize = 16 * 1024;

#[derive(Debug, Clone)]
struct Settings {
    enabled: bool,
    chat_id: Option<String>,
}

/// `None`: never verified. `Some(Err)`: the last `getMe` failed, already sanitised.
type VerifyState = Option<Result<(), String>>;

pub struct TelegramNotifier {
    api_base: String,
    secrets: Arc<dyn SecretStore>,
    client: Client,
    clock: Arc<dyn Clock>,
    settings: Mutex<Settings>,
    verified: Mutex<VerifyState>,
}

impl TelegramNotifier {
    pub const NAME: &'static str = "telegram";

    pub fn new(secrets: Arc<dyn SecretStore>, clock: Arc<dyn Clock>) -> Result<Self, NotifyError> {
        // The bot token is part of every request path, so a redirect must never carry it elsewhere.
        let client = Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| NotifyError::new("could not start the HTTP client"))?;
        Ok(Self {
            api_base: DEFAULT_API_BASE.to_owned(),
            secrets,
            client,
            clock,
            settings: Mutex::new(Settings {
                enabled: false,
                chat_id: None,
            }),
            verified: Mutex::new(None),
        })
    }

    /// Points the notifier at another Bot API server, such as a local one in tests.
    pub fn with_api_base(mut self, base: &str) -> Result<Self, NotifyError> {
        let (address, _) = super::ntfy::parse_server(base)
            .map_err(|_| NotifyError::new("not an http(s) API address"))?;
        self.api_base = address;
        Ok(self)
    }

    pub fn configure(&self, enabled: bool, chat_id: Option<&str>) {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner) = Settings {
            enabled,
            chat_id: chat_id
                .map(str::trim)
                .filter(|chat_id| !chat_id.is_empty())
                .map(str::to_owned),
        };
    }

    pub fn has_token(&self) -> bool {
        matches!(self.secrets.get(TOKEN_KEY), Ok(Some(_)))
    }

    pub fn set_token(&self, token: &str) -> Result<(), NotifyError> {
        let token = token.trim();
        if !valid_token(token) {
            return Err(NotifyError::new(
                "the bot token is not in the expected format",
            ));
        }
        self.secrets.set(TOKEN_KEY, &Secret::new(token))?;
        *self.verified.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }

    pub fn clear_token(&self) -> Result<(), NotifyError> {
        self.secrets.delete(TOKEN_KEY)?;
        *self.verified.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }

    /// Asks the Bot API who the token belongs to, without sending a message. The result also
    /// shows up in `health`.
    pub async fn verify(&self) -> Result<(), NotifyError> {
        let outcome = self.verify_request().await;
        *self.verified.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(outcome.clone().map_err(|error| error.message().to_owned()));
        outcome
    }

    async fn verify_request(&self) -> Result<(), NotifyError> {
        let url = self.method_url("getMe")?;
        match self.client.get(url).send().await {
            Ok(response) if response.status().is_success() => Ok(()),
            Ok(response) => Err(refusal(response.status())),
            Err(error) => Err(NotifyError::new(transport_failure(&error))),
        }
    }

    fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The only place the token touches a string that becomes a URL. It is read on demand and
    /// never kept in the notifier.
    fn method_url(&self, method: &str) -> Result<String, NotifyError> {
        let secret = self.secrets.get(TOKEN_KEY)?;
        let secret = secret.ok_or_else(|| NotifyError::new("no bot token is saved"))?;
        Ok(format!("{}/bot{}/{method}", self.api_base, secret.expose()))
    }

    async fn send_message(&self, chat_id: &str, alert: &Alert) -> Result<(), NotifyError> {
        let url = self.method_url("sendMessage")?;
        let body = json!({
            "chat_id": chat_id,
            "text": message_text(alert),
            "disable_web_page_preview": true,
        });
        let mut transient_failures = 0;
        for attempt in 1..=MAX_ATTEMPTS {
            let now = self.clock.now_ms();
            if now >= alert.expires_at_ms {
                return Err(NotifyError::new("the alert expired before it was sent"));
            }
            let response = match self.client.post(&url).json(&body).send().await {
                Ok(response) => response,
                Err(error) => {
                    transient_failures += 1;
                    if transient_failures < TRANSIENT_ATTEMPTS && attempt < MAX_ATTEMPTS {
                        continue;
                    }
                    return Err(NotifyError::new(transport_failure(&error)));
                }
            };
            let status = response.status();
            if status.is_success() {
                return Ok(());
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait_s = retry_after_seconds(response).await;
                let wait_ms = wait_s.saturating_mul(1000);
                if attempt == MAX_ATTEMPTS || now.saturating_add(wait_ms) >= alert.expires_at_ms {
                    return Err(refusal(status));
                }
                tokio::time::sleep(Duration::from_secs(wait_s)).await;
                continue;
            }
            if status.is_server_error() {
                transient_failures += 1;
                if transient_failures < TRANSIENT_ATTEMPTS && attempt < MAX_ATTEMPTS {
                    continue;
                }
            }
            return Err(refusal(status));
        }
        Err(NotifyError::new("Telegram did not accept the message"))
    }
}

impl fmt::Debug for TelegramNotifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let settings = self.settings();
        formatter
            .debug_struct("TelegramNotifier")
            .field("enabled", &settings.enabled)
            .field("chat_id", &settings.chat_id.as_ref().map(|_| "<set>"))
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Notifier for TelegramNotifier {
    fn name(&self) -> &str {
        Self::NAME
    }

    async fn notify(&self, alert: &Alert) -> Result<(), NotifyError> {
        let settings = self.settings();
        if !settings.enabled {
            return Ok(());
        }
        let chat_id = settings
            .chat_id
            .ok_or_else(|| NotifyError::new("no Telegram chat is configured"))?;
        self.send_message(&chat_id, alert).await
    }

    async fn health(&self) -> ChannelHealth {
        let settings = self.settings();
        if !settings.enabled {
            return ChannelHealth::disabled("Telegram alerts are off");
        }
        if settings.chat_id.is_none() {
            return ChannelHealth::unconfigured("no Telegram chat is configured");
        }
        if !self.has_token() {
            return ChannelHealth::unconfigured("no bot token is saved");
        }
        match &*self.verified.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(Err(message)) => ChannelHealth::error(message.clone()),
            _ => ChannelHealth::ok(),
        }
    }
}

fn message_text(alert: &Alert) -> String {
    match alert.kind {
        AlertKind::Appeared => format!(
            "Captcha appeared: {} needs a captcha solved. Open Neha Captcha.",
            alert.host_name
        ),
        AlertKind::Test => format!("Test alert from {}.", alert.host_name),
    }
}

/// A real token looks like `123456:ABC-def_GHI`, but only what could change the request path or
/// query is refused, so a token in a future format still works.
fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 256
        && token
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"/?#%\\".contains(&byte))
}

/// The status alone: the response body can echo the request, which holds the token.
fn refusal(status: StatusCode) -> NotifyError {
    let code = status.as_u16();
    NotifyError::new(match status {
        StatusCode::BAD_REQUEST => {
            format!("Telegram rejected the message (HTTP {code}), check the chat id")
        }
        StatusCode::UNAUTHORIZED => {
            format!("Telegram rejected the bot token (HTTP {code})")
        }
        StatusCode::FORBIDDEN => {
            format!("the bot is not allowed to write to this chat (HTTP {code})")
        }
        StatusCode::NOT_FOUND => {
            format!("Telegram did not find the bot (HTTP {code}), check the token")
        }
        StatusCode::TOO_MANY_REQUESTS => {
            format!("Telegram's message limit was reached (HTTP {code}), try again later")
        }
        _ if status.is_redirection() => {
            format!("Telegram redirected the request (HTTP {code}), check the API address")
        }
        _ => format!("Telegram answered HTTP {code}"),
    })
}

async fn retry_after_seconds(response: reqwest::Response) -> u64 {
    let header = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let body = match response.bytes().await {
        Ok(bytes) if bytes.len() <= MAX_ERROR_BODY => {
            serde_json::from_slice::<serde_json::Value>(&bytes).ok()
        }
        _ => None,
    };
    body.as_ref()
        .and_then(|body| body.pointer("/parameters/retry_after"))
        .and_then(serde_json::Value::as_u64)
        .or(header)
        .unwrap_or(DEFAULT_RETRY_AFTER_S)
}
