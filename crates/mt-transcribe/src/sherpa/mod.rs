//! sherpa-onnx WebSocket server supervisor shared by both engines (BACKEND-SPEC 1.3.2, 4.6).
//!
//! [`SherpaServer`] owns at most one server process (online or offline kind). `ensure_ready` is idempotent and
//! serialised: it spawns the server through the generic [`Supervisor`] on the first free loopback port in
//! `SHERPA_PORT_RANGE` (6146..=6169), waits for readiness (a `Listening on` / `Started` log line **or** a TCP accept, whichever first,
//! within 60 s), warms it up and records the result in `engines.json`. The supervisor never restarts the server by
//! itself (`RestartPolicy::NEVER`); a dead server is respawned lazily by the next `ensure_ready`, at most
//! `SHERPA_MAX_RESTARTS` times per `SHERPA_RESTART_WINDOW_MS`, after which [`SherpaServer::is_unavailable`] is true
//! and the engines emit `EngineEvent::Unavailable`.

pub mod offline;
pub mod online;
pub mod protocol;
pub(crate) mod ws;

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use mt_capture::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};
use mt_core::paths::{
    ModelPaths, SIDECAR_SHERPA_OFFLINE_WS, SIDECAR_SHERPA_ONLINE_WS, SidecarPaths,
};

use crate::constants::{
    OFFLINE_REPLY_TIMEOUT_MS, SHERPA_MAX_RESTARTS, SHERPA_PORT_ATTEMPTS, SHERPA_PORT_RANGE,
    SHERPA_READY_TIMEOUT_MS, SHERPA_RESTART_WINDOW_MS, SHERPA_STDERR_TAIL_LINES,
    SHERPA_TCP_POLL_MS, SHERPA_WARMUP_TIMEOUT_MS, STREAM_RECONNECT_WINDOW_MS,
};
use crate::models::ModelManager;
use crate::{Error, Result};

/// Which sherpa WebSocket server binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerKind {
    /// `sherpa-onnx-online-ws` (streaming, primary).
    Online,
    /// `sherpa-onnx-ws` (offline fallback, one connection per utterance).
    Offline,
}

impl ServerKind {
    /// `engine_mode` value of `meeting.json` ("online_ws" | "offline_ws").
    pub fn engine_mode(self) -> &'static str {
        match self {
            ServerKind::Online => "online_ws",
            ServerKind::Offline => "offline_ws",
        }
    }
}

/// Everything needed to start one server.
#[derive(Clone, Debug)]
pub struct SherpaServerConfig {
    /// Online or offline server.
    pub kind: ServerKind,
    /// Where the Orukeet files are.
    pub models: ModelPaths,
    /// Where the binaries are.
    pub sidecars: SidecarPaths,
    /// Logical CPU count (drives the thread flags).
    pub cores: usize,
}

/// Built from `SherpaServerConfig` + the chosen port.
pub struct SherpaServerProtocol {
    cfg: SherpaServerConfig,
    port: u16,
    /// Offline only: omit `--model-type=nemo_transducer` (6.2: dropped when the server rejects it).
    without_model_type: bool,
}

/// One classified server log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SherpaServerLine {
    /// The server accepts connections.
    Listening {
        /// Port from the log line (the argv port when the line has none).
        port: u16,
    },
    /// A startup error (model load failure, address in use, abort).
    Fatal(String),
    /// Anything else worth logging.
    Log(String),
}

/// Readiness is enforced by [`SherpaServer::ensure_ready`] (log line **or** TCP accept within
/// `SHERPA_READY_TIMEOUT_MS`), so the supervisor's own gate must never fire first and kill a server that became
/// ready by TCP only.
const SUPERVISOR_READY_BACKSTOP: Duration = Duration::from_secs(24 * 60 * 60);

impl SherpaServerProtocol {
    /// Protocol for one spawn of the server described by `cfg` on `port`.
    pub fn new(cfg: SherpaServerConfig, port: u16) -> Self {
        Self {
            cfg,
            port,
            without_model_type: false,
        }
    }

    /// Offline server without `--model-type` (6.2 fallback when the binary rejects the flag).
    pub fn without_model_type(mut self, yes: bool) -> Self {
        self.without_model_type = yes;
        self
    }

