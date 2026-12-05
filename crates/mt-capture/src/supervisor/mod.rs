//! Generic sidecar supervisor (BACKEND-SPEC 1.2.1, contract 4.7, tests 7.3). Nothing else calls `Command::new`.
//!
//! One Tokio task owns the child process. It spawns it, splits stderr (and stdout in `Lines` mode) into lines,
//! forwards stdout bytes in `Bytes` mode, runs the readiness gate, applies the sliding-window restart budget and the
//! graceful stop strategy. The [`Supervisor`] handle talks to that task over a bounded command channel; dropping the
//! handle kills the child and its whole process group.
//!
//! This module is deliberately protocol-agnostic (no audio, no JSON): `mt-transcribe` reuses it for sherpa-onnx.

pub mod registry;
pub mod signals;
pub mod stderr;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::marker::PhantomData;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use camino::Utf8PathBuf;
use mt_core::paths::SidecarPaths;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::constants::{
    STDERR_MAX_LINE_BYTES, STDOUT_MAX_LINE_BYTES, SUPERVISOR_CHANNEL_CAPACITY, SUPERVISOR_DRAIN_MS,
    SUPERVISOR_IO_CHANNEL_CAPACITY,
};
use crate::{Error, Result};

use self::stderr::LineSplitter;

/// Everything the generic supervisor needs to know about one sidecar binary.
pub trait SidecarProtocol: Send + 'static {
    /// Sidecar name as in `mt_core::paths::SIDECAR_*`; resolved through `SidecarPaths`.
    const NAME: &'static str;
    /// Parsed event type (one per stderr/stdout line).
    type Event: Send + std::fmt::Debug + 'static;

    /// Runtime override of `NAME` (only `SherpaServerProtocol` needs it, BACKEND-SPEC 1.3.2).
    fn name(&self) -> &'static str {
        Self::NAME
    }
    /// Arguments after the binary (BACKEND-SPEC 6.2).
    fn argv(&self) -> Vec<OsString>;
    /// `DYLD_LIBRARY_PATH` for the sherpa family.
    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![]
    }
    /// How the child's stdin is wired.
    fn stdin(&self) -> StdinMode;
    /// How the child's stdout is consumed.
    fn stdout(&self) -> StdoutMode;
    /// Parse one stderr line. Return None to ignore (non-JSON diagnostics).
    fn parse_stderr(&mut self, line: &str) -> Option<Self::Event>;
    /// Parse one stdout line (only when `stdout() == Lines`).
    fn parse_stdout(&mut self, line: &str) -> Option<Self::Event> {
        let _ = line;
        None
    }
    /// Classify an event for the readiness gate.
    fn readiness(&self, ev: &Self::Event) -> Readiness;
    /// How long a fresh child may take to produce its first `Ready` event.
    fn ready_timeout(&self) -> Duration;
    /// Restart budget and backoff.
    fn restart(&self) -> RestartPolicy;
    /// How `stop()` (and supervisor-initiated kills) end the child.
    fn stop(&self) -> StopStrategy;
}

/// Child stdin wiring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StdinMode {
    /// `/dev/null`.
    Null,
    /// A pipe written by [`Supervisor::write_stdin`]; closed on stop.
    Piped,
}

/// Child stdout wiring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StdoutMode {
    /// `/dev/null`.
    Null,
    /// Split on `\n` and passed to [`SidecarProtocol::parse_stdout`].
    Lines,
    /// Forwarded as [`SupervisorEvent::Stdout`] chunks, reading at most `read_buf` bytes at a time.
    Bytes {
        /// Read buffer size in bytes.
        read_buf: usize,
    },
}

/// Readiness classification of one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    /// The sidecar is up.
    Ready,
    /// The sidecar cannot start (e.g. permission denied).
    Fatal(String),
    /// Not relevant to readiness.
    Neutral,
}

/// Restart budget of one sidecar.
#[derive(Clone, Debug)]
pub struct RestartPolicy {
    /// Within `window`; 0 = never restart.
    pub max_restarts: u32,
    /// Sliding window over which restarts are counted.
    pub window: Duration,
    /// Per attempt, last value repeats.
    pub backoff: &'static [Duration],
    /// false: a Fatal readiness event (e.g. permission_denied) stops the supervisor for good.
    pub restart_on_fatal_ready: bool,
}

impl RestartPolicy {
    /// No restarts at all; a fatal readiness event gives up.
    pub const NEVER: RestartPolicy = RestartPolicy {
        max_restarts: 0,
        window: Duration::MAX,
        backoff: &[],
        restart_on_fatal_ready: false,
    };

