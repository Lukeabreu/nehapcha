use std::{
    collections::VecDeque,
    fs,
    io::ErrorKind,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
};

use super::{
    Alert, AlertKind, ChannelHealth, Clock, HealthStatus, Notifier, NotifyError, SystemClock,
    hub::{NotificationHub, QUEUE_CAPACITY},
    ntfy::{NtfyNotifier, NtfyRequest, ntfy_client, send_ntfy, server_address},
    ntfy_channels::NtfyChannels,
    secrets::{MemorySecretStore, Secret},
    telegram::TelegramNotifier,
};
use crate::captcha::session::{CaptchaEvent, CaptchaEventKind};

enum Reply {
    Status(u16, &'static str),
    /// Reads the request and closes the connection without answering.
    Drop,
}

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    path: String,
    headers: String,
    body: Value,
}

/// A local HTTP/1.1 server that answers each connection with the next scripted reply (200 once
/// the script runs out) and records what it was sent.
struct FakeHttp {
    url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeHttp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeHttp {
    async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let mut replies = VecDeque::from(replies);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let Some(request) = read_request(&mut socket).await else {
                    continue;
                };
                recorded.lock().unwrap().push(request);
                let (status, body) = match replies.pop_front() {
                    Some(Reply::Drop) => continue,
                    Some(Reply::Status(status, body)) => (status, body),
                    None => (200, r#"{"ok":true}"#),
                };
                let location = if (300..400).contains(&status) {
                    "Location: http://127.0.0.1:9/elsewhere\r\n"
                } else {
                    ""
                };
                let response = format!(
                    "HTTP/1.1 {status} Scripted\r\n{location}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        Self {
            url,
            requests,
            task,
        }
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<Recorded> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while buffer.len() < header_end + length {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let original = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut request_line = original.lines().next()?.split(' ');
    let body = &buffer[header_end..header_end + length];
    Some(Recorded {
        method: request_line.next()?.to_owned(),
        path: request_line.next()?.to_owned(),
        headers: head,
        body: serde_json::from_slice(body).unwrap_or(Value::Null),
    })
}

struct FakeClock(AtomicU64);

impl FakeClock {
    fn at(now_ms: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(now_ms)))
    }

    fn set(&self, now_ms: u64) {
        self.0.store(now_ms, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn alert(expires_at_ms: u64) -> Alert {
    Alert {
        kind: AlertKind::Appeared,
        session_id: 1,
        host_name: "GAMING-PC".to_owned(),
        occurred_at_ms: 1_000,
        expires_at_ms,
    }
}

fn event(kind: CaptchaEventKind, session_id: u64, expires_at_ms: u64) -> CaptchaEvent {
    CaptchaEvent {
        kind,
        session_id,
        host_name: "GAMING-PC".to_owned(),
        occurred_at_ms: 1_000,
        expires_at_ms,
    }
}

async fn closed_port_url() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    url
}

#[tokio::test]
async fn ntfy_posts_one_json_alert_per_phone_topic_to_the_server_root() {
    let server = FakeHttp::start(vec![]).await;
    let notifier = NtfyNotifier::new(
        Arc::new(|| vec!["neha-phone-a".to_owned(), "neha-phone-b".to_owned()]),
        FakeClock::at(1_000),
    )
    .unwrap();
    notifier.configure(true, &server.url);

    notifier.notify(&alert(60_000)).await.unwrap();

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        (requests[0].method.as_str(), requests[0].path.as_str()),
        ("POST", "/")
    );
    assert!(
        requests[0]
            .headers
            .contains("content-type: application/json")
    );
    assert_eq!(
        requests[0].body,
        json!({
            "topic": "neha-phone-a",
            "title": "Captcha appeared",
            "message": "GAMING-PC needs a captcha solved. Open Neha Captcha.",
            "priority": 5,
            "tags": ["rotating_light"],
        })
    );
    assert_eq!(requests[1].body["topic"], "neha-phone-b");
    assert!(!format!("{notifier:?}").contains("neha-phone"));
}

#[tokio::test]
async fn ntfy_neither_follows_redirects_nor_repeats_limits_but_retries_a_dropped_connection() {
    let server = FakeHttp::start(vec![
        Reply::Status(302, ""),
        Reply::Status(429, ""),
        Reply::Drop,
        Reply::Status(200, "{}"),
    ])
    .await;
    let topics = ["t-moved", "t-limited", "t-flaky"].map(str::to_owned);

    let report = send_ntfy(
        &ntfy_client().unwrap(),
        FakeClock::at(1_000).as_ref(),
        &NtfyRequest {
            server: &server.url,
            topics: &topics,
            title: "Captcha appeared",
            message: "GAMING-PC needs a captcha solved.",
            expires_at_ms: 60_000,
        },
    )
    .await
    .unwrap();

    let sent: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.body["topic"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(sent, ["t-moved", "t-limited", "t-flaky", "t-flaky"]);
    assert_eq!((report.attempted, report.delivered), (3, 1));
    let failure = report.failure.unwrap();
    assert!(failure.contains("redirected"), "{failure}");
    assert!(!failure.contains("t-"));

    let limited = FakeHttp::start(vec![Reply::Status(429, "")]).await;
    let report = send_ntfy(
        &ntfy_client().unwrap(),
        FakeClock::at(1_000).as_ref(),
        &NtfyRequest {
            server: &limited.url,
            topics: &topics[..1],
            title: "t",
            message: "m",
            expires_at_ms: 60_000,
        },
    )
    .await
    .unwrap();
    assert_eq!(limited.requests().len(), 1);
    assert!(report.failure.unwrap().contains("message limit"));
}

#[tokio::test]
async fn ntfy_sends_nothing_for_an_expired_alert_or_an_unsafe_address() {
    let server = FakeHttp::start(vec![]).await;
    let topics = ["neha-a".to_owned()];

    let report = send_ntfy(
        &ntfy_client().unwrap(),
        FakeClock::at(60_000).as_ref(),
        &NtfyRequest {
            server: &server.url,
            topics: &topics,
            title: "t",
            message: "m",
            expires_at_ms: 60_000,
        },
    )
    .await
    .unwrap();

    assert_eq!(report.attempted, 0);
    assert!(server.requests().is_empty());
    for unsafe_address in [
        "ftp://ntfy.sh",
        "https://user:secret@ntfy.sh",
        "https://ntfy.sh/?topic=x",
        "ntfy.sh",
        "https://",
    ] {
        assert!(server_address(unsafe_address).is_err(), "{unsafe_address}");
    }
    assert_eq!(
        server_address(" https://ntfy.sh/ ").unwrap(),
        "https://ntfy.sh"
    );
}

fn telegram(base: &str, secrets: Arc<MemorySecretStore>) -> TelegramNotifier {
    let notifier = TelegramNotifier::new(secrets, Arc::new(SystemClock))
        .unwrap()
        .with_api_base(base)
        .unwrap();
    notifier.configure(true, Some("4242"));
    notifier.set_token("123:SECRET-TOKEN").unwrap();
    notifier
}

#[tokio::test]
async fn telegram_waits_retry_after_then_sends_on_the_bot_path() {
    let server = FakeHttp::start(vec![Reply::Status(
        429,
        r#"{"ok":false,"error_code":429,"parameters":{"retry_after":1}}"#,
    )])
    .await;
    let notifier = telegram(&server.url, Arc::new(MemorySecretStore::new()));
    let started = Instant::now();

    notifier
        .notify(&alert(SystemClock.now_ms() + 60_000))
        .await
        .unwrap();

    assert!(started.elapsed() >= Duration::from_millis(900));
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].path, "/bot123:SECRET-TOKEN/sendMessage");
    assert_eq!(requests[1].body["chat_id"], "4242");
    assert_eq!(requests[1].body["disable_web_page_preview"], true);
    assert!(
        requests[1].body["text"]
            .as_str()
            .unwrap()
            .contains("GAMING-PC")
    );
}

#[tokio::test]
async fn telegram_never_shows_its_token_in_errors_debug_or_health() {
    let server = FakeHttp::start(vec![
        Reply::Status(401, r#"{"ok":false}"#),
        Reply::Status(401, r#"{"ok":false}"#),
    ])
    .await;
    let secrets = Arc::new(MemorySecretStore::new());
    let notifier = telegram(&server.url, secrets.clone());
    let expires = SystemClock.now_ms() + 60_000;

    let refused = notifier.notify(&alert(expires)).await.unwrap_err();
    let unreachable = telegram(&closed_port_url().await, secrets.clone())
        .notify(&alert(expires))
        .await
        .unwrap_err();
    let verify = notifier.verify().await.unwrap_err();
    let health = notifier.health().await;

    assert_eq!(server.requests().len(), 2);
    assert!(refused.message().contains("401"), "{refused}");
    for text in [
        refused.to_string(),
        unreachable.to_string(),
        verify.to_string(),
        format!("{health:?}"),
        format!("{notifier:?}"),
        format!("{:?}", Secret::new("123:SECRET-TOKEN")),
    ] {
        assert!(!text.contains("SECRET-TOKEN"), "{text}");
        assert!(!text.contains("/bot"), "{text}");
    }
    assert!(notifier.has_token());
    notifier.clear_token().unwrap();
    assert!(!notifier.has_token());
}

struct Recorder {
    name: &'static str,
    alerts: Mutex<Vec<u64>>,
    changed: Notify,
    /// While set, `notify` records its alert and then waits for `release`.
    hold: Mutex<bool>,
    release: Notify,
}

impl Recorder {
    fn new(name: &'static str, hold: bool) -> Arc<Self> {
        Arc::new(Self {
            name,
            alerts: Mutex::new(Vec::new()),
            changed: Notify::new(),
            hold: Mutex::new(hold),
            release: Notify::new(),
        })
    }

    fn sessions(&self) -> Vec<u64> {
        self.alerts.lock().unwrap().clone()
    }

    async fn wait_for(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let changed = self.changed.notified();
                if self.alerts.lock().unwrap().len() >= count {
                    return;
                }
                changed.await;
            }
        })
        .await
        .expect("alerts delivered");
    }