    /// The port this spawn listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    fn model_args(&self) -> Vec<OsString> {
        let dir = self.cfg.models.orukeet_dir();
        vec![
            format!("--tokens={}", dir.join("tokens.txt")).into(),
            format!("--encoder={}", dir.join("encoder.int8.onnx")).into(),
            format!("--decoder={}", dir.join("decoder.int8.onnx")).into(),
            format!("--joiner={}", dir.join("joiner.int8.onnx")).into(),
            // The servers default to `--log-file=./log.txt`, and their cwd is the sidecar directory: inside the app
            // bundle that file breaks the bundle's code-signature seal. Their stderr already lands in the app log.
            "--log-file=/dev/null".into(),
        ]
    }

    /// BACKEND-SPEC 6.2 argv of the online server.
    pub fn online_args(&self) -> Vec<OsString> {
        let (threads, work) = thread_flags(ServerKind::Online, self.cfg.cores);
        let mut a = self.model_args();
        a.extend(
            [
                format!("--port={}", self.port),
                format!("--num-threads={threads}"),
                format!("--num-work-threads={work}"),
                "--loop-interval-ms=2".into(),
                "--end-tail-padding=0.6".into(),
                "--warm-up=0".into(),
                "--max-batch-size=4".into(),
                "--enable-endpoint=true".into(),
                "--rule1-min-trailing-silence=2.4".into(),
                "--rule2-min-trailing-silence=1.2".into(),
                "--rule3-min-utterance-length=20".into(),
            ]
            .map(OsString::from),
        );
        a
    }

    /// BACKEND-SPEC 6.2 argv of the offline server (`--model-type` dropped when `without_model_type`).
    pub fn offline_args(&self) -> Vec<OsString> {
        let (threads, work) = thread_flags(ServerKind::Offline, self.cfg.cores);
        let mut a = self.model_args();
        if !self.without_model_type {
            a.push("--model-type=nemo_transducer".into());
        }
        a.extend(
            [
                format!("--port={}", self.port),
                format!("--num-threads={threads}"),
                format!("--num-work-threads={work}"),
                "--max-batch-size=2".into(),
            ]
            .map(OsString::from),
        );
        a
    }

    fn classify(&self, line: &str) -> Option<SherpaServerLine> {
        let t = line.trim();
        if t.is_empty() {
            return None;
        }
        if t.contains("Listening on") || t.starts_with("Started") {
            return Some(SherpaServerLine::Listening {
                port: parse_port(t).unwrap_or(self.port),
            });
        }
        let lower = t.to_ascii_lowercase();
        if is_addr_in_use(&lower)
            || t.contains("Failed to")
            || t.contains("what():")
            || t.contains("Check failed")
        {
            return Some(SherpaServerLine::Fatal(t.to_owned()));
        }
        Some(SherpaServerLine::Log(t.to_owned()))
    }
}

impl SidecarProtocol for SherpaServerProtocol {
    /// Overridden at runtime by `name()` for the offline server.
    const NAME: &'static str = SIDECAR_SHERPA_ONLINE_WS;
    type Event = SherpaServerLine;

    fn name(&self) -> &'static str {
        match self.cfg.kind {
            ServerKind::Online => SIDECAR_SHERPA_ONLINE_WS,
            ServerKind::Offline => SIDECAR_SHERPA_OFFLINE_WS,
        }
    }
    /// BACKEND-SPEC 6.2 argv for the kind.
    fn argv(&self) -> Vec<OsString> {
        match self.cfg.kind {
            ServerKind::Online => self.online_args(),
            ServerKind::Offline => self.offline_args(),
        }
    }
    /// `DYLD_LIBRARY_PATH=<sidecar dir>` (harmless on Linux).
    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![(
            "DYLD_LIBRARY_PATH".into(),
            self.cfg.sidecars.dylib_dir().into_string().into(),
        )]
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Null
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Lines
    }
    /// "Listening on:" -> Listening; "Failed to" / "what():" / "Check failed" -> Fatal; else Log.
    fn parse_stderr(&mut self, line: &str) -> Option<SherpaServerLine> {
        self.classify(line)
    }
    /// Log only, scanned for "error"/"Failed" substrings.
    fn parse_stdout(&mut self, line: &str) -> Option<SherpaServerLine> {
        let t = line.trim();
        if t.contains("Listening on") {
            return self.classify(t);
        }
        let lower = t.to_ascii_lowercase();
        (lower.contains("error") || lower.contains("failed"))
            .then(|| SherpaServerLine::Log(t.to_owned()))
    }
    fn readiness(&self, ev: &SherpaServerLine) -> Readiness {
        match ev {
            SherpaServerLine::Listening { .. } => Readiness::Ready,
            SherpaServerLine::Fatal(m) => Readiness::Fatal(m.clone()),
            SherpaServerLine::Log(_) => Readiness::Neutral,
        }
    }
    /// The 60 s deadline is enforced by `SherpaServer::ensure_ready`; this is only a backstop.
    fn ready_timeout(&self) -> std::time::Duration {
        SUPERVISOR_READY_BACKSTOP
    }
    /// `max_restarts: 0`: lazy respawn on next use instead.
    fn restart(&self) -> RestartPolicy {
        RestartPolicy::NEVER
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: std::time::Duration::from_millis(crate::constants::SHERPA_STOP_GRACE_MS),
        }
    }
}