    /// Delay before the restart with zero-based ordinal `n` within the window (last value repeats).
    pub fn backoff_for(&self, n: usize) -> Duration {
        match self.backoff.len() {
            0 => Duration::ZERO,
            len => self.backoff[n.min(len - 1)],
        }
    }
}

/// How a child is stopped.
#[derive(Clone, Debug)]
pub enum StopStrategy {
    /// Close stdin, wait `grace`, then SIGTERM, wait `grace`, then SIGKILL. (screen-keyframes, observer)
    CloseStdin {
        /// Wait after each step.
        grace: Duration,
    },
    /// SIGTERM, wait `grace`, then SIGKILL. (everything else)
    SigTerm {
        /// Wait after SIGTERM.
        grace: Duration,
    },
}

impl StopStrategy {
    /// The per-step grace period.
    pub fn grace(&self) -> Duration {
        match self {
            StopStrategy::CloseStdin { grace } | StopStrategy::SigTerm { grace } => *grace,
        }
    }

    /// Upper bound of a stop: `2 * grace + 1 s` (BACKEND-SPEC 1.2.1 rule 5).
    pub fn budget(&self) -> Duration {
        self.grace()
            .saturating_mul(2)
            .saturating_add(Duration::from_secs(1))
    }
}

/// What the supervisor reports to its owner.
#[derive(Debug)]
pub enum SupervisorEvent<E> {
    /// A child process was started (`attempt` 0 is the first spawn).
    Spawned {
        /// Child pid.
        pid: u32,
        /// Zero-based spawn ordinal.
        attempt: u32,
    },
    /// The readiness gate passed for this child.
    Ready {
        /// Child pid.
        pid: u32,
    },
    /// A parsed protocol event.
    Event(E),
    /// Only for `StdoutMode::Bytes`. Chunks are whatever read() returned; never assume framing.
    Stdout(bytes::Bytes),
    /// The child exited. `during_stop` is true when the supervisor ended it (stop, restart request, ready timeout,
    /// fatal readiness), false for an unexpected exit.
    Exited {
        /// Child pid.
        pid: u32,
        /// Exit code, if it exited normally.
        code: Option<i32>,
        /// Terminating signal, if any.
        signal: Option<i32>,
        /// Whether the supervisor caused the exit.
        during_stop: bool,
    },
    /// A restart is scheduled after `delay`.
    Restarting {
        /// The spawn ordinal of the upcoming child.
        attempt: u32,
        /// Why.
        reason: RestartReason,
        /// Backoff before the spawn.
        delay: Duration,
    },
    /// Budget exhausted or Fatal readiness; supervisor is now Stopped.
    GaveUp {
        /// Human-readable reason (includes the binary path when it is missing).
        reason: String,
    },
}

/// Why a child is being restarted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartReason {
    /// Unexpected exit.
    Exited,
    /// No `Ready` within `ready_timeout`.
    ReadyTimeout,
    /// Watchdog: "no_audio_delivered", "device_invalidated".
    Requested(String),
}

/// Coarse supervisor state, readable without awaiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorState {
    /// A child is spawned (or about to be) and has not passed the readiness gate.
    Starting,
    /// The current child is ready.
    Ready,
    /// Waiting out the backoff before the next spawn.
    Restarting,
    /// `stop()` is in progress.
    Stopping,
    /// Stopped for good (stop, give-up or handle dropped).
    Stopped,
}

/// How the child died after `stop()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExitStatusSummary {
    /// Exit code, if it exited normally.
    pub code: Option<i32>,
    /// Terminating signal, if any.
    pub signal: Option<i32>,
    /// SIGKILL was needed.
    pub killed: bool,
}

// Revision R2: commands carry a oneshot ack so `write_stdin`/`request_restart` report failures (internal type).
/// Commands the public API sends to the supervisor task.
#[derive(Debug)]
pub(crate) enum SupervisorCommand {
    WriteStdin(String, oneshot::Sender<Result<()>>),
    RequestRestart(String, oneshot::Sender<Result<()>>),
    Stop(oneshot::Sender<Result<ExitStatusSummary>>),
}

/// Readiness as published to `wait_ready` callers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ReadyStatus {
    Pending,
    Ready(u32),
    GaveUp(String),
    Stopped,
}

type SharedState = Arc<parking_lot::Mutex<(SupervisorState, Option<u32>)>>;

/// Handle to one supervised sidecar. Dropping it kills the child (and its process group).
pub struct Supervisor<P: SidecarProtocol> {
    task: tokio::task::JoinHandle<()>,
    cmd: mpsc::Sender<SupervisorCommand>,
    state: SharedState,
    ready: watch::Receiver<ReadyStatus>,
    name: &'static str,
    stdin_mode: StdinMode,
    wait_ready_budget: Duration,
    stop_budget: Duration,
    _protocol: PhantomData<fn() -> P>,
}

