//! A long-running helper process that speaks JSON Lines: one command per stdin line, one event per
//! stdout line. Requests carry a string `id` that the reply echoes; everything else is an event.

use std::{
    collections::HashMap,
    ffi::OsString,
    fmt, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    runtime::Handle,
    sync::{broadcast, mpsc, oneshot, watch},
    time::{Instant, timeout, timeout_at},
};

/// Longer stdout lines are dropped unread; no reply of the protocol comes near it.
pub const MAX_LINE_BYTES: usize = 64 * 1024;
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_SHUTDOWN_GRACE: Duration = Duration::from_secs(6);
pub const DEFAULT_RESTART_BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];
/// Name of the helper as Tauri installs an `externalBin` next to the app: the target triple that
/// the build file carries is stripped.
pub const WHATSAPP_SIDECAR_NAME: &str = "whatsapp-sidecar";

const EVENT_CAPACITY: usize = 64;
const WRITE_QUEUE: usize = 32;
/// Lines the helper wrote just before exiting are still read for this long.
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(250);
/// After a kill, how long `shutdown` keeps waiting for the supervisor to settle.
const KILL_SETTLE: Duration = Duration::from_secs(2);
const MAX_ERROR_CODE_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidecarError {
    /// The helper is not running and is not about to start.
    NotRunning,
    /// No reply arrived in time; the request may still be carried out late.
    Timeout,
    /// The helper exited before it replied.
    Stopped,
    /// No Tokio runtime to run the helper on.
    NoRuntime,
    /// The helper answered with an `error` event. The code is a short `snake_case` word; the
    /// helper's message is never kept.
    Rejected { code: String },
}

impl fmt::Display for SidecarError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => formatter.write_str("the helper process is not running"),
            Self::Timeout => formatter.write_str("the helper process did not answer in time"),
            Self::Stopped => formatter.write_str("the helper process stopped before answering"),
            Self::NoRuntime => formatter.write_str("the helper process could not be started"),
            Self::Rejected { code } => write!(formatter, "the helper process refused ({code})"),
        }
    }
}

impl std::error::Error for SidecarError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartReason {
    /// The program could not be spawned (missing, not executable, ...).
    LaunchFailed,
    /// The process exited without being asked to.
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarStatus {
    Stopped,
    /// Spawned, `started` not seen yet.
    Starting,
    Running,
    /// Waiting out the backoff before the next launch.
    Restarting(RestartReason),
}

/// One stdout line of the helper. `Debug` shows only the event and the id: other fields can hold
/// a QR code or a pairing code.
#[derive(Clone, PartialEq)]
pub struct SidecarMessage {
    event: String,
    id: Option<String>,
    fields: Map<String, Value>,
}

impl SidecarMessage {
    fn parse(line: &[u8]) -> Option<Self> {
        let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(line) else {
            return None;
        };
        let event = match fields.remove("event") {
            Some(Value::String(event)) => event,
            _ => return None,
        };
        let id = match fields.remove("id") {
            Some(Value::String(id)) => Some(id),
            _ => None,
        };
        Some(Self { event, id, fields })
    }

    pub fn event(&self) -> &str {
        &self.event
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn str_field(&self, name: &str) -> Option<&str> {
        self.fields.get(name).and_then(Value::as_str)
    }

    pub fn bool_field(&self, name: &str) -> Option<bool> {
        self.fields.get(name).and_then(Value::as_bool)
    }

    pub fn u64_field(&self, name: &str) -> Option<u64> {
        self.fields.get(name).and_then(Value::as_u64)
    }

    /// The `code` of an `error` event, reduced to a short `snake_case` word.
    pub fn error_code(&self) -> String {
        sanitize_code(self.str_field("code"))
    }
}

impl fmt::Debug for SidecarMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SidecarMessage")
            .field("event", &self.event)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SidecarEvent {
    /// A line that answers no pending request: spontaneous events, and replies that arrive after
    /// their request timed out or repeat (a renewed QR code).
    Message(SidecarMessage),
    /// A line that answered a pending request, also handed to the requester. Subscribers see
    /// it in stdout order, before any later line (a renewed QR code after the first one).
    Reply(SidecarMessage),
    /// The process ended without being asked to; a restart follows.
    Exited,
}

/// How a child process is awaited and stopped; the real one wraps `tokio::process::Child`.
#[async_trait]
pub trait SidecarChild: Send {
    /// Resolves when the process has exited, with its exit code when there is one.
    async fn wait(&mut self) -> Option<i32>;
    async fn kill(&mut self);
}

pub struct SidecarProcess {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub child: Box<dyn SidecarChild>,
}

pub trait SidecarLauncher: Send + Sync {
    fn launch(&self) -> io::Result<SidecarProcess>;
}

/// Spawns a real program with piped stdin/stdout. Stderr is discarded: the helper logs there and
/// nothing of it may reach the app's logs.
#[derive(Debug, Clone)]
pub struct ProcessLauncher {
    program: PathBuf,
    args: Vec<OsString>,
}

impl ProcessLauncher {
    pub fn new<I, A>(program: impl Into<PathBuf>, args: I) -> Self
    where
        I: IntoIterator<Item = A>,
        A: Into<OsString>,
    {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    /// The WhatsApp helper installed next to the app executable, keeping its state in `auth_dir`.
    pub fn bundled(auth_dir: &Path) -> io::Result<Self> {
        let executable = tauri::utils::platform::current_exe()?;
        let directory = executable.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "the app directory is unknown")
        })?;
        let program = directory.join(format!(
            "{WHATSAPP_SIDECAR_NAME}{}",
            std::env::consts::EXE_SUFFIX
        ));
        Ok(Self::new(
            program,
            [
                OsString::from("--auth-dir"),
                auth_dir.as_os_str().to_owned(),
            ],
        ))
    }

