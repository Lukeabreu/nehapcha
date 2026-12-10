use std::{
    io,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::{
    Alert, AlertKind, Clock, HealthStatus, Notifier, SystemClock,
    sidecar::{
        ProcessLauncher, Sidecar, SidecarChild, SidecarLauncher, SidecarOptions, SidecarProcess,
        SidecarStatus,
    },
    whatsapp::{WhatsAppEvent, WhatsAppNotifier, WhatsAppTimeouts, normalize_recipient},
};

enum Act {
    Say(Vec<Value>),
    Ignore,
    /// Ends the fake process, as a crash would.
    Exit,
}

type Script = Box<dyn Fn(&Value) -> Act + Send + Sync>;

/// Plays the sidecar over in-memory pipes and records every command line it receives.
struct FakeLauncher {
    script: Arc<Script>,
    commands: Arc<Mutex<Vec<Value>>>,
    launches: AtomicUsize,
    killed: Arc<AtomicBool>,
    ignore_eof: bool,
}

impl FakeLauncher {
    fn new(script: impl Fn(&Value) -> Act + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            script: Arc::new(Box::new(script)),
            commands: Arc::default(),
            launches: AtomicUsize::new(0),
            killed: Arc::default(),
            ignore_eof: false,
        })
    }

    fn deaf_to_shutdown() -> Arc<Self> {
        Arc::new(Self {
            script: Arc::new(Box::new(|_| Act::Ignore)),
            commands: Arc::default(),
            launches: AtomicUsize::new(0),
            killed: Arc::default(),
            ignore_eof: true,
        })
    }

    fn sent(&self, cmd: &str) -> Vec<Value> {
        self.commands
            .lock()
            .unwrap()
            .iter()
            .filter(|command| command["cmd"] == cmd)
            .cloned()
            .collect()
    }
}

struct FakeChild {
    task: tokio::task::JoinHandle<()>,
    killed: Arc<AtomicBool>,
}

#[async_trait]
impl SidecarChild for FakeChild {
    async fn wait(&mut self) -> Option<i32> {
        let _ = (&mut self.task).await;
        Some(0)
    }

    async fn kill(&mut self) {
        self.killed.store(true, Ordering::SeqCst);
        self.task.abort();
    }
}

impl SidecarLauncher for FakeLauncher {
    fn launch(&self) -> io::Result<SidecarProcess> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        let (app_stdin, fake_stdin) = tokio::io::duplex(256 * 1024);
        let (mut fake_stdout, app_stdout) = tokio::io::duplex(256 * 1024);
        let script = self.script.clone();
        let commands = self.commands.clone();
        let ignore_eof = self.ignore_eof;
        let task = tokio::spawn(async move {
            let started = json!({"event": "started", "version": "test"});
            let _ = fake_stdout
                .write_all(format!("{started}\n").as_bytes())
                .await;
            let mut lines = BufReader::new(fake_stdin).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(command) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                commands.lock().unwrap().push(command.clone());
                match script(&command) {
                    Act::Say(events) => {
                        for event in events {
                            let _ = fake_stdout.write_all(format!("{event}\n").as_bytes()).await;
                        }
                    }
                    Act::Ignore => {}
                    Act::Exit => return,
                }
            }
            if ignore_eof {
                std::future::pending::<()>().await;
            }
        });
        Ok(SidecarProcess {
            stdin: Box::new(app_stdin),
            stdout: Box::new(app_stdout),
            child: Box::new(FakeChild {
                task,
                killed: self.killed.clone(),
            }),
        })
    }
}

fn options() -> SidecarOptions {
    SidecarOptions {
        request_timeout: Duration::from_secs(5),
        shutdown_grace: Duration::from_millis(200),
        restart_backoff: vec![Duration::from_millis(50)],
        handle: None,
    }
}

fn notifier(launcher: Arc<FakeLauncher>) -> WhatsAppNotifier {
    WhatsAppNotifier::new(Sidecar::new(launcher, options()), Arc::new(SystemClock)).with_timeouts(
        WhatsAppTimeouts {
            send: Duration::from_millis(300),
            pair: Duration::from_secs(2),
            logout: Duration::from_secs(2),
            health: Duration::from_secs(1),
        },
    )
}

fn reply(command: &Value, event: Value) -> Act {
    let mut event = event;
    event["id"] = command["id"].clone();
    Act::Say(vec![event])
}

/// Answers `send` with `sent` and `health` with the given link state.
fn healthy(state: &'static str) -> impl Fn(&Value) -> Act + Send + Sync {
    move |command| match command["cmd"].as_str() {
        Some("send") => reply(command, json!({"event": "sent"})),
        Some("health") => reply(
            command,
            json!({"event": "health", "state": state, "queued": 0}),
        ),
        _ => Act::Ignore,
    }
}