/// Where the binary comes from.
enum Target {
    Resolve(SidecarPaths),
    Program(Utf8PathBuf),
}

impl<P: SidecarProtocol> Supervisor<P> {
    /// Resolves `P::NAME` through `paths`; a missing binary is `GaveUp` immediately with the path in the message.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn spawn(
        paths: SidecarPaths,
        protocol: P,
    ) -> (Self, mpsc::Receiver<SupervisorEvent<P::Event>>) {
        Self::start(Target::Resolve(paths), protocol)
    }

    /// Like [`Supervisor::spawn`] for an already resolved binary path (tools and tests). A path that cannot be
    /// executed is `GaveUp` immediately.
    pub fn spawn_at(
        program: Utf8PathBuf,
        protocol: P,
    ) -> (Self, mpsc::Receiver<SupervisorEvent<P::Event>>) {
        Self::start(Target::Program(program), protocol)
    }

    fn start(target: Target, protocol: P) -> (Self, mpsc::Receiver<SupervisorEvent<P::Event>>) {
        let name = protocol.name();
        let policy = protocol.restart();
        let stop = protocol.stop();
        let ready_timeout = protocol.ready_timeout();
        let backoff_total: Duration = (0..policy.max_restarts as usize)
            .map(|n| policy.backoff_for(n))
            .fold(Duration::ZERO, Duration::saturating_add);
        let wait_ready_budget = ready_timeout
            .saturating_add(stop.budget())
            .saturating_mul(policy.max_restarts.saturating_add(1))
            .saturating_add(backoff_total)
            .saturating_add(Duration::from_secs(1));

        let (ev_tx, ev_rx) = mpsc::channel(SUPERVISOR_CHANNEL_CAPACITY);
        let (cmd_tx, cmd_rx) = mpsc::channel(32);
        let (ready_tx, ready_rx) = watch::channel(ReadyStatus::Pending);
        let state: SharedState =
            Arc::new(parking_lot::Mutex::new((SupervisorState::Starting, None)));
        let stdin_mode = protocol.stdin();
        let stop_budget = stop.budget();

        let runner = Runner {
            name,
            stdin_mode,
            stdout_mode: protocol.stdout(),
            stop,
            policy,
            ready_timeout,
            protocol,
            events: ev_tx,
            cmds: cmd_rx,
            shared: state.clone(),
            ready_tx,
            restarts: VecDeque::new(),
            dropped_stdout: 0,
            last_exit: None,
        };
        let task = tokio::spawn(runner.run(target));
        (
            Self {
                task,
                cmd: cmd_tx,
                state,
                ready: ready_rx,
                name,
                stdin_mode,
                wait_ready_budget,
                stop_budget,
                _protocol: PhantomData,
            },
            ev_rx,
        )
    }

    /// Resolves on `Ready` with the pid, errs on `GaveUp`/timeout.
    ///
    /// Restarts before readiness are waited out; the overall wait is bounded by the protocol's ready timeout and
    /// restart budget.
    pub async fn wait_ready(&self) -> Result<u32> {
        let mut rx = self.ready.clone();
        let name = self.name;
        let wait = async move {
            loop {
                let status = rx.borrow_and_update().clone();
                match status {
                    ReadyStatus::Ready(pid) => return Ok(pid),
                    ReadyStatus::GaveUp(reason) => return Err(Error::GaveUp { name, reason }),
                    ReadyStatus::Stopped => return Err(Error::NotRunning { name }),
                    ReadyStatus::Pending => {}
                }
                if rx.changed().await.is_err() {
                    return Err(Error::NotRunning { name });
                }
            }
        };
        match tokio::time::timeout(self.wait_ready_budget, wait).await {
            Ok(r) => r,
            Err(_) => Err(Error::NotReady {
                name,
                reason: format!("not ready after {:?}", self.wait_ready_budget),
            }),
        }
    }

    /// Appends "\n"; Err if `StdinMode::Null` or child gone.
    pub async fn write_stdin(&self, line: &str) -> Result<()> {
        if self.stdin_mode == StdinMode::Null {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("sidecar {} has no stdin pipe", self.name),
            )));
        }
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(SupervisorCommand::WriteStdin(line.to_owned(), tx))
            .await
            .map_err(|_| Error::NotRunning { name: self.name })?;
        rx.await
            .map_err(|_| Error::NotRunning { name: self.name })?
    }

    /// Counts against the budget.
    pub async fn request_restart(&self, reason: &str) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(SupervisorCommand::RequestRestart(reason.to_owned(), tx))
            .await
            .map_err(|_| Error::NotRunning { name: self.name })?;
        rx.await
            .map_err(|_| Error::NotRunning { name: self.name })?
    }

    /// Applies `StopStrategy`, waits at most `2 * grace + 1 s`, returns how it died.
    ///
    /// Stopping a supervisor that already gave up returns the last exit status (or a default summary).
    pub async fn stop(self) -> Result<ExitStatusSummary> {
        let (tx, rx) = oneshot::channel();
        if self.cmd.send(SupervisorCommand::Stop(tx)).await.is_err() {
            // The task is gone; nothing is running.
            return Ok(ExitStatusSummary::default());
        }
        // The task enforces the budget itself; the outer timeout only guards against a wedged task.
        let outer = self.stop_budget.saturating_add(Duration::from_secs(2));
        match tokio::time::timeout(outer, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Ok(ExitStatusSummary::default()),
            Err(_) => {
                tracing::error!(
                    sidecar = self.name,
                    "supervisor task did not finish stop in time; aborting it"
                );
                self.task.abort();
                Err(Error::NotRunning { name: self.name })
            }
        }
    }

    /// The current child's pid, if one is running.
    pub fn pid(&self) -> Option<u32> {
        self.state.lock().1
    }

    /// Coarse state.
    pub fn state(&self) -> SupervisorState {
        self.state.lock().0
    }
}

