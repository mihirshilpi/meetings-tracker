//! Mic listener sidecar client and mic ownership (BACKEND-SPEC 1.2.4).
//!
//! `macos-mic-listener` prints plain-text lines on stdout (`reference/audio-capture.md` 2.3). [`MicOwnership`] is
//! the pure consumer state ("who holds the mic, excluding us"); [`MicListenerShared`] runs the helper for the whole
//! app lifetime and broadcasts every change of [`ExternalMicState`] to the detector and the capture session.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use mt_core::paths::{SIDECAR_MIC_LISTENER, SidecarPaths};
use tokio::sync::{broadcast, mpsc};

use crate::Result;
use crate::constants::{
    LONG_LIVED_BACKOFF, MIC_LISTENER_MAX_RESTARTS, MIC_LISTENER_RESTART_WINDOW_MS,
    SHARED_BROADCAST_CAPACITY,
};
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};

/// `macos-mic-listener` protocol (no argv, stdout lines, stderr free text).
#[derive(Clone, Copy, Debug, Default)]
pub struct MicListenerProtocol;

/// One stdout line of the mic listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicListenerLine {
    /// `CAPABILITY PID`: per-process attribution; a `MIC_START` replay follows.
    CapabilityPid,
    /// `CAPABILITY AGGREGATE`: only "some input device runs" is known.
    CapabilityAggregate,
    /// `MIC_START <pid>`.
    MicStart(u32),
    /// `MIC_STOP <pid>`.
    MicStop(u32),
    /// `MIC_ACTIVE` (aggregate mode).
    MicActive,
    /// `MIC_INACTIVE` (aggregate mode).
    MicInactive,
}

impl MicListenerLine {
    /// Parses one line; unknown or malformed lines are `None`.
    pub fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        let head = parts.next()?;
        let arg = parts.next();
        if parts.next().is_some() {
            return None;
        }
        match (head, arg) {
            ("CAPABILITY", Some("PID")) => Some(Self::CapabilityPid),
            ("CAPABILITY", Some("AGGREGATE")) => Some(Self::CapabilityAggregate),
            ("MIC_START", Some(pid)) => pid.parse().ok().map(Self::MicStart),
            ("MIC_STOP", Some(pid)) => pid.parse().ok().map(Self::MicStop),
            ("MIC_ACTIVE", None) => Some(Self::MicActive),
            ("MIC_INACTIVE", None) => Some(Self::MicInactive),
            _ => None,
        }
    }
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
    /// stderr is free text; ignored (the supervisor logs it).
    fn parse_stderr(&mut self, _line: &str) -> Option<MicListenerLine> {
        None
    }
    /// `CAPABILITY PID|AGGREGATE`, `MIC_START <pid>`, `MIC_STOP <pid>`, `MIC_ACTIVE`, `MIC_INACTIVE`; unknown ignored.
    fn parse_stdout(&mut self, line: &str) -> Option<MicListenerLine> {
        let parsed = MicListenerLine::parse(line);
        if parsed.is_none() && !line.trim().is_empty() {
            tracing::debug!(line, "unknown mic-listener line");
        }
        parsed
    }
    /// CapabilityPid | CapabilityAggregate -> Ready.
    fn readiness(&self, ev: &MicListenerLine) -> Readiness {
        match ev {
            MicListenerLine::CapabilityPid | MicListenerLine::CapabilityAggregate => {
                Readiness::Ready
            }
            _ => Readiness::Neutral,
        }
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::MIC_LISTENER_READY_TIMEOUT_MS)
    }
    /// { max_restarts: 5, window: 5 min, backoff: [1 s, 2 s, 5 s, 10 s, 30 s], restart_on_fatal_ready: true }
    fn restart(&self) -> RestartPolicy {
        RestartPolicy {
            max_restarts: MIC_LISTENER_MAX_RESTARTS,
            window: Duration::from_millis(MIC_LISTENER_RESTART_WINDOW_MS),
            backoff: &LONG_LIVED_BACKOFF,
            restart_on_fatal_ready: true,
        }
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: std::time::Duration::from_millis(crate::constants::MIC_LISTENER_STOP_GRACE_MS),
        }
    }
}

/// Attribution mode announced by the helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicMode {
    /// No capability line yet, or the helper is gone for good.
    Unknown,
    /// Per-process attribution.
    Pid,
    /// Only "an input device runs somewhere".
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

/// What detection and auto-end see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalMicState {
    /// mode == Pid
    pub reliable: bool,
    /// Some process other than ours holds the mic (aggregate mode: any input device runs).
    pub external_active: bool,
    /// External pids holding the mic, ascending (empty in aggregate mode).
    pub pids: Vec<u32>,
}

