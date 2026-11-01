//! Tap watchdog: pure state machine, port of `meetingSystemAudioWatchdog.js` (BACKEND-SPEC 1.2.3, 4.5).
//!
//! The watchdog owns no timers and no process: the owner feeds it facts (`record_*`, `report_*`) and a `tick` once
//! per second, and performs the returned [`WatchdogAction`]. It is the single authority on the restart budget of
//! the system-audio tap (`TAP_MAX_RESTARTS` within `TAP_RESTART_WINDOW_MS`, backoff `TAP_BACKOFF_MS`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub use crate::constants::{
    AUDIBLE_RMS, TAP_BACKOFF_MS, TAP_GONE_QUIET_MS, TAP_MAX_RESTARTS, TAP_READY_TIMEOUT_MS,
    TAP_RESTART_WINDOW_MS, TAP_STALL_MS, TICK_GAP_MS,
};
use crate::supervisor::RestartReason;

/// Reason label for a restart caused by missing PCM.
pub const REASON_NO_AUDIO: &str = "no_audio_delivered";
/// Reason label for a CoreAudio device change (explicit warning or 180 s of silence after audio).
pub const REASON_DEVICE_INVALIDATED: &str = "device_invalidated";
/// Reason label for an unexpected exit of the helper.
pub const REASON_EXITED: &str = "exited";
/// Reason label for a helper that never reported `start`.
pub const REASON_READY_TIMEOUT: &str = "ready_timeout";

/// Watchdog state (fields of BACKEND-SPEC 4.5).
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

/// What the owner must do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchdogAction {
    /// Nothing.
    None,
    /// Restart the helper (after [`TapWatchdog::backoff_for_last_restart`]); the restart is already counted.
    Restart(RestartReason),
    /// System audio is interrupted; `recovering: false` means the budget is exhausted or the error is fatal.
    Interrupted {
        /// Reason label.
        reason: &'static str,
        /// Whether a restart is under way.
        recovering: bool,
    },
    /// Audio is flowing again after an interruption.
    Resumed,
}

impl TapWatchdog {
    /// A fresh watchdog for one capture session.
    pub fn new() -> Self {
        Self {
            generation: 0,
            started: false,
            spawned_at: None,
            last_chunk_at: None,
            last_audible_at: None,
            ever_audible: false,
            restarts: VecDeque::new(),
            restart_in_flight: false,
            pending_device_invalidation: false,
            recovery_failed: false,
            interrupted: false,
            last_tick_at: None,
        }
    }

    /// A helper process was spawned (arms the ready timeout row).
    pub fn record_spawned(&mut self, now: Instant) {
        self.spawned_at = Some(now);
        self.started = false;
    }

    /// The tap reported `Start`.
    pub fn record_started(&mut self, now: Instant) -> WatchdogAction {
        self.started = true;
        self.spawned_at = None;
        self.restart_finished(now, true)
    }

    /// `audible = rms >= AUDIBLE_RMS`.
    pub fn record_chunk(&mut self, now: Instant, audible: bool) {
        self.last_chunk_at = Some(now);
        if audible {
            self.last_audible_at = Some(now);
            self.ever_audible = true;
        }
    }

    /// The helper warned `device_invalidated`: decisive restart trigger (queued while a restart is in flight).
    pub fn report_device_invalidated(&mut self, now: Instant) -> WatchdogAction {
        if self.recovery_failed {
            return WatchdogAction::None;
        }
        if self.restart_in_flight {
            self.pending_device_invalidation = true;
            return WatchdogAction::None;
        }
        self.request_restart(
            now,
            RestartReason::Requested(REASON_DEVICE_INVALIDATED.into()),
        )
    }

    /// Fatal error from the tap (permission_denied, unsupported_os): no restart.
    pub fn report_fatal(&mut self, code: &'static str) -> WatchdogAction {
        self.recovery_failed = true;
        self.interrupted = true;
        self.restart_in_flight = false;
        WatchdogAction::Interrupted {
            reason: code,
            recovering: false,
        }
    }