/// Output of the pipe reader tasks of one child. A fresh channel per child guarantees that lines from a previous
/// generation can never be delivered after a restart (BACKEND-SPEC 7.3 arrow 10).
#[derive(Debug)]
enum ChildIo {
    Stderr(String),
    StdoutLine(String),
    StdoutBytes(Bytes),
}

/// How the supervision of one child ended.
enum Outcome {
    /// `stop()` completed; the reply was sent.
    Stopped,
    /// The handle was dropped; the child was killed.
    Abandoned,
    /// Fatal readiness with `restart_on_fatal_ready == false`.
    GiveUp(String),
    /// Restart (subject to the budget).
    Restart(RestartReason),
}

/// Kills the child's process group if the supervision future is dropped mid-flight (task abort, runtime
/// shutdown). `kill_on_drop` alone only kills the leader.
struct GroupGuard {
    pid: Option<u32>,
}

impl GroupGuard {
    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take()
            && let Err(e) = signals::kill_group(pid)
        {
            tracing::trace!(pid, error = %e, "group kill on drop");
        }
    }
}

/// Aborts the pipe reader tasks when supervision of a child ends.
struct AbortOnDrop(Vec<tokio::task::JoinHandle<()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        for h in &self.0 {
            h.abort();
        }
    }
}

struct Runner<P: SidecarProtocol> {
    name: &'static str,
    stdin_mode: StdinMode,
    stdout_mode: StdoutMode,
    stop: StopStrategy,
    policy: RestartPolicy,
    ready_timeout: Duration,
    protocol: P,
    events: mpsc::Sender<SupervisorEvent<P::Event>>,
    cmds: mpsc::Receiver<SupervisorCommand>,
    shared: SharedState,
    ready_tx: watch::Sender<ReadyStatus>,
    restarts: VecDeque<Instant>,
    dropped_stdout: u64,
    last_exit: Option<ExitStatusSummary>,
}

