//! sherpa-onnx WebSocket server supervisor shared by both engines (BACKEND-SPEC 1.3.2, 4.6).

pub mod offline;
pub mod online;
pub mod protocol;

use std::ffi::OsString;

use mt_capture::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
};
use mt_core::paths::{
    ModelPaths, SIDECAR_SHERPA_OFFLINE_WS, SIDECAR_SHERPA_ONLINE_WS, SidecarPaths,
};

use crate::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerKind {
    Online,
    Offline,
}

#[derive(Clone, Debug)]
pub struct SherpaServerConfig {
    pub kind: ServerKind,
    pub models: ModelPaths,
    pub sidecars: SidecarPaths,
    pub cores: usize,
}

/// Built from `SherpaServerConfig` + the chosen port.
pub struct SherpaServerProtocol {
    cfg: SherpaServerConfig,
    port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SherpaServerLine {
    Listening { port: u16 },
    Fatal(String),
    Log(String),
}

impl SherpaServerProtocol {
    pub fn new(cfg: SherpaServerConfig, port: u16) -> Self {
        Self { cfg, port }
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
        todo!()
    }
    /// `DYLD_LIBRARY_PATH=<sidecar dir>` (harmless on Linux).
    fn env(&self) -> Vec<(OsString, OsString)> {
        todo!()
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Null
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Lines
    }
    /// "Listening on:" -> Listening; "Failed to" / "what():" / "Check failed" -> Fatal; else Log.
    fn parse_stderr(&mut self, line: &str) -> Option<SherpaServerLine> {
        todo!()
    }
    /// Log only, scanned for "error"/"Failed" substrings.
    fn parse_stdout(&mut self, line: &str) -> Option<SherpaServerLine> {
        todo!()
    }
    fn readiness(&self, ev: &SherpaServerLine) -> Readiness {
        todo!()
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::SHERPA_READY_TIMEOUT_MS)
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

pub struct SherpaServer {
    cfg: SherpaServerConfig,
    inner: tokio::sync::Mutex<Option<Supervisor<SherpaServerProtocol>>>,
    port: parking_lot::Mutex<Option<u16>>,
    restarts: parking_lot::Mutex<Vec<std::time::Instant>>,
}

impl SherpaServer {
    pub fn new(cfg: SherpaServerConfig) -> Self {
        todo!()
    }

    /// Spawn if not running; pick the first free port 6006..=6029 by `TcpListener::bind(127.0.0.1)`; wait Listening
    /// (or TCP connect); warm up; mark engines.json. Returns the port.
    pub async fn ensure_ready(&self) -> Result<u16> {
        todo!()
    }

    /// `ws://127.0.0.1:<port>`
    pub fn ws_url(&self) -> Option<String> {
        todo!()
    }

    pub async fn stop(&self) {
        todo!()
    }

    /// Child alive (try_wait) and ready.
    pub fn is_running(&self) -> bool {
        todo!()
    }

    pub fn kind(&self) -> ServerKind {
        self.cfg.kind
    }
}

/// `(num_threads, num_work_threads)` per BACKEND-SPEC 1.3.2: `clamp(floor(cores*0.75), 1, 4)` when `cores >= 10`
/// else `min(3, max(1, cores/2))`; work threads 2 (online) / 3 (offline).
pub fn thread_flags(kind: ServerKind, cores: usize) -> (usize, usize) {
    todo!()
}