fn alert(kind: AlertKind, expires_at_ms: u64) -> Alert {
    Alert {
        kind,
        session_id: 7,
        host_name: "GAMING-PC".to_owned(),
        occurred_at_ms: 1_000,
        expires_at_ms,
    }
}

fn in_a_minute() -> u64 {
    SystemClock.now_ms() + 60_000
}

#[tokio::test]
async fn notify_sends_only_the_alert_text_to_the_normalized_recipient() {
    let launcher = FakeLauncher::new(healthy("ready"));
    let whatsapp = notifier(launcher.clone());
    whatsapp.configure(true, Some("+55 11 99999-0021"));
    let expires = in_a_minute();

    whatsapp
        .notify(&alert(AlertKind::Appeared, expires))
        .await
        .unwrap();
    whatsapp
        .notify(&alert(AlertKind::Test, expires))
        .await
        .unwrap();

    let sends = launcher.sent("send");
    let id = sends[0]["id"].clone();
    assert_eq!(
        sends[0],
        json!({
            "id": id,
            "cmd": "send",
            "to": "5511999990021",
            "text": "Captcha appeared: GAMING-PC needs a captcha solved.",
            "expires_at_ms": expires,
        })
    );
    assert_eq!(
        sends[1]["text"],
        "Test alert from Neha Captcha on GAMING-PC."
    );
    assert!(!format!("{whatsapp:?}").contains("5511999990021"));
    whatsapp.shutdown().await;
}

#[tokio::test]
async fn expired_alerts_and_bad_recipients_never_reach_the_sidecar() {
    let launcher = FakeLauncher::new(healthy("ready"));
    let whatsapp = notifier(launcher.clone());
    whatsapp.configure(true, Some("5511999990021"));

    let expired = whatsapp
        .notify(&alert(AlertKind::Appeared, SystemClock.now_ms()))
        .await;
    whatsapp.configure(true, Some("12"));
    let invalid = whatsapp
        .notify(&alert(AlertKind::Appeared, in_a_minute()))
        .await;
    let health = whatsapp.health().await;

    assert!(expired.is_err() && invalid.is_err());
    assert!(launcher.sent("send").is_empty());
    assert_eq!(health.status, HealthStatus::Unconfigured);
    assert_eq!(
        normalize_recipient("120363-1234@g.us").as_deref(),
        Some("120363-1234@g.us")
    );
    for refused in [
        "1-2-3@g.us",
        "abc@g.us",
        "-12@g.us",
        "1234567",
        "1234567890123456",
    ] {
        assert_eq!(normalize_recipient(refused), None, "{refused}");
    }
    whatsapp.shutdown().await;
}

#[tokio::test]
async fn a_send_that_times_out_is_reported_once_and_never_resent() {
    let launcher = FakeLauncher::new(|command| match command["cmd"].as_str() {
        Some("health") => reply(
            command,
            json!({"event": "health", "state": "ready", "queued": 0}),
        ),
        _ => Act::Ignore,
    });
    let whatsapp = notifier(launcher.clone());
    whatsapp.configure(true, Some("5511999990021"));

    let outcome = whatsapp
        .notify(&alert(AlertKind::Appeared, in_a_minute()))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    assert!(outcome.is_err());
    assert_eq!(launcher.sent("send").len(), 1);
    whatsapp.shutdown().await;
}