    fn let_go(&self) {
        *self.hold.lock().unwrap() = false;
        self.release.notify_waiters();
    }
}

#[async_trait]
impl Notifier for Recorder {
    fn name(&self) -> &str {
        self.name
    }

    async fn notify(&self, alert: &Alert) -> Result<(), NotifyError> {
        let released = self.release.notified();
        self.alerts.lock().unwrap().push(alert.session_id);
        self.changed.notify_waiters();
        if *self.hold.lock().unwrap() {
            released.await;
        }
        Ok(())
    }

    async fn health(&self) -> ChannelHealth {
        ChannelHealth::ok()
    }
}

#[tokio::test]
async fn hub_alerts_each_session_once_and_never_for_gone_or_expired_captchas() {
    let hub = NotificationHub::new(FakeClock::at(5_000));
    let recorder = Recorder::new("recorder", false);
    hub.register(recorder.clone());

    hub.publish(&event(CaptchaEventKind::Appeared, 1, 60_000));
    hub.publish(&event(CaptchaEventKind::Appeared, 1, 60_000));
    hub.publish(&event(CaptchaEventKind::Gone, 1, 60_000));
    hub.publish(&event(CaptchaEventKind::Appeared, 2, 5_000));
    hub.publish(&event(CaptchaEventKind::Appeared, 3, 60_000));
    recorder.wait_for(2).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(recorder.sessions(), [1, 3]);
}