/// Life of one spawned server.
const LIFE_STARTING: u8 = 0;
const LIFE_READY: u8 = 1;
const LIFE_DEAD: u8 = 2;

/// One spawned server process and its event monitor.
struct Running {
    sup: Supervisor<SherpaServerProtocol>,
    port: u16,
    life: Arc<AtomicU8>,
    tail: Arc<parking_lot::Mutex<VecDeque<String>>>,
    monitor: tokio::task::JoinHandle<()>,
    /// Keeps the port out of this process's port scan until the server is gone.
    _claim: PortClaim,
}

impl Running {
    fn tail(&self) -> String {
        self.tail
            .lock()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn shutdown(self) {
        let Running { sup, monitor, .. } = self;
        if let Err(e) = sup.stop().await {
            tracing::debug!(error = %e, "sherpa: stop of supervisor reported an error");
        }
        monitor.abort();
    }
}

/// Why one start attempt failed.
struct StartFailure {
    msg: String,
    addr_in_use: bool,
    model_type_rejected: bool,
}

/// Supervisor of the sherpa WebSocket server (one process at a time).
pub struct SherpaServer {
    cfg: SherpaServerConfig,
    inner: tokio::sync::Mutex<Option<Running>>,
    /// (port, life) of the current process, readable without awaiting.
    status: parking_lot::Mutex<Option<(u16, Arc<AtomicU8>)>>,
    /// Respawns of a server that had been ready, inside the sliding window.
    restarts: parking_lot::Mutex<Vec<Instant>>,
    /// The server has been ready at least once (later spawns count as restarts).
    was_ready: AtomicBool,
    /// Offline: the binary rejected `--model-type`, keep it off.
    without_model_type: AtomicBool,
    recorder: Option<Arc<ModelManager>>,
    warm_up: bool,
}

impl SherpaServer {
    /// A stopped server; nothing is spawned until `ensure_ready`.
    pub fn new(cfg: SherpaServerConfig) -> Self {
        Self {
            cfg,
            inner: tokio::sync::Mutex::new(None),
            status: parking_lot::Mutex::new(None),
            restarts: parking_lot::Mutex::new(Vec::new()),
            was_ready: AtomicBool::new(false),
            without_model_type: AtomicBool::new(false),
            recorder: None,
            warm_up: true,
        }
    }

    /// Record start results and failures in `state/engines.json` through `models` ("mark engines.json").
    pub fn with_capability_store(mut self, models: Arc<ModelManager>) -> Self {
        self.recorder = Some(models);
        self
    }

    /// Skip the warm-up round trip after readiness (tools and tests; the app keeps it on).
    pub fn with_warm_up(mut self, on: bool) -> Self {
        self.warm_up = on;
        self
    }