impl ExternalMicState {
    /// Nothing known (no helper, or it gave up).
    pub fn unknown() -> Self {
        Self {
            reliable: false,
            external_active: false,
            pids: Vec::new(),
        }
    }
}

impl MicOwnership {
    /// Our pid + every sidecar pid we spawn (added via `add_own_pid`).
    pub fn new(own_pids: impl IntoIterator<Item = u32>) -> Self {
        Self {
            mode: MicMode::Unknown,
            active_pids: BTreeSet::new(),
            aggregate_active: false,
            own_pids: own_pids.into_iter().collect(),
        }
    }

    /// Excludes `pid` from "external" from now on.
    pub fn add_own_pid(&mut self, pid: u32) {
        self.own_pids.insert(pid);
    }

    /// Stops excluding `pid`.
    pub fn remove_own_pid(&mut self, pid: u32) {
        self.own_pids.remove(&pid);
    }

    /// Returns Some(state) when the externally visible state changed.
    pub fn apply(&mut self, line: MicListenerLine) -> Option<ExternalMicState> {
        let before = self.state();
        match line {
            MicListenerLine::CapabilityPid => {
                // The helper replays MIC_START for every pid already capturing.
                self.mode = MicMode::Pid;
                self.active_pids.clear();
                self.aggregate_active = false;
            }
            MicListenerLine::CapabilityAggregate => {
                self.mode = MicMode::Aggregate;
                self.active_pids.clear();
            }
            MicListenerLine::MicStart(pid) => {
                if self.mode != MicMode::Pid {
                    tracing::debug!(pid, mode = ?self.mode, "MIC_START outside PID mode; switching to PID");
                    self.mode = MicMode::Pid;
                    self.aggregate_active = false;
                }
                self.active_pids.insert(pid);
            }
            MicListenerLine::MicStop(pid) => {
                self.active_pids.remove(&pid);
            }
            MicListenerLine::MicActive | MicListenerLine::MicInactive => {
                if self.mode == MicMode::Unknown {
                    self.mode = MicMode::Aggregate;
                }
                self.aggregate_active = line == MicListenerLine::MicActive;
            }
        }
        self.changed_from(before)
    }

    /// The helper is gone for good (restart budget exhausted): `reliable=false` for the rest of the launch.
    pub fn mark_unavailable(&mut self) -> Option<ExternalMicState> {
        let before = self.state();
        self.mode = MicMode::Unknown;
        self.active_pids.clear();
        self.aggregate_active = false;
        self.changed_from(before)
    }

    /// Current externally visible state.
    pub fn state(&self) -> ExternalMicState {
        match self.mode {
            MicMode::Pid => {
                let pids: Vec<u32> = self
                    .active_pids
                    .iter()
                    .copied()
                    .filter(|p| !self.own_pids.contains(p))
                    .collect();
                ExternalMicState {
                    reliable: true,
                    external_active: !pids.is_empty(),
                    pids,
                }
            }
            MicMode::Aggregate => ExternalMicState {
                reliable: false,
                external_active: self.aggregate_active,
                pids: Vec::new(),
            },
            MicMode::Unknown => ExternalMicState::unknown(),
        }
    }

    /// Current attribution mode.
    pub fn mode(&self) -> MicMode {
        self.mode
    }

    fn changed_from(&self, before: ExternalMicState) -> Option<ExternalMicState> {
        let after = self.state();
        (after != before).then_some(after)
    }
}

/// App-lifetime mic listener: one supervisor, a broadcast of its lines, and the shared `MicOwnership`
/// (BACKEND-SPEC 1.2.11: both the detector and the session subscribe).
pub struct MicListenerShared {
    supervisor: tokio::sync::Mutex<Option<Supervisor<MicListenerProtocol>>>,
    ownership: parking_lot::Mutex<MicOwnership>,
    tx: broadcast::Sender<ExternalMicState>,
}

impl MicListenerShared {
    /// Spawns the helper (within a Tokio runtime) and the task that folds its lines into [`MicOwnership`].
    pub fn start(paths: SidecarPaths, own_pids: impl IntoIterator<Item = u32>) -> Arc<Self> {
        let (sup, rx) = Supervisor::spawn(paths, MicListenerProtocol);
        Self::with_supervisor(sup, rx, own_pids)
    }