    pub fn program(&self) -> &Path {
        &self.program
    }
}

impl SidecarLauncher for ProcessLauncher {
    fn launch(&self) -> io::Result<SidecarProcess> {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin pipe"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no stdout pipe"))?;
        Ok(SidecarProcess {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            child: Box::new(TokioChild(child)),
        })
    }
}

struct TokioChild(tokio::process::Child);

#[async_trait]
impl SidecarChild for TokioChild {
    async fn wait(&mut self) -> Option<i32> {
        self.0.wait().await.ok().and_then(|status| status.code())
    }

    async fn kill(&mut self) {
        let _ = self.0.kill().await;
    }
}

#[derive(Debug, Clone)]
pub struct SidecarOptions {
    pub request_timeout: Duration,
    /// How long `shutdown` lets the helper exit on its own before killing it.
    pub shutdown_grace: Duration,
    /// Delay before each restart; the last entry repeats. Reset by `started` or `ready`.
    pub restart_backoff: Vec<Duration>,
    /// Runtime for the supervisor task; the current one at `start` when `None`.
    pub handle: Option<Handle>,
}

impl Default for SidecarOptions {
    fn default() -> Self {
        Self {
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            shutdown_grace: DEFAULT_SHUTDOWN_GRACE,
            restart_backoff: DEFAULT_RESTART_BACKOFF.to_vec(),
            handle: None,
        }
    }
}

type Reply = Result<SidecarMessage, SidecarError>;

#[derive(Default)]
struct State {
    /// Line queue of the live process; `None` between processes.
    writer: Option<mpsc::Sender<String>>,
    pending: HashMap<String, oneshot::Sender<Reply>>,
    supervisor_running: bool,
}

struct Inner {
    launcher: Arc<dyn SidecarLauncher>,
    options: SidecarOptions,
    state: Mutex<State>,
    wanted: watch::Sender<bool>,
    status: watch::Sender<SidecarStatus>,
    events: broadcast::Sender<SidecarEvent>,
    next_id: AtomicU64,
    failures: AtomicUsize,
}

/// Client of one helper process: starts it, restarts it when it dies and matches replies to
/// requests. Dropping it asks the helper to shut down.
pub struct Sidecar {
    inner: Arc<Inner>,
}