    /// The child exited unexpectedly (or the supervisor restarted it on its own). Counted against the budget; the
    /// returned `Restart(Exited)` means "a restart is under way", not "please restart".
    pub fn report_exited(&mut self, now: Instant) -> WatchdogAction {
        if self.recovery_failed {
            return WatchdogAction::None;
        }
        self.request_restart(now, RestartReason::Exited)
    }

    /// The owner began performing a restart.
    pub fn restart_started(&mut self) {
        self.restart_in_flight = true;
        self.started = false;
    }

    /// A restart settled. On success a queued `device_invalidated` is replayed, else an interruption resolves.
    pub fn restart_finished(&mut self, now: Instant, ok: bool) -> WatchdogAction {
        self.restart_in_flight = false;
        // Give the fresh helper a clean stall / quiet window.
        self.last_chunk_at = Some(now);
        if self.last_audible_at.is_some() {
            self.last_audible_at = Some(now);
        }
        if !ok || self.recovery_failed {
            return WatchdogAction::None;
        }
        if std::mem::take(&mut self.pending_device_invalidation) {
            return self.request_restart(
                now,
                RestartReason::Requested(REASON_DEVICE_INVALIDATED.into()),
            );
        }
        if std::mem::take(&mut self.interrupted) {
            return WatchdogAction::Resumed;
        }
        WatchdogAction::None
    }

    /// Evaluates the timer rows of 4.5 (stall, gone quiet, ready timeout) and the sleep-gap rebase.
    pub fn tick(&mut self, now: Instant) -> WatchdogAction {
        let gap = self
            .last_tick_at
            .map(|t| now.saturating_duration_since(t))
            .unwrap_or_default();
        self.last_tick_at = Some(now);
        if gap > Duration::from_millis(TICK_GAP_MS) {
            // Sleep or a blocked runtime: a wake must not look like a dead tap.
            if self.last_chunk_at.is_some() {
                self.last_chunk_at = Some(now);
            }
            if self.last_audible_at.is_some() {
                self.last_audible_at = Some(now);
            }
            if self.spawned_at.is_some() {
                self.spawned_at = Some(now);
            }
            return WatchdogAction::None;
        }
        if self.recovery_failed || self.restart_in_flight {
            return WatchdogAction::None;
        }
        if self.started {
            if let Some(last) = self.last_chunk_at
                && now.saturating_duration_since(last) >= Duration::from_millis(TAP_STALL_MS)
            {
                return self.request_restart(now, RestartReason::Requested(REASON_NO_AUDIO.into()));
            }
            if self.ever_audible
                && let Some(last) = self.last_audible_at
                && now.saturating_duration_since(last) >= Duration::from_millis(TAP_GONE_QUIET_MS)
            {
                // At most once per quiet period.
                self.ever_audible = false;
                return self.request_restart(
                    now,
                    RestartReason::Requested(REASON_DEVICE_INVALIDATED.into()),
                );
            }
        } else if let Some(spawned) = self.spawned_at
            && now.saturating_duration_since(spawned) >= Duration::from_millis(TAP_READY_TIMEOUT_MS)
        {
            return self.request_restart(now, RestartReason::ReadyTimeout);
        }
        WatchdogAction::None
    }

    /// Bumped on every counted restart; chunks tagged with an older generation must be dropped.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Backoff before the restart that was counted last (`TAP_BACKOFF_MS[n]`, last value repeats).
    pub fn backoff_for_last_restart(&self) -> Duration {
        let n = self.restarts.len().saturating_sub(1);
        Duration::from_millis(TAP_BACKOFF_MS[n.min(TAP_BACKOFF_MS.len() - 1)])
    }

    /// Number of restarts counted inside the current window.
    pub fn restarts_in_window(&self) -> usize {
        self.restarts.len()
    }

    /// True once the budget is exhausted or a fatal error was reported.
    pub fn recovery_failed(&self) -> bool {
        self.recovery_failed
    }

