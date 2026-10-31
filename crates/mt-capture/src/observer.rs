//! Meeting observer sidecar client (BACKEND-SPEC 1.2.6, protocol 2.2, events 2.3).

use std::sync::Arc;

use camino::Utf8PathBuf;
use mt_core::paths::{SIDECAR_MEETING_OBSERVER, SidecarPaths};
use serde::Deserialize;
use tokio::sync::broadcast;

use crate::Result;
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// Shape fixed by BACKEND-SPEC 2.3 / 1.2.11; events are short-lived, boxing would change the agreed API.
#[allow(clippy::large_enum_variant)]
pub enum ObserverEvent {
    Hello {
        version: String,
        ax_trusted: bool,
        screen_recording: bool,
        adapter_version: String,
    },
    Apps {
        apps: Vec<ObservedApp>,
    },
    Windows(ObservedWindows),
    Roster {
        source: String,
        participants: Vec<Participant>,
        count: u32,
        truncated: bool,
    },
    ActiveSpeaker {
        name: Option<String>,
        confidence: String,
        available: bool,
    },
    AxStatus {
        available: bool,
        reason: Option<String>,
        web_area_pid: Option<u32>,
    },
    Error {
        code: String,
        message: Option<String>,
    },
    Heartbeat {
        uptime_ms: u64,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ObservedApp {
    pub bundle_id: String,
    pub pid: u32,
    pub name: String,
    pub helper_pids: Vec<u32>,
    pub launched_at: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ObservedWindows {
    pub owner_pid: u32,
    pub call_window: Option<WindowInfo>,
    pub main_window: Option<WindowInfo>,
    pub compact_window: Option<WindowInfo>,
    pub popout_windows: Vec<WindowInfo>,
    pub presenting_toolbar: Option<WindowInfo>,
    pub sharing: String,
    pub all: Vec<WindowInfo>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WindowInfo {
    pub id: u32,
    pub title: Option<String>,
    pub meeting_name: Option<String>,
    pub bounds: Bounds,
    pub layer: i32,
    pub on_screen: bool,
    pub class: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Participant {
    pub name: String,
    pub muted: Option<bool>,
    pub speaking: Option<bool>,
    pub role: Option<String>,
}

pub struct MeetingObserverProtocol {
    pub bundle_prefixes: Vec<String>,
    pub self_pid: u32,
    pub ax: bool,
    pub adapter_path: Option<Utf8PathBuf>,
}

impl SidecarProtocol for MeetingObserverProtocol {
    const NAME: &'static str = SIDECAR_MEETING_OBSERVER;
    type Event = ObserverEvent;

    /// Exactly the argv of BACKEND-SPEC 6.2.
    fn argv(&self) -> Vec<std::ffi::OsString> {
        todo!()
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Piped
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Lines
    }
    /// stderr is free text; logged, never parsed.
    fn parse_stderr(&mut self, line: &str) -> Option<ObserverEvent> {
        None
    }
    fn parse_stdout(&mut self, line: &str) -> Option<ObserverEvent> {
        todo!()
    }
    /// Hello -> Ready.
    fn readiness(&self, ev: &ObserverEvent) -> Readiness {
        todo!()
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::OBSERVER_READY_TIMEOUT_MS)
    }
    /// { max_restarts: 5, window: 5 min, backoff: [1 s, 2 s, 5 s, 10 s, 30 s], restart_on_fatal_ready: true }
    fn restart(&self) -> RestartPolicy {
        todo!()
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::CloseStdin {
            grace: std::time::Duration::from_millis(crate::constants::OBSERVER_STOP_GRACE_MS),
        }
    }
}

/// Last apps/windows/roster/active_speaker/ax_status, for late subscribers.
#[derive(Debug, Clone, Default)]
pub struct ObserverSnapshot {
    pub hello: Option<ObserverEvent>,
    pub apps: Vec<ObservedApp>,
    pub windows: Option<ObservedWindows>,
    pub roster: Vec<Participant>,
    pub active_speaker: Option<String>,
    pub ax_available: Option<bool>,
    /// Observer gave up (budget exhausted) or binary missing: detection falls back to mic-only dwell.
    pub unavailable: bool,
}

pub struct ObserverClient {
    supervisor: parking_lot::Mutex<Option<Supervisor<MeetingObserverProtocol>>>,
    tx: broadcast::Sender<ObserverEvent>,
    latest: parking_lot::Mutex<ObserverSnapshot>,
}

impl ObserverClient {
    pub fn start(paths: SidecarPaths, p: MeetingObserverProtocol) -> Self {
        todo!()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ObserverEvent> {
        self.tx.subscribe()
    }

    pub fn latest(&self) -> ObserverSnapshot {
        self.latest.lock().clone()
    }

    /// Writes "ax on" / "ax off".
    pub async fn set_ax(&self, on: bool) -> Result<()> {
        todo!()
    }

    pub async fn stop(self) -> Result<()> {
        todo!()
    }
}

/// App-lifetime observer shared by the detector (idle) and the `CaptureSession` (recording).
pub type ObserverShared = Arc<ObserverClient>;