    fn with_supervisor(
        sup: Supervisor<MicListenerProtocol>,
        rx: mpsc::Receiver<SupervisorEvent<MicListenerLine>>,
        own_pids: impl IntoIterator<Item = u32>,
    ) -> Arc<Self> {
        let (tx, _) = broadcast::channel(SHARED_BROADCAST_CAPACITY);
        let this = Arc::new(Self {
            supervisor: tokio::sync::Mutex::new(Some(sup)),
            ownership: parking_lot::Mutex::new(MicOwnership::new(own_pids)),
            tx,
        });
        tokio::spawn(pump(Arc::downgrade(&this), rx));
        this
    }

    /// Receives every change of the external mic state.
    pub fn subscribe(&self) -> broadcast::Receiver<ExternalMicState> {
        self.tx.subscribe()
    }

    /// The state now (for late subscribers and `begin_session`).
    pub fn current(&self) -> ExternalMicState {
        self.ownership.lock().state()
    }

    /// Excludes one of our own pids (a sidecar that opens the mic).
    pub fn add_own_pid(&self, pid: u32) {
        let changed = {
            let mut o = self.ownership.lock();
            let before = o.state();
            o.add_own_pid(pid);
            o.changed_from(before)
        };
        self.publish(changed);
    }

    /// Stops excluding `pid`.
    pub fn remove_own_pid(&self, pid: u32) {
        let changed = {
            let mut o = self.ownership.lock();
            let before = o.state();
            o.remove_own_pid(pid);
            o.changed_from(before)
        };
        self.publish(changed);
    }

    /// Stops the helper; the state becomes unknown.
    pub async fn stop(&self) -> Result<()> {
        let sup = self.supervisor.lock().await.take();
        let res = match sup {
            Some(s) => s.stop().await.map(|_| ()),
            None => Ok(()),
        };
        let changed = self.ownership.lock().mark_unavailable();
        self.publish(changed);
        res
    }

    fn apply(&self, line: MicListenerLine) {
        let changed = self.ownership.lock().apply(line);
        self.publish(changed);
    }

    fn mark_unavailable(&self) {
        let changed = self.ownership.lock().mark_unavailable();
        self.publish(changed);
    }

    fn publish(&self, changed: Option<ExternalMicState>) {
        if let Some(state) = changed {
            tracing::debug!(?state, "external mic state changed");
            // No subscribers is fine.
            let _ = self.tx.send(state);
        }
    }
}