    /// True while an interruption has not been resolved by `Resumed`.
    pub fn is_interrupted(&self) -> bool {
        self.interrupted
    }

    fn request_restart(&mut self, now: Instant, reason: RestartReason) -> WatchdogAction {
        let window = Duration::from_millis(TAP_RESTART_WINDOW_MS);
        while let Some(&t) = self.restarts.front() {
            if now.saturating_duration_since(t) > window {
                self.restarts.pop_front();
            } else {
                break;
            }
        }
        let label = reason_label(&reason);
        if self.restarts.len() >= TAP_MAX_RESTARTS as usize {
            self.recovery_failed = true;
            self.interrupted = true;
            self.restart_in_flight = false;
            return WatchdogAction::Interrupted {
                reason: label,
                recovering: false,
            };
        }
        self.restarts.push_back(now);
        self.generation = self.generation.wrapping_add(1);
        self.restart_in_flight = true;
        self.started = false;
        self.spawned_at = None;
        self.interrupted = true;
        WatchdogAction::Restart(reason)
    }
}

/// Static label of a restart reason (for `WatchdogAction::Interrupted`).
pub fn reason_label(reason: &RestartReason) -> &'static str {
    match reason {
        RestartReason::Exited => REASON_EXITED,
        RestartReason::ReadyTimeout => REASON_READY_TIMEOUT,
        RestartReason::Requested(r) if r == REASON_NO_AUDIO => REASON_NO_AUDIO,
        RestartReason::Requested(r) if r == REASON_DEVICE_INVALIDATED => REASON_DEVICE_INVALIDATED,
        RestartReason::Requested(_) => "requested",
    }
}