/// Health once the helper has finished launching; until then it reports that it is starting.
async fn settled_health(whatsapp: &WhatsAppNotifier) -> super::ChannelHealth {
    for _ in 0..40 {
        let health = whatsapp.health().await;
        if health.message.as_deref() != Some("the WhatsApp helper is starting") {
            return health;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the helper never finished starting");
}

#[tokio::test]
async fn health_follows_the_link_state_the_sidecar_reports() {
    for (state, expected) in [
        ("ready", HealthStatus::Ok),
        ("idle", HealthStatus::Unconfigured),
        ("connecting", HealthStatus::Degraded),
        ("logged_out", HealthStatus::Unconfigured),
    ] {
        let whatsapp = notifier(FakeLauncher::new(healthy(state)));
        whatsapp.configure(true, Some("5511999990021"));

        let health = settled_health(&whatsapp).await;
        assert_eq!(health.status, expected, "{state} {health:?}");
        whatsapp.shutdown().await;
    }
    let off = notifier(FakeLauncher::new(healthy("ready")));
    off.configure(false, Some("5511999990021"));
    assert_eq!(off.health().await.status, HealthStatus::Disabled);
}

#[tokio::test]
async fn pairing_qrs_reach_subscribers_in_order_and_logout_does_not_pair_again() {
    let launcher = FakeLauncher::new(|command| match command["cmd"].as_str() {
        Some("pair") => {
            let id = command["id"].clone();
            Act::Say(vec![
                json!({"event": "qr", "id": id, "qr": "QR-ONE"}),
                json!({"event": "qr", "id": id, "qr": "QR-TWO"}),
                json!({"event": "ready", "me": "55*******21"}),
                json!({"event": "logged_out"}),
            ])
        }
        _ => Act::Ignore,
    });
    let whatsapp = notifier(launcher.clone());
    let mut events = whatsapp.subscribe();

    whatsapp.pair_qr().await.unwrap();
    let mut received = Vec::new();
    while received.len() < 4 {
        received.push(
            tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(
        received,
        [
            WhatsAppEvent::Qr {
                qr: "QR-ONE".to_owned()
            },
            WhatsAppEvent::Qr {
                qr: "QR-TWO".to_owned()
            },
            WhatsAppEvent::Ready {
                me_masked: "55*******21".to_owned()
            },
            WhatsAppEvent::LoggedOut,
        ]
    );
    assert!(!format!("{:?}", received[0]).contains("QR-ONE"));
    assert_eq!(launcher.sent("pair").len(), 1);
    whatsapp.shutdown().await;
}

#[tokio::test]
async fn a_dead_sidecar_fails_the_waiting_send_at_once_and_comes_back() {
    let crashes = Arc::new(AtomicUsize::new(0));
    let first_crash = crashes.clone();
    let launcher = FakeLauncher::new(move |command| match command["cmd"].as_str() {
        Some("send") if first_crash.fetch_add(1, Ordering::SeqCst) == 0 => Act::Exit,
        Some("health") => reply(
            command,
            json!({"event": "health", "state": "ready", "queued": 0}),
        ),
        _ => Act::Ignore,
    });
    let whatsapp = notifier(launcher.clone()).with_timeouts(WhatsAppTimeouts {
        send: Duration::from_secs(10),
        ..WhatsAppTimeouts::default()
    });
    whatsapp.configure(true, Some("5511999990021"));
    let started = Instant::now();

    let outcome = whatsapp
        .notify(&alert(AlertKind::Appeared, in_a_minute()))
        .await;
    let failed_after = started.elapsed();
    let mut health = whatsapp.health().await.status;
    for _ in 0..20 {
        if health == HealthStatus::Ok {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        health = whatsapp.health().await.status;
    }

    assert!(outcome.is_err());
    assert!(failed_after < Duration::from_secs(2), "{failed_after:?}");
    assert_eq!(health, HealthStatus::Ok);
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 2);
    whatsapp.shutdown().await;
}

#[tokio::test]
async fn shutdown_kills_a_sidecar_that_ignores_it_and_does_not_restart() {
    let launcher = FakeLauncher::deaf_to_shutdown();
    let sidecar = Sidecar::new(launcher.clone(), options());
    sidecar.start().unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    tokio::time::timeout(Duration::from_secs(3), sidecar.shutdown())
        .await
        .expect("shutdown finishes");
    tokio::time::sleep(Duration::from_millis(150)).await;

    assert!(matches!(sidecar.status(), SidecarStatus::Stopped));
    assert!(launcher.killed.load(Ordering::SeqCst));
    assert_eq!(launcher.sent("shutdown").len(), 1);
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);
}

/// Runs the real Node bundle with an empty auth directory and no network. Needs
/// `npm --prefix sidecars/whatsapp ci && npm --prefix sidecars/whatsapp run build` first.
#[tokio::test]
#[ignore = "needs the built Node sidecar"]
async fn real_sidecar_reports_an_unlinked_account_and_refuses_to_send() {
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sidecars/whatsapp/dist/whatsapp-sidecar.cjs");
    assert!(bundle.exists(), "build the sidecar first");
    let auth = tempfile::tempdir().unwrap();
    let launcher = ProcessLauncher::new(
        "node",
        [
            bundle.into_os_string(),
            "--auth-dir".into(),
            auth.path().as_os_str().to_owned(),
        ],
    );
    let whatsapp = WhatsAppNotifier::new(
        Sidecar::new(Arc::new(launcher), SidecarOptions::default()),
        Arc::new(SystemClock),
    );
    whatsapp.configure(true, Some("5511999990021"));

    let health = settled_health(&whatsapp).await;
    let sent = whatsapp
        .notify(&alert(AlertKind::Appeared, in_a_minute()))
        .await;
    let started = Instant::now();
    whatsapp.shutdown().await;

    assert_eq!(health.status, HealthStatus::Unconfigured, "{health:?}");
    assert!(sent.is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
}