impl Sidecar {
    pub fn new(launcher: Arc<dyn SidecarLauncher>, options: SidecarOptions) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Self {
            inner: Arc::new(Inner {
                launcher,
                options,
                state: Mutex::new(State::default()),
                wanted: watch::Sender::new(false),
                status: watch::Sender::new(SidecarStatus::Stopped),
                events,
                next_id: AtomicU64::new(1),
                failures: AtomicUsize::new(0),
            }),
        }
    }

    /// Starts the helper unless it already runs. Returns at once; the launch happens on the
    /// runtime.
    pub fn start(&self) -> Result<(), SidecarError> {
        let mut state = self.inner.lock_state();
        self.inner.wanted.send_replace(true);
        if state.supervisor_running {
            return Ok(());
        }
        let handle = match &self.inner.options.handle {
            Some(handle) => handle.clone(),
            None => Handle::try_current().map_err(|_| {
                self.inner.wanted.send_replace(false);
                SidecarError::NoRuntime
            })?,
        };
        state.supervisor_running = true;
        self.inner.failures.store(0, Ordering::Relaxed);
        // Set before the supervisor runs, so a request or health check made right after
        // `start` waits for the launch instead of finding the helper stopped.
        self.inner.set_status(SidecarStatus::Starting);
        handle.spawn(supervise(Arc::clone(&self.inner)));
        Ok(())
    }

    /// Asks the helper to exit, without waiting. It gets `shutdown_grace` before it is killed.
    pub fn stop(&self) {
        self.inner.wanted.send_replace(false);
    }

    /// Asks the helper to exit and waits until it has, killing it after `shutdown_grace`.
    pub async fn shutdown(&self) {
        self.stop();
        let mut status = self.inner.status.subscribe();
        let limit = self.inner.options.shutdown_grace + KILL_SETTLE;
        let _ = timeout(
            limit,
            status.wait_for(|status| *status == SidecarStatus::Stopped),
        )
        .await;
    }

    pub fn is_wanted(&self) -> bool {
        *self.inner.wanted.borrow()
    }

    pub fn status(&self) -> SidecarStatus {
        *self.inner.status.borrow()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SidecarEvent> {
        self.inner.events.subscribe()
    }

    /// Sends `{"id": <new>, "cmd": cmd, ...fields}` and waits for the event that echoes the id.
    /// An `error` event becomes `SidecarError::Rejected`. A request made while the helper is
    /// starting waits for it within the same timeout.
    pub async fn request(
        &self,
        cmd: &str,
        mut fields: Map<String, Value>,
        request_timeout: Option<Duration>,
    ) -> Reply {
        let deadline =
            Instant::now() + request_timeout.unwrap_or(self.inner.options.request_timeout);
        let id = self
            .inner
            .next_id
            .fetch_add(1, Ordering::Relaxed)
            .to_string();
        fields.insert("id".to_owned(), Value::String(id.clone()));
        fields.insert("cmd".to_owned(), Value::String(cmd.to_owned()));
        let mut line = Value::Object(fields).to_string();
        line.push('\n');

        let (reply_tx, reply_rx) = oneshot::channel();
        let writer = self.wait_for_writer(deadline, &id, reply_tx).await?;
        if timeout_at(deadline, writer.send(line))
            .await
            .map_or(true, |sent| sent.is_err())
        {
            let timed_out = Instant::now() >= deadline;
            self.inner.lock_state().pending.remove(&id);
            return Err(if timed_out {
                SidecarError::Timeout
            } else {
                SidecarError::NotRunning
            });
        }
        match timeout_at(deadline, reply_rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(SidecarError::Stopped),
            Err(_) => {
                self.inner.lock_state().pending.remove(&id);
                Err(SidecarError::Timeout)
            }
        }
    }

    /// Registers the pending reply against the live process, waiting for one to come up while
    /// the supervisor is launching it.
    async fn wait_for_writer(
        &self,
        deadline: Instant,
        id: &str,
        reply: oneshot::Sender<Reply>,
    ) -> Result<mpsc::Sender<String>, SidecarError> {
        let mut status = self.inner.status.subscribe();
        loop {
            {
                let mut state = self.inner.lock_state();
                if !*self.inner.wanted.borrow() {
                    return Err(SidecarError::NotRunning);
                }
                if let Some(writer) = state.writer.clone() {
                    state.pending.insert(id.to_owned(), reply);
                    return Ok(writer);
                }
                if matches!(*status.borrow_and_update(), SidecarStatus::Restarting(_)) {
                    return Err(SidecarError::NotRunning);
                }
            }
            match timeout_at(deadline, status.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Err(SidecarError::NotRunning),
                Err(_) => return Err(SidecarError::Timeout),
            }
        }
    }
}

impl fmt::Debug for Sidecar {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sidecar")
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_status(&self, status: SidecarStatus) {
        self.status.send_replace(status);
    }

    fn fail_pending(&self) {
        let pending = std::mem::take(&mut self.lock_state().pending);
        for (_, reply) in pending {
            let _ = reply.send(Err(SidecarError::Stopped));
        }
    }

    fn next_backoff(&self) -> Duration {
        let attempt = self.failures.fetch_add(1, Ordering::Relaxed);
        let backoff = &self.options.restart_backoff;
        backoff
            .get(attempt)
            .or_else(|| backoff.last())
            .copied()
            .unwrap_or(Duration::from_secs(1))
    }

    fn handle_line(&self, line: &[u8]) {
        let Some(message) = SidecarMessage::parse(line) else {
            return;
        };
        match message.event() {
            "started" => {
                self.failures.store(0, Ordering::Relaxed);
                self.set_status(SidecarStatus::Running);
            }
            "ready" => self.failures.store(0, Ordering::Relaxed),
            _ => {}
        }
        let waiting = message
            .id()
            .and_then(|id| self.lock_state().pending.remove(id));
        match waiting {
            Some(reply) => {
                let _ = self.events.send(SidecarEvent::Reply(message.clone()));
                let outcome = if message.event() == "error" {
                    Err(SidecarError::Rejected {
                        code: message.error_code(),
                    })
                } else {
                    Ok(message)
                };
                let _ = reply.send(outcome);
            }
            None => {
                let _ = self.events.send(SidecarEvent::Message(message));
            }
        }
    }