    /// Spawn if not running; pick the first free port in `SHERPA_PORT_RANGE` (nothing accepting, bindable); wait Listening
    /// (or TCP connect); warm up; mark engines.json. Returns the port.
    pub async fn ensure_ready(&self) -> Result<u16> {
        let mut guard = self.inner.lock().await;
        if let Some(r) = guard.as_ref()
            && r.life.load(Ordering::Acquire) == LIFE_READY
        {
            return Ok(r.port);
        }
        if let Some(dead) = guard.take() {
            let tail = dead.tail();
            tracing::warn!(kind = ?self.cfg.kind, port = dead.port, %tail, "sherpa: server is gone; respawning lazily");
            *self.status.lock() = None;
            dead.shutdown().await;
        }
        if self.was_ready.load(Ordering::Acquire) {
            self.take_restart_budget()?;
        }
        if !self.cfg.models.orukeet_installed() {
            let msg = format!(
                "Orukeet model files missing in {}",
                self.cfg.models.orukeet_dir()
            );
            self.record(false, &msg);
            return Err(Error::ModelMissing(msg));
        }

        let mut tried: Vec<u16> = Vec::new();
        let mut last = String::from("no attempt made");
        let mut attempts = 0;
        while attempts < SHERPA_PORT_ATTEMPTS {
            attempts += 1;
            let Some(claim) = pick_free_port(&tried) else {
                last = format!("no free loopback port in {SHERPA_PORT_RANGE:?}");
                break;
            };
            let port = claim.port();
            let started = Instant::now();
            match self.start_on(claim).await {
                Ok(running) => {
                    let started_ms = started.elapsed().as_millis() as u64;
                    tracing::info!(kind = ?self.cfg.kind, port, started_ms, "sherpa: server ready");
                    if self.warm_up {
                        self.warm_up(port).await;
                    }
                    self.was_ready.store(true, Ordering::Release);
                    *self.status.lock() = Some((port, running.life.clone()));
                    *guard = Some(running);
                    if let Some(rec) = &self.recorder
                        && let Err(e) = rec.record_start(self.cfg.kind, started_ms)
                    {
                        tracing::warn!(error = %e, "sherpa: could not record start in engines.json");
                    }
                    return Ok(port);
                }
                Err(f) => {
                    tracing::warn!(kind = ?self.cfg.kind, port, error = %f.msg, "sherpa: start attempt failed");
                    last = f.msg;
                    tried.push(port);
                    if f.model_type_rejected
                        && self.cfg.kind == ServerKind::Offline
                        && !self.without_model_type.swap(true, Ordering::AcqRel)
                    {
                        tracing::warn!(
                            "sherpa: offline server rejected --model-type; retrying without it"
                        );
                        attempts -= 1;
                        continue;
                    }
                    if !f.addr_in_use {
                        break;
                    }
                }
            }
        }
        self.record(false, &last);
        Err(Error::ServerNotReady(last))
    }

    /// `ws://127.0.0.1:<port>`
    pub fn ws_url(&self) -> Option<String> {
        self.status
            .lock()
            .as_ref()
            .map(|(port, _)| format!("ws://127.0.0.1:{port}"))
    }

    /// Stops the server (SIGTERM, 5 s grace, SIGKILL). Idempotent.
    pub async fn stop(&self) {
        let mut guard = self.inner.lock().await;
        *self.status.lock() = None;
        if let Some(r) = guard.take() {
            tracing::info!(kind = ?self.cfg.kind, port = r.port, "sherpa: stopping server");
            r.shutdown().await;
        }
    }

    /// Child alive (try_wait) and ready.
    pub fn is_running(&self) -> bool {
        self.status
            .lock()
            .as_ref()
            .is_some_and(|(_, life)| life.load(Ordering::Acquire) == LIFE_READY)
    }

    /// The restart budget is spent and the server is not running: `EngineEvent::Unavailable` territory.
    pub fn is_unavailable(&self) -> bool {
        !self.is_running()
            && self.was_ready.load(Ordering::Acquire)
            && self.restarts_in_window() >= SHERPA_MAX_RESTARTS as usize
    }

    /// Which binary this server runs.
    pub fn kind(&self) -> ServerKind {
        self.cfg.kind
    }