impl<P: SidecarProtocol> Runner<P> {
    async fn run(mut self, target: Target) {
        let program = match target {
            Target::Program(p) => p,
            Target::Resolve(paths) => match paths.resolve(self.name) {
                Ok(p) => p,
                Err(e) => {
                    let reason = format!("sidecar {} not found in {}: {e}", self.name, paths.dir);
                    self.give_up(reason).await;
                    return;
                }
            },
        };

        let mut attempt: u32 = 0;
        loop {
            self.set_state(SupervisorState::Starting, None);
            let mut child = match self.spawn_child(&program) {
                Ok(c) => c,
                Err(e) => {
                    // ENOENT / EACCES never heal: no restart (BACKEND-SPEC 4.7).
                    let reason = format!("spawn of {program} failed: {e}");
                    self.give_up(reason).await;
                    return;
                }
            };
            let pid = child.id().unwrap_or(0);
            self.set_state(SupervisorState::Starting, Some(pid));
            tracing::info!(sidecar = self.name, pid, attempt, path = %program, "sidecar spawned");
            // Listed until this child is reaped, so an app exit or the next launch can kill it if we cannot.
            let record = registry::register(pid, self.name, &program);
            self.emit(SupervisorEvent::Spawned { pid, attempt }).await;

            let outcome = self.supervise(&mut child, pid).await;
            drop(record);
            let reason = match outcome {
                Outcome::Stopped | Outcome::Abandoned => return,
                Outcome::GiveUp(reason) => {
                    self.give_up(reason).await;
                    return;
                }
                Outcome::Restart(reason) => reason,
            };

            // Sliding-window budget (BACKEND-SPEC 1.2.1 rule 4).
            let now = Instant::now();
            while let Some(&t) = self.restarts.front() {
                if now.duration_since(t) > self.policy.window {
                    self.restarts.pop_front();
                } else {
                    break;
                }
            }
            let used = self.restarts.len();
            if used as u64 >= u64::from(self.policy.max_restarts) {
                let reason = format!(
                    "restart budget exhausted ({used} restarts within {:?}); last reason: {reason:?}",
                    self.policy.window
                );
                self.give_up(reason).await;
                return;
            }
            let delay = self.policy.backoff_for(used);
            self.restarts.push_back(now);
            attempt = attempt.saturating_add(1);
            self.set_state(SupervisorState::Restarting, None);
            self.ready_tx.send_replace(ReadyStatus::Pending);
            tracing::warn!(
                sidecar = self.name,
                attempt,
                ?reason,
                delay_ms = delay.as_millis() as u64,
                "restarting sidecar"
            );
            self.emit(SupervisorEvent::Restarting {
                attempt,
                reason,
                delay,
            })
            .await;
            if !self.wait_backoff(delay).await {
                return;
            }
        }
    }