impl Default for TapWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn started(t0: Instant) -> TapWatchdog {
        let mut w = TapWatchdog::new();
        w.record_spawned(t0);
        assert_eq!(w.record_started(t0), WatchdogAction::None);
        w.tick(t0);
        w
    }

    fn requested(r: &str) -> WatchdogAction {
        WatchdogAction::Restart(RestartReason::Requested(r.into()))
    }

    #[test]
    fn started_after_interruption_resumes() {
        let t0 = Instant::now();
        let mut w = started(t0);
        w.tick(t0 + ms(1000));
        assert_eq!(w.tick(t0 + ms(6000)), requested(REASON_NO_AUDIO));
        assert!(w.is_interrupted());
        assert_eq!(w.record_started(t0 + ms(6500)), WatchdogAction::Resumed);
        assert!(!w.is_interrupted());
    }

    #[test]
    fn chunks_keep_it_alive_and_stall_restarts() {
        let t0 = Instant::now();
        let mut w = started(t0);
        for s in 1..=10u64 {
            w.record_chunk(t0 + ms(s * 1000), false);
            assert_eq!(w.tick(t0 + ms(s * 1000)), WatchdogAction::None);
        }
        // last chunk at 10 s; ticks at 11..15 are fine, 16 s stalls.
        for s in 11..=15u64 {
            assert_eq!(w.tick(t0 + ms(s * 1000)), WatchdogAction::None);
        }
        assert_eq!(w.tick(t0 + ms(16_000)), requested(REASON_NO_AUDIO));
        assert_eq!(w.generation(), 1);
        // Restart in flight: no second trigger.
        assert_eq!(w.tick(t0 + ms(17_000)), WatchdogAction::None);
    }

    #[test]
    fn tick_gap_rebases_timers() {
        let t0 = Instant::now();
        let mut w = started(t0);
        w.record_chunk(t0, true);
        // Wake after 30 s of sleep: no stall restart.
        assert_eq!(w.tick(t0 + ms(30_000)), WatchdogAction::None);
        assert_eq!(w.tick(t0 + ms(31_000)), WatchdogAction::None);
        assert_eq!(w.tick(t0 + ms(36_000)), requested(REASON_NO_AUDIO));
    }

    #[test]
    fn gone_quiet_restarts_once_per_quiet_period() {
        let t0 = Instant::now();
        let mut w = started(t0);
        w.record_chunk(t0, true);
        let mut fired = 0;
        for s in 1..=400u64 {
            let now = t0 + ms(s * 1000);
            w.record_chunk(now, false);
            match w.tick(now) {
                WatchdogAction::None => {}
                a => {
                    assert_eq!(a, requested(REASON_DEVICE_INVALIDATED));
                    assert_eq!(s, 180);
                    fired += 1;
                    assert_eq!(w.record_started(now), WatchdogAction::Resumed);
                }
            }
        }
        assert_eq!(fired, 1, "never audible again, so no second probe");
    }

    #[test]
    fn device_invalidated_restarts_immediately_and_queues_while_in_flight() {
        let t0 = Instant::now();
        let mut w = started(t0);
        assert_eq!(
            w.report_device_invalidated(t0 + ms(100)),
            requested(REASON_DEVICE_INVALIDATED)
        );
        // The replacement reports the same warning while starting: queued.
        assert_eq!(
            w.report_device_invalidated(t0 + ms(200)),
            WatchdogAction::None
        );
        // Replayed when the restart settles.
        assert_eq!(
            w.record_started(t0 + ms(300)),
            requested(REASON_DEVICE_INVALIDATED)
        );
        assert_eq!(w.restarts_in_window(), 2);
    }

    #[test]
    fn budget_exhaustion_with_backoff_indices() {
        let t0 = Instant::now();
        let mut w = started(t0);
        let expected = [ms(0), ms(1000), ms(3000)];
        for (i, b) in expected.iter().enumerate() {
            let now = t0 + ms(i as u64 * 1000);
            assert_eq!(
                w.report_exited(now),
                WatchdogAction::Restart(RestartReason::Exited)
            );
            assert_eq!(w.backoff_for_last_restart(), *b);
            w.record_started(now);
        }
        assert_eq!(
            w.report_exited(t0 + ms(5000)),
            WatchdogAction::Interrupted {
                reason: REASON_EXITED,
                recovering: false
            }
        );
        assert!(w.recovery_failed());
        // Latched: nothing else fires.
        assert_eq!(w.tick(t0 + ms(60_000)), WatchdogAction::None);
        assert_eq!(
            w.report_device_invalidated(t0 + ms(61_000)),
            WatchdogAction::None
        );
    }

    #[test]
    fn budget_window_slides() {
        let t0 = Instant::now();
        let mut w = started(t0);
        for i in 0..3u64 {
            let now = t0 + ms(i * 1000);
            assert!(matches!(w.report_exited(now), WatchdogAction::Restart(_)));
            w.record_started(now);
        }
        // 11 minutes later the first three restarts fell out of the 10 min window.
        let later = t0 + ms(660_000);
        assert!(matches!(w.report_exited(later), WatchdogAction::Restart(_)));
        assert_eq!(w.restarts_in_window(), 1);
    }

    #[test]
    fn ready_timeout_row() {
        let t0 = Instant::now();
        let mut w = TapWatchdog::new();
        w.record_spawned(t0);
        for s in 1..TAP_READY_TIMEOUT_MS / 1000 {
            assert_eq!(w.tick(t0 + ms(s * 1000)), WatchdogAction::None);
        }
        assert_eq!(
            w.tick(t0 + ms(TAP_READY_TIMEOUT_MS)),
            WatchdogAction::Restart(RestartReason::ReadyTimeout)
        );
    }

    #[test]
    fn fatal_is_not_recovering() {
        let mut w = TapWatchdog::new();
        assert_eq!(
            w.report_fatal("permission_denied"),
            WatchdogAction::Interrupted {
                reason: "permission_denied",
                recovering: false
            }
        );
        assert_eq!(w.report_exited(Instant::now()), WatchdogAction::None);
    }

    #[test]
    fn failed_restart_does_not_resume() {
        let t0 = Instant::now();
        let mut w = started(t0);
        w.report_exited(t0);
        w.restart_started();
        assert_eq!(
            w.restart_finished(t0 + ms(100), false),
            WatchdogAction::None
        );
        assert!(w.is_interrupted());
    }
}
