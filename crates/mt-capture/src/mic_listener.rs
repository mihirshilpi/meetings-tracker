//! Mic listener sidecar client and mic ownership (BACKEND-SPEC 1.2.4).

use std::collections::BTreeSet;
use std::sync::Arc;

use mt_core::paths::{SIDECAR_MIC_LISTENER, SidecarPaths};
use tokio::sync::broadcast;

use crate::Result;
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
};

pub struct MicListenerProtocol;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicListenerLine {
    CapabilityPid,
    CapabilityAggregate,
    MicStart(u32),
    MicStop(u32),
    MicActive,
    MicInactive,
}

impl SidecarProtocol for MicListenerProtocol {
    const NAME: &'static str = SIDECAR_MIC_LISTENER;
    type Event = MicListenerLine;

    fn argv(&self) -> Vec<std::ffi::OsString> {
        vec![]
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Null
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Lines
    }
    /// stderr is free text; ignored.
    fn parse_stderr(&mut self, line: &str) -> Option<MicListenerLine> {
        None
    }
    /// `CAPABILITY PID|AGGREGATE`, `MIC_START <pid>`, `MIC_STOP <pid>`, `MIC_ACTIVE`, `MIC_INACTIVE`; unknown ignored.
    fn parse_stdout(&mut self, line: &str) -> Option<MicListenerLine> {
        todo!()
    }
    /// CapabilityPid | CapabilityAggregate -> Ready.
    fn readiness(&self, ev: &MicListenerLine) -> Readiness {
        todo!()
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::MIC_LISTENER_READY_TIMEOUT_MS)
    }
    /// { max_restarts: 5, window: 5 min, backoff: [1 s, 2 s, 5 s, 10 s, 30 s], restart_on_fatal_ready: true }
    fn restart(&self) -> RestartPolicy {
        todo!()
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: std::time::Duration::from_millis(crate::constants::MIC_LISTENER_STOP_GRACE_MS),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicMode {
    Unknown,
    Pid,
    Aggregate,
}

/// Consumer state: who holds the mic. Replaces OpenWhispr's missing audioActivityDetector.
#[derive(Debug, Clone)]
pub struct MicOwnership {
    mode: MicMode,
    active_pids: BTreeSet<u32>,
    aggregate_active: bool,
    own_pids: BTreeSet<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalMicState {
    /// mode == Pid
    pub reliable: bool,
    pub external_active: bool,
    pub pids: Vec<u32>,
}

impl MicOwnership {
    /// Our pid + every sidecar pid we spawn (added via `add_own_pid`).
    pub fn new(own_pids: impl IntoIterator<Item = u32>) -> Self {
        todo!()
    }

    pub fn add_own_pid(&mut self, pid: u32) {
        todo!()
    }

    pub fn remove_own_pid(&mut self, pid: u32) {
        todo!()
    }

    /// Returns Some(state) when the externally visible state changed.
    pub fn apply(&mut self, line: MicListenerLine) -> Option<ExternalMicState> {
        todo!()
    }

    pub fn state(&self) -> ExternalMicState {
        todo!()
    }

    pub fn mode(&self) -> MicMode {
        self.mode
    }
}

/// App-lifetime mic listener: one supervisor, a broadcast of its lines, and the shared `MicOwnership`
/// (BACKEND-SPEC 1.2.11: both the detector and the session subscribe).
pub struct MicListenerShared {
    supervisor: parking_lot::Mutex<Option<Supervisor<MicListenerProtocol>>>,
    ownership: parking_lot::Mutex<MicOwnership>,
    tx: broadcast::Sender<ExternalMicState>,
}

impl MicListenerShared {
    pub fn start(paths: SidecarPaths, own_pids: impl IntoIterator<Item = u32>) -> Arc<Self> {
        todo!()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ExternalMicState> {
        self.tx.subscribe()
    }

    pub fn current(&self) -> ExternalMicState {
        self.ownership.lock().state()
    }

    pub fn add_own_pid(&self, pid: u32) {
        self.ownership.lock().add_own_pid(pid)
    }

    pub fn remove_own_pid(&self, pid: u32) {
        self.ownership.lock().remove_own_pid(pid)
    }

    pub async fn stop(&self) -> Result<()> {
        todo!()
    }
}