    fn spawn_child(&self, program: &Utf8PathBuf) -> std::io::Result<tokio::process::Child> {
        let mut cmd = tokio::process::Command::new(program.as_std_path());
        cmd.args(self.protocol.argv());
        // Environment is inherited minus DYLD_* (BACKEND-SPEC 6.2); protocols re-add what they need.
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("DYLD_") {
                cmd.env_remove(key);
            }
        }
        cmd.envs(self.protocol.env());
        if let Some(dir) = program.parent()
            && !dir.as_str().is_empty()
        {
            cmd.current_dir(dir);
        }
        cmd.stdin(match self.stdin_mode {
            StdinMode::Null => Stdio::null(),
            StdinMode::Piped => Stdio::piped(),
        });
        cmd.stdout(match self.stdout_mode {
            StdoutMode::Null => Stdio::null(),
            StdoutMode::Lines | StdoutMode::Bytes { .. } => Stdio::piped(),
        });
        cmd.stderr(Stdio::piped());
        cmd.kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        cmd.spawn()
    }

    /// Supervises one child until it exits, is stopped or must be restarted.
    async fn supervise(&mut self, child: &mut tokio::process::Child, pid: u32) -> Outcome {
        let mut guard = GroupGuard { pid: Some(pid) };
        let (io_tx, mut io_rx) = mpsc::channel::<ChildIo>(SUPERVISOR_IO_CHANNEL_CAPACITY);
        let mut readers = Vec::new();
        if let Some(err) = child.stderr.take() {
            readers.push(tokio::spawn(read_lines(
                err,
                STDERR_MAX_LINE_BYTES,
                io_tx.clone(),
                ChildIo::Stderr,
            )));
        }
        if let Some(out) = child.stdout.take() {
            match self.stdout_mode {
                StdoutMode::Lines => readers.push(tokio::spawn(read_lines(
                    out,
                    STDOUT_MAX_LINE_BYTES,
                    io_tx.clone(),
                    ChildIo::StdoutLine,
                ))),
                StdoutMode::Bytes { read_buf } => {
                    readers.push(tokio::spawn(read_bytes(out, read_buf, io_tx.clone())))
                }
                StdoutMode::Null => {}
            }
        }
        drop(io_tx);
        let _readers = AbortOnDrop(readers);
        let mut stdin = child.stdin.take();

        let mut ready = false;
        let mut io_open = true;
        let ready_deadline = tokio::time::sleep(self.ready_timeout);
        tokio::pin!(ready_deadline);

        loop {
            tokio::select! {
                biased;
                cmd = self.cmds.recv() => match cmd {
                    None => {
                        tracing::debug!(sidecar = self.name, pid, "supervisor handle dropped; killing child");
                        drop(stdin.take());
                        self.kill_now(child, pid).await;
                        guard.disarm();
                        self.set_state(SupervisorState::Stopped, None);
                        self.ready_tx.send_replace(ReadyStatus::Stopped);
                        return Outcome::Abandoned;
                    }
                    Some(SupervisorCommand::Stop(reply)) => {
                        self.set_state(SupervisorState::Stopping, Some(pid));
                        let summary = self.end_child(child, pid, &mut stdin, &mut io_rx).await;
                        guard.disarm();
                        self.set_state(SupervisorState::Stopped, None);
                        self.ready_tx.send_replace(ReadyStatus::Stopped);
                        tracing::info!(sidecar = self.name, pid, ?summary, "sidecar stopped");
                        let _ = reply.send(Ok(summary));
                        return Outcome::Stopped;
                    }
                    Some(SupervisorCommand::WriteStdin(line, reply)) => {
                        let res = write_line(&mut stdin, &line, self.name).await;
                        let _ = reply.send(res);
                    }
                    Some(SupervisorCommand::RequestRestart(reason, reply)) => {
                        let _ = reply.send(Ok(()));
                        tracing::info!(sidecar = self.name, pid, %reason, "restart requested");
                        self.end_child(child, pid, &mut stdin, &mut io_rx).await;
                        guard.disarm();
                        return Outcome::Restart(RestartReason::Requested(reason));
                    }
                },
                io = io_rx.recv(), if io_open => match io {
                    None => io_open = false,
                    Some(io) => {
                        if let Some(fatal) = self.handle_io(io, pid, &mut ready).await {
                            tracing::warn!(sidecar = self.name, pid, %fatal, "fatal readiness event");
                            self.end_child(child, pid, &mut stdin, &mut io_rx).await;
                            guard.disarm();
                            return if self.policy.restart_on_fatal_ready {
                                Outcome::Restart(RestartReason::Requested(format!("fatal_ready: {fatal}")))
                            } else {
                                Outcome::GiveUp(format!("sidecar {} reported a fatal error: {fatal}", self.name))
                            };
                        }
                    }
                },
                status = child.wait() => {
                    drop(stdin.take());
                    // Deliver what the child wrote before it died, bounded in case a grandchild holds the pipes.
                    let fatal = self.drain(&mut io_rx, pid, &mut ready).await;
                    signals::kill_group(pid).ok();
                    guard.disarm();
                    let (code, signal) = match &status {
                        Ok(s) => (s.code(), signals::exit_signal(s)),
                        Err(e) => {
                            tracing::warn!(sidecar = self.name, pid, error = %e, "wait failed");
                            (None, None)
                        }
                    };
                    self.last_exit = Some(ExitStatusSummary { code, signal, killed: false });
                    self.set_state(SupervisorState::Starting, None);
                    tracing::warn!(sidecar = self.name, pid, ?code, ?signal, "sidecar exited unexpectedly");
                    self.emit(SupervisorEvent::Exited { pid, code, signal, during_stop: false }).await;
                    return match fatal {
                        // Same verdict as when the fatal line is read before the exit is noticed.
                        Some(fatal) if !self.policy.restart_on_fatal_ready => {
                            tracing::warn!(sidecar = self.name, pid, %fatal, "fatal readiness event");
                            Outcome::GiveUp(format!("sidecar {} reported a fatal error: {fatal}", self.name))
                        }
                        Some(fatal) => Outcome::Restart(RestartReason::Requested(format!("fatal_ready: {fatal}"))),
                        None => Outcome::Restart(RestartReason::Exited),
                    };
                }
                _ = &mut ready_deadline, if !ready => {
                    tracing::warn!(
                        sidecar = self.name,
                        pid,
                        timeout_ms = self.ready_timeout.as_millis() as u64,
                        "sidecar not ready in time"
                    );
                    self.end_child(child, pid, &mut stdin, &mut io_rx).await;
                    guard.disarm();
                    return Outcome::Restart(RestartReason::ReadyTimeout);
                }
            }
        }
    }

    /// Handles one line/chunk. Returns `Some(msg)` for a Fatal readiness event before Ready.
    async fn handle_io(&mut self, io: ChildIo, pid: u32, ready: &mut bool) -> Option<String> {
        let ev = match io {
            ChildIo::Stderr(line) => match self.protocol.parse_stderr(&line) {
                Some(ev) => ev,
                None => {
                    if !line.trim().is_empty() {
                        tracing::debug!(sidecar = self.name, pid, line = %line, "sidecar stderr");
                    }
                    return None;
                }
            },
            ChildIo::StdoutLine(line) => match self.protocol.parse_stdout(&line) {
                Some(ev) => ev,
                None => {
                    if !line.trim().is_empty() {
                        tracing::trace!(sidecar = self.name, pid, line = %line, "ignored stdout line");
                    }
                    return None;
                }
            },
            ChildIo::StdoutBytes(b) => {
                match self.events.try_send(SupervisorEvent::Stdout(b)) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        self.dropped_stdout += 1;
                        if self.dropped_stdout % 100 == 1 {
                            tracing::warn!(
                                sidecar = self.name,
                                pid,
                                dropped = self.dropped_stdout,
                                "consumer lagging; dropping stdout chunks"
                            );
                        }
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {}
                }
                return None;
            }
        };

        if *ready {
            self.emit(SupervisorEvent::Event(ev)).await;
            return None;
        }
        match self.protocol.readiness(&ev) {
            Readiness::Ready => {
                *ready = true;
                self.set_state(SupervisorState::Ready, Some(pid));
                self.ready_tx.send_replace(ReadyStatus::Ready(pid));
                tracing::info!(sidecar = self.name, pid, "sidecar ready");
                self.emit(SupervisorEvent::Ready { pid }).await;
                self.emit(SupervisorEvent::Event(ev)).await;
                None
            }
            Readiness::Fatal(msg) => {
                self.emit(SupervisorEvent::Event(ev)).await;
                Some(msg)
            }
            Readiness::Neutral => {
                self.emit(SupervisorEvent::Event(ev)).await;
                None
            }
        }
    }

    /// Forwards whatever is still buffered in the pipes, for at most `SUPERVISOR_DRAIN_MS`.
    /// Returns the first fatal readiness event found there: a child that reports a fatal error and exits at once
    /// can be seen as gone before its last line is read, and the error must still decide what happens next.
    async fn drain(
        &mut self,
        io_rx: &mut mpsc::Receiver<ChildIo>,
        pid: u32,
        ready: &mut bool,
    ) -> Option<String> {
        let deadline = Instant::now() + Duration::from_millis(SUPERVISOR_DRAIN_MS);
        let mut fatal = None;
        while let Ok(Some(io)) = tokio::time::timeout_at(deadline, io_rx.recv()).await {
            let verdict = self.handle_io(io, pid, ready).await;
            fatal = fatal.or(verdict);
        }
        fatal
    }

    /// Ends the current child with the stop strategy (bounded), emits `Exited{during_stop: true}`.
    async fn end_child(
        &mut self,
        child: &mut tokio::process::Child,
        pid: u32,
        stdin: &mut Option<tokio::process::ChildStdin>,
        io_rx: &mut mpsc::Receiver<ChildIo>,
    ) -> ExitStatusSummary {
        // Closing stdin is the first step of CloseStdin; for SigTerm it is harmless.
        drop(stdin.take());
        let budget = self.stop.budget();
        let summary = match tokio::time::timeout(budget, signals::graceful_stop(child, &self.stop))
            .await
        {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                tracing::warn!(sidecar = self.name, pid, error = %e, "graceful stop failed; killing");
                self.kill_now(child, pid).await
            }
            Err(_) => {
                tracing::warn!(sidecar = self.name, pid, "stop budget exceeded; killing");
                self.kill_now(child, pid).await
            }
        };
        let mut ready = true;
        self.drain(io_rx, pid, &mut ready).await;
        self.last_exit = Some(summary);
        self.emit(SupervisorEvent::Exited {
            pid,
            code: summary.code,
            signal: summary.signal,
            during_stop: true,
        })
        .await;
        summary
    }

    /// SIGKILL to the group and the child; reaps it.
    async fn kill_now(&mut self, child: &mut tokio::process::Child, pid: u32) -> ExitStatusSummary {
        signals::kill_group(pid).ok();
        if let Err(e) = child.start_kill() {
            tracing::debug!(sidecar = self.name, pid, error = %e, "start_kill failed");
        }
        match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
            Ok(Ok(s)) => ExitStatusSummary {
                code: s.code(),
                signal: signals::exit_signal(&s),
                killed: true,
            },
            Ok(Err(e)) => {
                tracing::warn!(sidecar = self.name, pid, error = %e, "wait after kill failed");
                ExitStatusSummary {
                    killed: true,
                    ..Default::default()
                }
            }
            Err(_) => {
                tracing::error!(sidecar = self.name, pid, "child did not die after SIGKILL");
                ExitStatusSummary {
                    killed: true,
                    ..Default::default()
                }
            }
        }
    }

    /// Waits out a restart backoff while answering commands. Returns false when the supervisor must end.
    async fn wait_backoff(&mut self, delay: Duration) -> bool {
        let sleep = tokio::time::sleep(delay);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => return true,
                cmd = self.cmds.recv() => match cmd {
                    None => {
                        self.set_state(SupervisorState::Stopped, None);
                        self.ready_tx.send_replace(ReadyStatus::Stopped);
                        return false;
                    }
                    Some(SupervisorCommand::Stop(reply)) => {
                        self.set_state(SupervisorState::Stopped, None);
                        self.ready_tx.send_replace(ReadyStatus::Stopped);
                        let _ = reply.send(Ok(self.last_exit.unwrap_or_default()));
                        return false;
                    }
                    Some(SupervisorCommand::WriteStdin(_, reply)) => {
                        let _ = reply.send(Err(Error::NotRunning { name: self.name }));
                    }
                    Some(SupervisorCommand::RequestRestart(_, reply)) => {
                        // Already restarting.
                        let _ = reply.send(Ok(()));
                    }
                },
            }
        }
    }

    /// Publishes `GaveUp`, then keeps answering commands until the handle stops or drops the supervisor.
    async fn give_up(&mut self, reason: String) {
        tracing::error!(sidecar = self.name, %reason, "sidecar supervisor gave up");
        self.set_state(SupervisorState::Stopped, None);
        self.ready_tx
            .send_replace(ReadyStatus::GaveUp(reason.clone()));
        self.emit(SupervisorEvent::GaveUp { reason }).await;
        while let Some(cmd) = self.cmds.recv().await {
            match cmd {
                SupervisorCommand::Stop(reply) => {
                    let _ = reply.send(Ok(self.last_exit.unwrap_or_default()));
                    return;
                }
                SupervisorCommand::WriteStdin(_, reply)
                | SupervisorCommand::RequestRestart(_, reply) => {
                    let _ = reply.send(Err(Error::NotRunning { name: self.name }));
                }
            }
        }
    }

    async fn emit(&mut self, ev: SupervisorEvent<P::Event>) {
        // A dropped receiver is not an error: the owner may only care about the handle.
        let _ = self.events.send(ev).await;
    }

    fn set_state(&self, state: SupervisorState, pid: Option<u32>) {
        *self.shared.lock() = (state, pid);
    }
}