async fn pump(
    shared: Weak<MicListenerShared>,
    mut rx: mpsc::Receiver<SupervisorEvent<MicListenerLine>>,
) {
    while let Some(ev) = rx.recv().await {
        let Some(this) = shared.upgrade() else {
            return;
        };
        match ev {
            SupervisorEvent::Event(line) => this.apply(line),
            SupervisorEvent::GaveUp { reason } => {
                tracing::warn!(%reason, "mic listener unavailable for this launch; auto-end falls back to silence");
                this.mark_unavailable();
            }
            SupervisorEvent::Restarting {
                attempt, reason, ..
            } => {
                tracing::info!(attempt, ?reason, "mic listener restarting");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_accepts_the_five_kinds() {
        use MicListenerLine::*;
        assert_eq!(
            MicListenerLine::parse("CAPABILITY PID"),
            Some(CapabilityPid)
        );
        assert_eq!(
            MicListenerLine::parse("CAPABILITY AGGREGATE"),
            Some(CapabilityAggregate)
        );
        assert_eq!(
            MicListenerLine::parse("MIC_START 4830"),
            Some(MicStart(4830))
        );
        assert_eq!(
            MicListenerLine::parse("MIC_STOP 4830\r"),
            Some(MicStop(4830))
        );
        assert_eq!(MicListenerLine::parse(" MIC_ACTIVE "), Some(MicActive));
        assert_eq!(MicListenerLine::parse("MIC_INACTIVE"), Some(MicInactive));
    }

    #[test]
    fn parser_rejects_garbage() {
        for l in [
            "",
            "MIC_START",
            "MIC_START abc",
            "MIC_START -1",
            "MIC_START 1 2",
            "CAPABILITY",
            "CAPABILITY FOO",
            "MIC_ACTIVE now",
            "hello",
        ] {
            assert_eq!(MicListenerLine::parse(l), None, "{l:?}");
        }
    }

    #[test]
    fn readiness_on_capability_only() {
        let p = MicListenerProtocol;
        assert_eq!(
            p.readiness(&MicListenerLine::CapabilityPid),
            Readiness::Ready
        );
        assert_eq!(
            p.readiness(&MicListenerLine::CapabilityAggregate),
            Readiness::Ready
        );
        assert_eq!(
            p.readiness(&MicListenerLine::MicStart(1)),
            Readiness::Neutral
        );
        let r = p.restart();
        assert_eq!(r.max_restarts, 5);
        assert!(r.restart_on_fatal_ready);
    }

    #[test]
    fn pid_mode_excludes_own_pids() {
        let mut o = MicOwnership::new([100]);
        assert_eq!(o.state(), ExternalMicState::unknown());
        let s = o
            .apply(MicListenerLine::CapabilityPid)
            .expect("reliable now");
        assert!(s.reliable && !s.external_active);
        // Our own capture never counts.
        assert_eq!(o.apply(MicListenerLine::MicStart(100)), None);
        let s = o.apply(MicListenerLine::MicStart(4830)).expect("teams");
        assert_eq!(s.pids, vec![4830]);
        assert!(s.external_active);
        assert_eq!(o.apply(MicListenerLine::MicStart(4830)), None, "idempotent");
        let s = o.apply(MicListenerLine::MicStop(4830)).expect("released");
        assert!(!s.external_active);
        assert_eq!(o.apply(MicListenerLine::MicStop(100)), None);
    }

    #[test]
    fn add_and_remove_own_pid() {
        let mut o = MicOwnership::new([]);
        o.apply(MicListenerLine::CapabilityPid);
        o.apply(MicListenerLine::MicStart(7));
        assert!(o.state().external_active);
        o.add_own_pid(7);
        assert!(!o.state().external_active);
        o.remove_own_pid(7);
        assert_eq!(o.state().pids, vec![7]);
    }

    #[test]
    fn aggregate_mode_is_unreliable() {
        let mut o = MicOwnership::new([1]);
        // Unknown → Aggregate is not externally visible (both unreliable and inactive).
        assert_eq!(o.apply(MicListenerLine::CapabilityAggregate), None);
        assert_eq!(o.mode(), MicMode::Aggregate);
        let s = o.apply(MicListenerLine::MicActive).expect("active");
        assert!(s.external_active && !s.reliable && s.pids.is_empty());
        let s = o.apply(MicListenerLine::MicInactive).expect("inactive");
        assert!(!s.external_active);
    }

    #[test]
    fn mode_flips_both_ways() {
        let mut o = MicOwnership::new([]);
        o.apply(MicListenerLine::CapabilityAggregate);
        o.apply(MicListenerLine::MicActive);
        // Back to PID mode: the replay follows.
        let s = o.apply(MicListenerLine::CapabilityPid).expect("pid mode");
        assert!(s.reliable && !s.external_active);
        o.apply(MicListenerLine::MicStart(55));
        assert_eq!(o.mode(), MicMode::Pid);
        o.apply(MicListenerLine::CapabilityAggregate);
        assert_eq!(o.state().pids, Vec::<u32>::new());
    }

    #[test]
    fn unavailable_is_unreliable_forever() {
        let mut o = MicOwnership::new([]);
        o.apply(MicListenerLine::CapabilityPid);
        o.apply(MicListenerLine::MicStart(9));
        let s = o.mark_unavailable().expect("changed");
        assert_eq!(s, ExternalMicState::unknown());
        assert_eq!(o.mark_unavailable(), None);
    }

    #[tokio::test]
    async fn shared_reliable_flips_after_supervisor_gives_up() {
        // Drive the pump with synthetic supervisor events: no helper process needed.
        let (ev_tx, ev_rx) = mpsc::channel(16);
        let (tx, _) = broadcast::channel(16);
        let shared = Arc::new(MicListenerShared {
            supervisor: tokio::sync::Mutex::new(None),
            ownership: parking_lot::Mutex::new(MicOwnership::new([1])),
            tx,
        });
        let mut sub = shared.subscribe();
        let task = tokio::spawn(pump(Arc::downgrade(&shared), ev_rx));
        ev_tx
            .send(SupervisorEvent::Event(MicListenerLine::CapabilityPid))
            .await
            .expect("send");
        ev_tx
            .send(SupervisorEvent::Event(MicListenerLine::MicStart(4830)))
            .await
            .expect("send");
        for attempt in 1..=5 {
            ev_tx
                .send(SupervisorEvent::Restarting {
                    attempt,
                    reason: crate::supervisor::RestartReason::Exited,
                    delay: Duration::ZERO,
                })
                .await
                .expect("send");
        }
        ev_tx
            .send(SupervisorEvent::GaveUp {
                reason: "budget".into(),
            })
            .await
            .expect("send");
        drop(ev_tx);
        task.await.expect("pump");
        let first = sub.recv().await.expect("reliable");
        assert!(first.reliable);
        let second = sub.recv().await.expect("teams");
        assert_eq!(second.pids, vec![4830]);
        let third = sub.recv().await.expect("gave up");
        assert!(!third.reliable && !third.external_active);
        assert_eq!(shared.current(), ExternalMicState::unknown());
    }
}
