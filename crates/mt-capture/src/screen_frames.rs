//! Screen keyframes sidecar client (BACKEND-SPEC 1.2.5, argv in 6.2).

use camino::Utf8PathBuf;
use mt_core::paths::{SIDECAR_SCREEN_KEYFRAMES, SidecarPaths};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::Result;
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};

pub struct ScreenFramesProtocol {
    pub output_dir: Utf8PathBuf,
    pub start_epoch_ms: i64,
    pub interval_ms: u32,
    pub settle_ms: u32,
    /// 300000 (6.2) — the 60000 in 1.2.5 is superseded by the argv table.
    pub heartbeat_ms: u32,
    pub threshold: f64,
    /// 1920
    pub max_long_edge: u32,
    pub bundle_ids: Vec<String>,
    pub exclude_bundle_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FramesEvent {
    Ready {
        #[serde(rename = "outputDir")]
        output_dir: String,
    },
    PresentingMode {
        mode: String,
    },
    Frame {
        path: String,
        #[serde(rename = "offsetMs")]
        offset_ms: u64,
        source: String,
        reason: String,
        #[serde(rename = "changeScore")]
        change_score: Option<f64>,
        width: u32,
        height: u32,
    },
    Error {
        /// permission_denied | capture_failed | write_failed | start_failed | unsupported_os
        code: String,
        message: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

impl SidecarProtocol for ScreenFramesProtocol {
    const NAME: &'static str = SIDECAR_SCREEN_KEYFRAMES;
    type Event = FramesEvent;

    /// Exactly the argv of BACKEND-SPEC 6.2.
    fn argv(&self) -> Vec<std::ffi::OsString> {
        todo!()
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Piped
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Null
    }
    fn parse_stderr(&mut self, line: &str) -> Option<FramesEvent> {
        todo!()
    }
    /// Ready -> Ready; Error{start_failed|unsupported_os} -> Fatal; Error{permission_denied} -> Neutral.
    fn readiness(&self, ev: &FramesEvent) -> Readiness {
        todo!()
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::FRAMES_READY_TIMEOUT_MS)
    }
    /// { max_restarts: 3, window: 30 s, backoff: [0, 2 s, 5 s], restart_on_fatal_ready: false }
    fn restart(&self) -> RestartPolicy {
        todo!()
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::CloseStdin {
            grace: std::time::Duration::from_millis(crate::constants::FRAMES_STOP_GRACE_MS),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentingMode {
    On,
    Off,
    Auto,
}

pub struct ScreenFramesClient {
    supervisor: Supervisor<ScreenFramesProtocol>,
}

impl ScreenFramesClient {
    pub fn start(
        paths: SidecarPaths,
        p: ScreenFramesProtocol,
    ) -> (Self, mpsc::Receiver<SupervisorEvent<FramesEvent>>) {
        todo!()
    }

    /// Writes "presenting on|off|auto".
    pub async fn set_presenting(&self, mode: PresentingMode) -> Result<()> {
        todo!()
    }

    /// Writes "snapshot".
    pub async fn snapshot_now(&self) -> Result<()> {
        todo!()
    }

    pub async fn stop(self) -> Result<()> {
        todo!()
    }
}
