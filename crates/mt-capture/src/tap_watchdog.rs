//! Tap watchdog: pure state machine, port of `meetingSystemAudioWatchdog.js` (BACKEND-SPEC 1.2.3, 4.5).

use std::collections::VecDeque;
use std::time::Instant;

pub use crate::constants::{
    AUDIBLE_RMS, TAP_BACKOFF_MS, TAP_GONE_QUIET_MS, TAP_MAX_RESTARTS, TAP_RESTART_WINDOW_MS,
    TAP_STALL_MS, TICK_GAP_MS,
};
use crate::supervisor::RestartReason;

#[derive(Debug)]
pub struct TapWatchdog {
    generation: u32,
    started: bool,
    spawned_at: Option<Instant>,
    last_chunk_at: Option<Instant>,
    last_audible_at: Option<Instant>,
    ever_audible: bool,
    restarts: VecDeque<Instant>,
    restart_in_flight: bool,
    pending_device_invalidation: bool,
    recovery_failed: bool,
    interrupted: bool,
    last_tick_at: Option<Instant>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchdogAction {
    None,
    Restart(RestartReason),
    Interrupted {
        reason: &'static str,
        recovering: bool,
    },
    Resumed,
}

impl TapWatchdog {
    pub fn new() -> Self {
        todo!()
    }

    /// The tap reported `Start`.
    pub fn record_started(&mut self, now: Instant) -> WatchdogAction {
        todo!()
    }

    /// `audible = rms >= AUDIBLE_RMS`.
    pub fn record_chunk(&mut self, now: Instant, audible: bool) {
        todo!()
    }

    pub fn report_device_invalidated(&mut self, now: Instant) -> WatchdogAction {
        todo!()
    }

    /// Fatal error from the tap (permission_denied, unsupported_os): no restart.
    pub fn report_fatal(&mut self, code: &'static str) -> WatchdogAction {
        todo!()
    }

    /// The child exited unexpectedly.
    pub fn report_exited(&mut self, now: Instant) -> WatchdogAction {
        todo!()
    }

    pub fn restart_started(&mut self) {
        todo!()
    }

    pub fn restart_finished(&mut self, now: Instant, ok: bool) -> WatchdogAction {
        todo!()
    }

    pub fn tick(&mut self, now: Instant) -> WatchdogAction {
        todo!()
    }

    pub fn generation(&self) -> u32 {
        self.generation
    }
}

impl Default for TapWatchdog {
    fn default() -> Self {
        Self::new()
    }
}
