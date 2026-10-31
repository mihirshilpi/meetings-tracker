//! Generic sidecar supervisor (BACKEND-SPEC 1.2.1, contract 4.7, tests 7.3). Nothing else calls `Command::new`.

pub mod signals;
pub mod stderr;

use std::ffi::OsString;
use std::marker::PhantomData;
use std::time::Duration;

use mt_core::paths::SidecarPaths;
use tokio::sync::mpsc;

use crate::Result;

pub trait SidecarProtocol: Send + 'static {
    /// Sidecar name as in `mt_core::paths::SIDECAR_*`; resolved through `SidecarPaths`.
    const NAME: &'static str;
    type Event: Send + std::fmt::Debug + 'static;

    /// Runtime override of `NAME` (only `SherpaServerProtocol` needs it, BACKEND-SPEC 1.3.2).
    fn name(&self) -> &'static str {
        Self::NAME
    }
    fn argv(&self) -> Vec<OsString>;
    /// `DYLD_LIBRARY_PATH` for the sherpa family.
    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![]
    }
    fn stdin(&self) -> StdinMode;
    fn stdout(&self) -> StdoutMode;
    /// Parse one stderr line. Return None to ignore (non-JSON diagnostics).
    fn parse_stderr(&mut self, line: &str) -> Option<Self::Event>;
    /// Parse one stdout line (only when `stdout() == Lines`).
    fn parse_stdout(&mut self, line: &str) -> Option<Self::Event> {
        None
    }
    /// Classify an event for the readiness gate.
    fn readiness(&self, ev: &Self::Event) -> Readiness;
    fn ready_timeout(&self) -> Duration;
    fn restart(&self) -> RestartPolicy;
    fn stop(&self) -> StopStrategy;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StdinMode {
    Null,
    Piped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StdoutMode {
    Null,
    Lines,
    Bytes { read_buf: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    Fatal(String),
    Neutral,
}

#[derive(Clone, Debug)]
pub struct RestartPolicy {
    /// Within `window`; 0 = never restart.
    pub max_restarts: u32,
    pub window: Duration,
    /// Per attempt, last value repeats.
    pub backoff: &'static [Duration],
    /// false: a Fatal readiness event (e.g. permission_denied) stops the supervisor for good.
    pub restart_on_fatal_ready: bool,
}

impl RestartPolicy {
    pub const NEVER: RestartPolicy = RestartPolicy {
        max_restarts: 0,
        window: Duration::MAX,
        backoff: &[],
        restart_on_fatal_ready: false,
    };
}

#[derive(Clone, Debug)]
pub enum StopStrategy {
    /// Close stdin, wait `grace`, then SIGTERM, wait `grace`, then SIGKILL. (screen-keyframes, observer)
    CloseStdin { grace: Duration },
    /// SIGTERM, wait `grace`, then SIGKILL. (everything else)
    SigTerm { grace: Duration },
}

#[derive(Debug)]
pub enum SupervisorEvent<E> {
    Spawned {
        pid: u32,
        attempt: u32,
    },
    Ready {
        pid: u32,
    },
    Event(E),
    /// Only for `StdoutMode::Bytes`. Chunks are whatever read() returned; never assume framing.
    Stdout(bytes::Bytes),
    Exited {
        pid: u32,
        code: Option<i32>,
        signal: Option<i32>,
        during_stop: bool,
    },
    Restarting {
        attempt: u32,
        reason: RestartReason,
        delay: Duration,
    },
    /// Budget exhausted or Fatal readiness; supervisor is now Stopped.
    GaveUp {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartReason {
    Exited,
    ReadyTimeout,
    /// Watchdog: "no_audio_delivered", "device_invalidated".
    Requested(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorState {
    Starting,
    Ready,
    Restarting,
    Stopping,
    Stopped,
}

/// How the child died after `stop()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitStatusSummary {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    /// SIGKILL was needed.
    pub killed: bool,
}

/// Commands the public API sends to the supervisor task.
#[derive(Debug)]
pub(crate) enum SupervisorCommand {
    WriteStdin(String),
    RequestRestart(String),
    Stop(tokio::sync::oneshot::Sender<Result<ExitStatusSummary>>),
}

pub struct Supervisor<P: SidecarProtocol> {
    task: tokio::task::JoinHandle<()>,
    cmd: mpsc::Sender<SupervisorCommand>,
    state: std::sync::Arc<parking_lot::Mutex<(SupervisorState, Option<u32>)>>,
    _protocol: PhantomData<P>,
}

impl<P: SidecarProtocol> Supervisor<P> {
    /// Resolves `P::NAME` through `paths`; a missing binary is `GaveUp` immediately with the path in the message.
    pub fn spawn(
        paths: SidecarPaths,
        protocol: P,
    ) -> (Self, mpsc::Receiver<SupervisorEvent<P::Event>>) {
        todo!()
    }

    /// Resolves on `Ready` with the pid, errs on `GaveUp`/timeout.
    pub async fn wait_ready(&self) -> Result<u32> {
        todo!()
    }

    /// Appends "\n"; Err if `StdinMode::Null` or child gone.
    pub async fn write_stdin(&self, line: &str) -> Result<()> {
        todo!()
    }

    /// Counts against the budget.
    pub async fn request_restart(&self, reason: &str) -> Result<()> {
        todo!()
    }

    /// Applies `StopStrategy`, waits at most `2 * grace + 1 s`, returns how it died.
    pub async fn stop(self) -> Result<ExitStatusSummary> {
        todo!()
    }

    pub fn pid(&self) -> Option<u32> {
        self.state.lock().1
    }

    pub fn state(&self) -> SupervisorState {
        self.state.lock().0
    }
}