async fn write_line(
    stdin: &mut Option<tokio::process::ChildStdin>,
    line: &str,
    name: &'static str,
) -> Result<()> {
    let Some(pipe) = stdin.as_mut() else {
        return Err(Error::NotRunning { name });
    };
    let mut buf = Vec::with_capacity(line.len() + 1);
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    let res = async {
        pipe.write_all(&buf).await?;
        pipe.flush().await
    }
    .await;
    match res {
        Ok(()) => Ok(()),
        Err(e) => {
            tracing::warn!(sidecar = name, error = %e, "stdin write failed; closing pipe");
            *stdin = None;
            Err(Error::NotRunning { name })
        }
    }
}

async fn read_lines<R: AsyncRead + Unpin>(
    mut pipe: R,
    max_line: usize,
    tx: mpsc::Sender<ChildIo>,
    wrap: fn(String) -> ChildIo,
) {
    let mut splitter = LineSplitter::new(max_line);
    let mut buf = vec![0u8; 8 * 1024];
    loop {
        let n = match pipe.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                tracing::debug!(error = %e, "sidecar pipe read failed");
                break;
            }
        };
        for line in splitter.push(&buf[..n]) {
            if tx.send(wrap(line)).await.is_err() {
                return;
            }
        }
    }
    if let Some(tail) = splitter.finish() {
        let _ = tx.send(wrap(tail)).await;
    }
}