#[tokio::test]
async fn stuck_channel_neither_delays_others_nor_delivers_alerts_that_expired_while_queued() {
    let clock = FakeClock::at(1_000);
    let hub = NotificationHub::new(clock.clone());
    let stuck = Recorder::new("stuck", true);
    let fast = Recorder::new("fast", false);
    hub.register(stuck.clone());
    hub.register(fast.clone());
    let published = QUEUE_CAPACITY as u64 + 2;

    for session in 1..=published {
        hub.publish(&event(CaptchaEventKind::Appeared, session, 60_000));
        // Lets the free channel drain; only the stuck one should fill up.
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    fast.wait_for(published as usize).await;
    stuck.wait_for(1).await;
    let health = hub.health().await;
    clock.set(60_000);
    stuck.let_go();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(fast.sessions(), (1..=published).collect::<Vec<_>>());
    let (_, stuck_health) = health.iter().find(|(name, _)| name == "stuck").unwrap();
    assert_eq!(stuck_health.status, HealthStatus::Degraded);
    assert_eq!(stuck_health.dropped_alerts, 1);
    assert_eq!(stuck.sessions(), [1]);
}

fn topic_of(subscribe_url: &str) -> &str {
    let tail = subscribe_url.rsplit('/').next().unwrap();
    tail.split('?').next().unwrap()
}

#[test]
fn ntfy_channels_persist_rotate_and_only_ever_show_masked_topics() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("notification_channels.json");
    let mut channels = NtfyChannels::load(&path).unwrap();

    let local = channels
        .create("Casa", "http://192.168.0.10:8080/")
        .unwrap();
    let public = channels.create("Rua", "https://ntfy.sh").unwrap();
    let local_url = channels.subscribe_url(&local.id).unwrap();
    let public_url = channels.subscribe_url(&public.id).unwrap();
    let topic = topic_of(&local_url).to_owned();

    assert!(
        local_url.starts_with("ntfy://192.168.0.10:8080/neha-"),
        "{local_url}"
    );
    assert!(local_url.ends_with("?secure=false"), "{local_url}");
    assert!(public_url.starts_with("ntfy://ntfy.sh/neha-") && !public_url.contains('?'));
    assert_eq!(topic.len(), "neha-".len() + 32);
    assert!(
        topic["neha-".len()..]
            .chars()
            .all(|c| c.is_ascii_hexdigit())
    );
    assert!(!format!("{local:?}").contains(&topic));
    assert!(
        !serde_json::to_string(&local.summary())
            .unwrap()
            .contains(&topic)
    );

    let rotated = channels.rotate(&local.id).unwrap();
    let rotated_url = channels.subscribe_url(&rotated.id).unwrap();
    assert_ne!(topic_of(&rotated_url), topic);

    let reloaded = NtfyChannels::load(&path).unwrap();
    assert_eq!(reloaded.list().len(), 2);
    assert_eq!(reloaded.subscribe_url(&local.id).unwrap(), rotated_url);
    let file: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(file["version"], 1);
    assert_eq!(file["telegram"], json!({"enabled": false, "chat_id": null}));
    assert_eq!(
        file["whatsapp"],
        json!({"enabled": false, "recipient": null})
    );
}

#[test]
fn damaged_channel_file_is_kept_and_a_failed_save_rolls_back() {
    let directory = tempdir().unwrap();
    let damaged = directory.path().join("damaged.json");
    fs::write(&damaged, "not json").unwrap();

    let error = NtfyChannels::load(&damaged).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(fs::read_to_string(&damaged).unwrap(), "not json");

    let path = directory.path().join("notification_channels.json");
    let mut channels = NtfyChannels::load(&path).unwrap();
    channels.create("Casa", "https://ntfy.sh").unwrap();
    fs::rename(&path, directory.path().join("backup.json")).unwrap();
    fs::create_dir(&path).unwrap();

    assert!(channels.create("Outro", "https://ntfy.sh").is_err());
    assert_eq!(channels.list().len(), 1);
}