    /// Runs one process to its end. `true` when it exited without being asked to.
    async fn run(
        self: &Arc<Self>,
        process: SidecarProcess,
        wanted: &mut watch::Receiver<bool>,
    ) -> bool {
        let SidecarProcess {
            stdin,
            stdout,
            mut child,
        } = process;
        let (writer, lines) = mpsc::channel::<String>(WRITE_QUEUE);
        let write_task = tokio::spawn(write_lines(stdin, lines));
        let read_task = tokio::spawn(read_lines(Arc::clone(self), stdout));
        self.lock_state().writer = Some(writer.clone());

        let exited_alone = tokio::select! {
            _ = child.wait() => true,
            _ = wanted.wait_for(|wanted| !*wanted) => false,
        };
        self.lock_state().writer = None;
        if !exited_alone {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let _ = writer.try_send(format!("{{\"id\":\"{id}\",\"cmd\":\"shutdown\"}}\n"));
            drop(writer);
            if timeout(self.options.shutdown_grace, child.wait())
                .await
                .is_err()
            {
                child.kill().await;
                let _ = timeout(KILL_SETTLE, child.wait()).await;
            }
        } else {
            drop(writer);
        }
        let mut read_task = read_task;
        if timeout(DRAIN_AFTER_EXIT, &mut read_task).await.is_err() {
            read_task.abort();
        }
        write_task.abort();
        self.fail_pending();
        if exited_alone {
            let _ = self.events.send(SidecarEvent::Exited);
        }
        exited_alone
    }
}

async fn supervise(inner: Arc<Inner>) {
    let mut wanted = inner.wanted.subscribe();
    loop {
        {
            let mut state = inner.lock_state();
            if !*inner.wanted.borrow() {
                state.supervisor_running = false;
                state.writer = None;
                drop(state);
                inner.set_status(SidecarStatus::Stopped);
                inner.fail_pending();
                return;
            }
        }
        inner.set_status(SidecarStatus::Starting);
        let reason = match inner.launcher.launch() {
            Ok(process) => {
                if !inner.run(process, &mut wanted).await {
                    // Stopped on request: the loop ends, or relaunches at once if wanted again.
                    continue;
                }
                RestartReason::Exited
            }
            Err(_) => RestartReason::LaunchFailed,
        };
        if !*inner.wanted.borrow() {
            continue;
        }
        inner.set_status(SidecarStatus::Restarting(reason));
        let delay = inner.next_backoff();
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            _ = wanted.wait_for(|wanted| !*wanted) => {}
        }
    }
}

async fn write_lines(
    mut stdin: Box<dyn AsyncWrite + Send + Unpin>,
    mut lines: mpsc::Receiver<String>,
) {
    while let Some(line) = lines.recv().await {
        if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
            return;
        }
    }
    // Closing stdin is also a shutdown request for the helper.
    let _ = stdin.shutdown().await;
}

async fn read_lines(inner: Arc<Inner>, stdout: Box<dyn AsyncRead + Send + Unpin>) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        match read_capped_line(&mut reader, &mut line, MAX_LINE_BYTES).await {
            Ok(Some(true)) => {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                inner.handle_line(&line);
            }
            Ok(Some(false)) => {}
            Ok(None) | Err(_) => return,
        }
    }
}

/// Reads one `\n`-terminated line into `line`. `Some(false)` means the line was longer than `max`
/// and was skipped whole; `None` means end of stream.
async fn read_capped_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
    max: usize,
) -> io::Result<Option<bool>> {
    line.clear();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(if line.is_empty() && !oversized {
                None
            } else {
                Some(!oversized)
            });
        }
        let (chunk, used, complete) = match available.iter().position(|&byte| byte == b'\n') {
            Some(end) => (&available[..end], end + 1, true),
            None => (available, available.len(), false),
        };
        if !oversized {
            if line.len() + chunk.len() > max {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        reader.consume(used);
        if complete {
            return Ok(Some(!oversized));
        }
    }
}

fn sanitize_code(code: Option<&str>) -> String {
    match code {
        Some(code)
            if !code.is_empty()
                && code.len() <= MAX_ERROR_CODE_LEN
                && code.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                }) =>
        {
            code.to_owned()
        }
        _ => "unknown".to_owned(),
    }
}