async fn read_bytes<R: AsyncRead + Unpin>(mut pipe: R, read_buf: usize, tx: mpsc::Sender<ChildIo>) {
    let mut buf = vec![0u8; read_buf.max(1)];
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if tx
                    .send(ChildIo::StdoutBytes(Bytes::copy_from_slice(&buf[..n])))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Err(e) => {
                tracing::debug!(error = %e, "sidecar stdout read failed");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_last_value_repeats() {
        const B: &[Duration] = &[Duration::from_millis(1), Duration::from_millis(5)];
        let p = RestartPolicy {
            max_restarts: 3,
            window: Duration::MAX,
            backoff: B,
            restart_on_fatal_ready: false,
        };
        assert_eq!(p.backoff_for(0), Duration::from_millis(1));
        assert_eq!(p.backoff_for(1), Duration::from_millis(5));
        assert_eq!(p.backoff_for(7), Duration::from_millis(5));
        assert_eq!(RestartPolicy::NEVER.backoff_for(0), Duration::ZERO);
    }

    #[test]
    fn stop_budget_is_two_grace_plus_one_second() {
        let s = StopStrategy::SigTerm {
            grace: Duration::from_secs(5),
        };
        assert_eq!(s.budget(), Duration::from_secs(11));
        let c = StopStrategy::CloseStdin {
            grace: Duration::MAX,
        };
        assert_eq!(c.budget(), Duration::MAX);
    }
}