    /// After a connection to the server failed: `ensure_ready` (respawning a dead server within the restart budget)
    /// and run `op` against the server URL, retrying for at most `STREAM_RECONNECT_WINDOW_MS`.
    ///
    /// The retry exists because a crash is seen by the client socket before the supervisor has reaped the child,
    /// so the first `ensure_ready` may still report the dying process as ready. An `ensure_ready` error (missing
    /// models, spent budget) ends the attempt at once.
    pub(crate) async fn with_recovery<T, F, Fut>(&self, mut op: F) -> Result<T>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(STREAM_RECONNECT_WINDOW_MS);
        loop {
            let port = self.ensure_ready().await?;
            match op(format!("ws://127.0.0.1:{port}")).await {
                Ok(t) => return Ok(t),
                Err(e) if tokio::time::Instant::now() < deadline => {
                    tracing::debug!(port, error = %e, "sherpa: server not usable yet; retrying");
                    tokio::time::sleep(Duration::from_millis(SHERPA_TCP_POLL_MS)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn restarts_in_window(&self) -> usize {
        let window = Duration::from_millis(SHERPA_RESTART_WINDOW_MS);
        let mut r = self.restarts.lock();
        r.retain(|t| t.elapsed() < window);
        r.len()
    }

    fn take_restart_budget(&self) -> Result<()> {
        if self.restarts_in_window() >= SHERPA_MAX_RESTARTS as usize {
            let msg = format!(
                "restart budget exhausted: {SHERPA_MAX_RESTARTS} restarts within {} min",
                SHERPA_RESTART_WINDOW_MS / 60_000
            );
            tracing::error!(kind = ?self.cfg.kind, %msg, "sherpa: server unavailable");
            self.record(false, &msg);
            return Err(Error::ServerNotReady(msg));
        }
        self.restarts.lock().push(Instant::now());
        Ok(())
    }

    fn record(&self, ok: bool, note: &str) {
        if let Some(rec) = &self.recorder
            && let Err(e) = rec.record_capability(self.cfg.kind, ok, note)
        {
            tracing::warn!(error = %e, "sherpa: could not update engines.json");
        }
    }

    async fn start_on(&self, claim: PortClaim) -> std::result::Result<Running, StartFailure> {
        let port = claim.port();
        let protocol = SherpaServerProtocol::new(self.cfg.clone(), port)
            .without_model_type(self.without_model_type.load(Ordering::Acquire));
        let (sup, events) = Supervisor::spawn(self.cfg.sidecars.clone(), protocol);
        let life = Arc::new(AtomicU8::new(LIFE_STARTING));
        let tail = Arc::new(parking_lot::Mutex::new(VecDeque::new()));
        let monitor = tokio::spawn(monitor(
            events,
            life.clone(),
            tail.clone(),
            self.cfg.kind,
            port,
        ));
        let running = Running {
            sup,
            port,
            life,
            tail,
            monitor,
            _claim: claim,
        };

        let wait = async {
            tokio::select! {
                r = running.sup.wait_ready() => r.map(|_| ()).map_err(|e| e.to_string()),
                () = tcp_accepts(port) => Ok(()),
            }
        };
        let outcome = match tokio::time::timeout(
            Duration::from_millis(SHERPA_READY_TIMEOUT_MS),
            wait,
        )
        .await
        {
            Ok(Ok(())) => {
                // The monitor may already have seen the child die; only a still-starting server becomes ready.
                match running.life.compare_exchange(
                    LIFE_STARTING,
                    LIFE_READY,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => Ok(()),
                    Err(_) => Err("server exited right after becoming ready".to_owned()),
                }
            }
            Ok(Err(msg)) => Err(msg),
            Err(_) => Err(format!("not ready within {SHERPA_READY_TIMEOUT_MS} ms")),
        };
        match outcome {
            Ok(()) => Ok(running),
            Err(msg) => {
                // Let the monitor collect the last lines before reading the tail.
                tokio::time::sleep(Duration::from_millis(20)).await;
                let tail = running.tail();
                let full = if tail.is_empty() {
                    msg
                } else {
                    format!("{msg}\n{tail}")
                };
                let lower = full.to_ascii_lowercase();
                running.shutdown().await;
                Err(StartFailure {
                    addr_in_use: is_addr_in_use(&lower),
                    model_type_rejected: lower.contains("model-type")
                        || lower.contains("model_type"),
                    msg: full,
                })
            }
        }
    }

    async fn warm_up(&self, port: u16) {
        let url = format!("ws://127.0.0.1:{port}");
        let budget = Duration::from_millis(SHERPA_WARMUP_TIMEOUT_MS);
        let fut = async {
            match self.cfg.kind {
                ServerKind::Online => ws::warm_up_online(&url).await,
                ServerKind::Offline => ws::offline_request(
                    &url,
                    &[0i16; 16_000],
                    Duration::from_millis(OFFLINE_REPLY_TIMEOUT_MS),
                )
                .await
                .map(|_| ()),
            }
        };
        match tokio::time::timeout(budget, fut).await {
            Ok(Ok(())) => tracing::debug!(port, "sherpa: warm-up done"),
            Ok(Err(e)) => tracing::warn!(port, error = %e, "sherpa: warm-up failed (ignored)"),
            Err(_) => tracing::warn!(port, "sherpa: warm-up timed out (ignored)"),
        }
    }
}

/// Drains the supervisor's events for one process: keeps the stderr tail, logs, and marks the process dead.
async fn monitor(
    mut events: tokio::sync::mpsc::Receiver<SupervisorEvent<SherpaServerLine>>,
    life: Arc<AtomicU8>,
    tail: Arc<parking_lot::Mutex<VecDeque<String>>>,
    kind: ServerKind,
    port: u16,
) {
    let push = |line: String| {
        let mut t = tail.lock();
        if t.len() >= SHERPA_STDERR_TAIL_LINES {
            t.pop_front();
        }
        t.push_back(line);
    };
    while let Some(ev) = events.recv().await {
        match ev {
            SupervisorEvent::Spawned { pid, .. } => {
                tracing::debug!(?kind, port, pid, "sherpa: spawned")
            }
            SupervisorEvent::Ready { pid } => {
                tracing::debug!(?kind, port, pid, "sherpa: log-line readiness")
            }
            SupervisorEvent::Event(SherpaServerLine::Listening { port: p }) => {
                tracing::debug!(?kind, port = p, "sherpa: listening");
            }
            SupervisorEvent::Event(SherpaServerLine::Fatal(l)) => {
                tracing::warn!(?kind, port, line = %l, "sherpa: server error");
                push(l);
            }
            SupervisorEvent::Event(SherpaServerLine::Log(l)) => {
                tracing::debug!(?kind, port, line = %l, "sherpa: server log");
                push(l);
            }
            SupervisorEvent::Stdout(_) => {}
            SupervisorEvent::Exited {
                pid,
                code,
                signal,
                during_stop,
            } => {
                life.store(LIFE_DEAD, Ordering::Release);
                if during_stop {
                    tracing::debug!(?kind, port, pid, ?code, ?signal, "sherpa: server stopped");
                } else {
                    tracing::warn!(?kind, port, pid, ?code, ?signal, "sherpa: server exited");
                }
            }
            SupervisorEvent::Restarting { .. } => {}
            SupervisorEvent::GaveUp { reason } => {
                life.store(LIFE_DEAD, Ordering::Release);
                push(reason);
            }
        }
    }
    life.store(LIFE_DEAD, Ordering::Release);
}

/// Resolves once something accepts TCP connections on `127.0.0.1:port` (polled every 250 ms).
async fn tcp_accepts(port: u16) {
    loop {
        tokio::time::sleep(Duration::from_millis(SHERPA_TCP_POLL_MS)).await;
        let connect = tokio::net::TcpStream::connect(("127.0.0.1", port));
        if let Ok(Ok(stream)) =
            tokio::time::timeout(Duration::from_millis(SHERPA_TCP_POLL_MS), connect).await
        {
            drop(stream);
            return;
        }
    }
}

/// Ports this process has picked for a sherpa server that is starting or running. A port leaves the set when
/// its [`PortClaim`] is dropped (the server stopped, died, or never became ready).
///
/// Without it two servers of one process (online and offline, or a respawn racing a start) could pick the same
/// port between the scan and the child's bind: one child then fails with "address in use" while the other
/// server's TCP readiness probe reaches the wrong child and streams audio to it.
static CLAIMED_PORTS: parking_lot::Mutex<BTreeSet<u16>> = parking_lot::Mutex::new(BTreeSet::new());

/// A port reserved in [`CLAIMED_PORTS`] for as long as this value lives.
#[derive(Debug)]
pub(crate) struct PortClaim(u16);

impl PortClaim {
    pub(crate) fn port(&self) -> u16 {
        self.0
    }
}

impl Drop for PortClaim {
    fn drop(&mut self) {
        CLAIMED_PORTS.lock().remove(&self.0);
    }
}

/// Claims the first port in [`SHERPA_PORT_RANGE`] that is not in `skip`, not claimed by another server of this
/// process, where nothing accepts a loopback connection and 127.0.0.1 can be bound right now.
///
/// The bind alone is not enough on macOS: with SO_REUSEADDR (std sets it) a 127.0.0.1 bind succeeds next to another
/// process's 0.0.0.0 listener, and the TCP readiness probe would then reach that process instead of ours.
pub(crate) fn pick_free_port(skip: &[u16]) -> Option<PortClaim> {
    let mut claimed = CLAIMED_PORTS.lock();
    let port = SHERPA_PORT_RANGE
        .filter(|p| !skip.contains(p) && !claimed.contains(p))
        .find(|p| {
            !loopback_accepts(*p) && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()
        })?;
    claimed.insert(port);
    Some(PortClaim(port))
}

/// Whether something already accepts TCP on 127.0.0.1:`port` (loopback answers or refuses at once).
fn loopback_accepts(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

fn is_addr_in_use(lower: &str) -> bool {
    lower.contains("address already in use")
        || lower.contains("address in use")
        || lower.contains("eaddrinuse")
}

/// Trailing `:<digits>` or ` <digits>` of a "Listening on" line.
fn parse_port(line: &str) -> Option<u16> {
    let digits: String = line
        .trim_end()
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().ok()
}

/// `(num_threads, num_work_threads)` per BACKEND-SPEC 1.3.2: `clamp(floor(cores*0.75), 1, 4)` when `cores >= 10`
/// else `min(3, max(1, cores/2))`; work threads 2 (online) / 3 (offline).
///
/// The offline server additionally caps `num_threads` at `cores / 3` so the spec's invariant
/// `work_threads * num_threads <= cores` holds for its 3 work threads too (8 cores: 2 x 3 = 6).
// Revision R3: the 1.3.2 formula alone gives 3 x 3 = 9 > 8 for the offline server on an 8-core machine.
pub fn thread_flags(kind: ServerKind, cores: usize) -> (usize, usize) {
    let base = if cores >= 10 {
        ((cores * 3) / 4).clamp(1, 4)
    } else {
        (cores / 2).clamp(1, 3)
    };
    match kind {
        ServerKind::Online => (base, 2),
        ServerKind::Offline => (base.min((cores / 3).max(1)), 3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;

    fn cfg(kind: ServerKind) -> SherpaServerConfig {
        SherpaServerConfig {
            kind,
            models: ModelPaths {
                root: Utf8PathBuf::from("/m"),
            },
            sidecars: SidecarPaths {
                dir: Utf8PathBuf::from("/bin"),
                host_suffix: "",
            },
            cores: 8,
        }
    }

    #[test]
    fn thread_flags_for_8_10_12_16_cores() {
        assert_eq!(thread_flags(ServerKind::Online, 8), (3, 2));
        assert_eq!(thread_flags(ServerKind::Online, 10), (4, 2));
        assert_eq!(thread_flags(ServerKind::Online, 12), (4, 2));
        assert_eq!(thread_flags(ServerKind::Online, 16), (4, 2));
        assert_eq!(thread_flags(ServerKind::Online, 4), (2, 2));
        assert_eq!(thread_flags(ServerKind::Online, 1), (1, 2));
        assert_eq!(thread_flags(ServerKind::Offline, 8), (2, 3));
        assert_eq!(thread_flags(ServerKind::Offline, 10), (3, 3));
        assert_eq!(thread_flags(ServerKind::Offline, 16), (4, 3));
        for cores in [8, 10, 12, 16] {
            for kind in [ServerKind::Online, ServerKind::Offline] {
                let (n, w) = thread_flags(kind, cores);
                assert!(n * w <= cores, "{kind:?} {cores}");
            }
        }
    }

    #[test]
    fn online_argv_matches_spec() {
        let p = SherpaServerProtocol::new(cfg(ServerKind::Online), 6007);
        let a: Vec<String> = p
            .argv()
            .into_iter()
            .map(|s| s.into_string().expect("utf8"))
            .collect();
        assert_eq!(a[0], "--tokens=/m/orukeet-v0.1.0/tokens.txt");
        assert_eq!(a[1], "--encoder=/m/orukeet-v0.1.0/encoder.int8.onnx");
        assert!(a.contains(&"--port=6007".to_owned()));
        assert!(a.contains(&"--num-threads=3".to_owned()));
        assert!(a.contains(&"--num-work-threads=2".to_owned()));
        assert!(a.contains(&"--end-tail-padding=0.6".to_owned()));
        assert!(a.contains(&"--rule3-min-utterance-length=20".to_owned()));
        assert!(!a.iter().any(|s| s.starts_with("--model-type")));
        assert_eq!(p.name(), SIDECAR_SHERPA_ONLINE_WS);
        let env = p.env();
        assert_eq!(env[0].0, OsString::from("DYLD_LIBRARY_PATH"));
        assert_eq!(env[0].1, OsString::from("/bin"));
    }

    #[test]
    fn offline_argv_and_model_type_fallback() {
        let p = SherpaServerProtocol::new(cfg(ServerKind::Offline), 6006);
        let a: Vec<String> = p
            .argv()
            .into_iter()
            .map(|s| s.into_string().expect("utf8"))
            .collect();
        assert!(a.contains(&"--model-type=nemo_transducer".to_owned()));
        assert!(a.contains(&"--num-work-threads=3".to_owned()));
        assert!(a.contains(&"--max-batch-size=2".to_owned()));
        assert_eq!(p.name(), SIDECAR_SHERPA_OFFLINE_WS);
        let p = p.without_model_type(true);
        assert!(
            !p.argv()
                .iter()
                .any(|s| s.to_string_lossy().starts_with("--model-type"))
        );
    }

    #[test]
    fn log_line_classification() {
        let mut p = SherpaServerProtocol::new(cfg(ServerKind::Online), 6010);
        assert_eq!(
            p.parse_stderr("Listening on: 6010"),
            Some(SherpaServerLine::Listening { port: 6010 })
        );
        assert_eq!(
            p.parse_stderr("Started! Listening on 127.0.0.1:6012"),
            Some(SherpaServerLine::Listening { port: 6012 })
        );
        assert!(matches!(
            p.parse_stderr("Failed to load model encoder.int8.onnx"),
            Some(SherpaServerLine::Fatal(_))
        ));
        assert!(matches!(
            p.parse_stderr("terminate called; what():  bind: Address already in use"),
            Some(SherpaServerLine::Fatal(_))
        ));
        assert!(matches!(
            p.parse_stderr("loading model"),
            Some(SherpaServerLine::Log(_))
        ));
        assert_eq!(p.parse_stderr("   "), None);
        assert_eq!(p.parse_stdout("config dump"), None);
        assert!(matches!(
            p.parse_stdout("some error here"),
            Some(SherpaServerLine::Log(_))
        ));
        assert_eq!(
            p.readiness(&SherpaServerLine::Listening { port: 1 }),
            Readiness::Ready
        );
        assert_eq!(
            p.readiness(&SherpaServerLine::Log("x".into())),
            Readiness::Neutral
        );
        assert!(matches!(
            p.readiness(&SherpaServerLine::Fatal("x".into())),
            Readiness::Fatal(_)
        ));
    }

    #[test]
    fn port_scan_skips_occupied_and_skipped_ports() {
        let first = pick_free_port(&[]).expect("some free port").port();
        assert!(SHERPA_PORT_RANGE.contains(&first));
        let _hold = std::net::TcpListener::bind(("127.0.0.1", first)).ok();
        let next = pick_free_port(&[]).expect("another free port").port();
        assert_ne!(next, first);
        let skipped = pick_free_port(&[next]).expect("free port").port();
        assert_ne!(skipped, next);
    }

    #[test]
    fn port_scan_skips_a_port_claimed_by_another_server_of_this_process() {
        let held = pick_free_port(&[]).expect("some free port");
        let other = pick_free_port(&[]).expect("another free port");
        assert_ne!(
            other.port(),
            held.port(),
            "a claimed port is not offered twice"
        );
        let first = held.port();
        drop(held);
        let again = pick_free_port(&[other.port()]).expect("free port");
        assert_eq!(again.port(), first, "dropping the claim frees the port");
    }

    #[test]
    fn port_scan_skips_a_port_another_process_listens_on_for_all_interfaces() {
        // OpenWhispr's sherpa servers bind 0.0.0.0; on macOS a 127.0.0.1 bind still succeeds beside them.
        let first = pick_free_port(&[]).expect("some free port").port();
        let _other = std::net::TcpListener::bind(("0.0.0.0", first)).expect("wildcard listener");
        let picked = pick_free_port(&[]).expect("another free port").port();
        assert_ne!(picked, first);
    }

    #[test]
    fn new_server_is_not_running() {
        let s = SherpaServer::new(cfg(ServerKind::Online));
        assert!(!s.is_running());
        assert!(s.ws_url().is_none());
        assert!(!s.is_unavailable());
        assert_eq!(s.kind(), ServerKind::Online);
    }

    #[tokio::test]
    async fn missing_models_is_model_missing() {
        let s = SherpaServer::new(cfg(ServerKind::Online));
        let e = s.ensure_ready().await.expect_err("no models at /m");
        assert!(matches!(e, Error::ModelMissing(_)));
    }
}
