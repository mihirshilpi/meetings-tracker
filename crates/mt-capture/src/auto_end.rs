//! Auto-end controller, verbatim port of `meetingAutoEndController.js` (BACKEND-SPEC 1.2.8, table 4.4).
//!
//! Pure and tick driven: no timers, every method takes `now`. Two modes:
//! - **Ownership** (the mic listener is reliable and an external app held the mic): a release that stands for
//!   `OWNERSHIP_CONFIRM_MS` ends the meeting (`MicReleased`). The mic channel is ignored, so room noise after the
//!   call cannot mask the end.
//! - **Fallback**: both channels quiet for `SILENCE_WINDOW_MS` ends it (`Silence`).
//!
//! Deviations from the literal 4.4 table, all taken from the JS original (revision R2, see the row comments): row 1
//! enters Ownership only when an external app holds the mic at arm time; row 5 (a hold shorter than 30 s) and row 2
//! drop to Fallback with a fresh quiet window instead of leaving an Ownership session that can never end; row 10
//! measures the fast window from `max(quiet_since, fast_arm_at)`.

use std::time::{Duration, Instant};

use serde::Serialize;

use crate::activity::Activity;
pub use crate::constants::{
    FAST_SILENCE_MS, OWNERSHIP_CONFIRM_MS, OWNERSHIP_MIN_ACTIVE_MS, SILENCE_WINDOW_MS, TICK_GAP_MS,
};

/// Why auto-end fired (`recording://finished.reason`, kebab-case).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StopReason {
    /// The meeting app released the mic for 5 s.
    MicReleased,
    /// Both channels were quiet for the window.
    Silence,
    /// The last meeting app exited.
    ProcessExit,
}

impl StopReason {
    /// The kebab-case wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            StopReason::MicReleased => "mic-released",
            StopReason::Silence => "silence",
            StopReason::ProcessExit => "process-exit",
        }
    }
}

/// Which evidence decides the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoEndMode {
    /// External mic ownership (reliable listener).
    Ownership,
    /// Audio energy only.
    Fallback,
}

/// State of one armed session (fields of 4.4).
#[derive(Debug, Clone)]
pub struct AutoEndSession {
    session_id: u64,
    mode: AutoEndMode,
    external_mic_active: bool,
    external_mic_active_since: Option<Instant>,
    mic_active: bool,
    system_active: bool,
    quiet_since: Option<Instant>,
    fast_arm_at: Option<Instant>,
    ownership_quiet_since: Option<Instant>,
    stopped: bool,
    last_seen_at: Instant,
}

/// The auto-end state machine; at most one armed session.
#[derive(Debug, Default)]
pub struct AutoEndController {
    session: Option<AutoEndSession>,
    next_session_id: u64,
}

/// Evidence at arm time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeginArgs {
    /// The mic listener is in PID mode.
    pub reliable: bool,
    /// An external app holds the mic.
    pub external_mic_active: bool,
    /// Our mic channel is active.
    pub mic_active: bool,
    /// The system channel is active.
    pub system_active: bool,
}

impl AutoEndSession {
    fn quiet(&self) -> bool {
        !self.mic_active && !self.system_active
    }

    fn elapsed(now: Instant, since: Option<Instant>, ms: u64) -> bool {
        since.is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_millis(ms))
    }

    /// Drops to Fallback with a fresh quiet window (JS `mode = "fallback", quietSince = now`).
    fn fall_back(&mut self, now: Instant) {
        self.mode = AutoEndMode::Fallback;
        self.ownership_quiet_since = None;
        self.quiet_since = self.quiet().then_some(now);
    }
}

impl AutoEndController {
    /// No session armed.
    pub fn new() -> Self {
        Self::default()
    }

    /// Row 1. Ownership only when the listener is reliable **and** an external app holds the mic (JS
    /// `ownership = reliable && externalMicActive`; Revision R2: the 4.4 table says `reliable ? Ownership`, which would
    /// leave a recording without an external holder unable to ever end).
    pub fn begin_session(&mut self, now: Instant, args: BeginArgs) -> Option<StopReason> {
        self.next_session_id = self.next_session_id.wrapping_add(1);
        let ownership = args.reliable && args.external_mic_active;
        let mut s = AutoEndSession {
            session_id: self.next_session_id,
            mode: if ownership {
                AutoEndMode::Ownership
            } else {
                AutoEndMode::Fallback
            },
            external_mic_active: args.reliable && args.external_mic_active,
            external_mic_active_since: None,
            mic_active: args.mic_active,
            system_active: args.system_active,
            quiet_since: None,
            fast_arm_at: None,
            ownership_quiet_since: None,
            stopped: false,
            last_seen_at: now,
        };
        if s.external_mic_active {
            s.external_mic_active_since = Some(now);
        }
        if s.quiet() {
            s.quiet_since = Some(now);
        }
        tracing::debug!(session = s.session_id, mode = ?s.mode, "auto-end armed");
        self.session = Some(s);
        None
    }

    /// Rows 2–5.
    pub fn handle_external_mic_state(
        &mut self,
        now: Instant,
        reliable: bool,
        external_active: bool,
    ) -> Option<StopReason> {
        let s = self.live_session()?;
        if !reliable {
            // Row 2 (plus JS: a fresh quiet window so a silent call does not end the instant the listener dies).
            if s.mode == AutoEndMode::Ownership {
                s.external_mic_active = false;
                s.fast_arm_at = None;
                s.fall_back(now);
            }
            return None;
        }
        if external_active {
            // Row 3: upgrade allowed.
            s.mode = AutoEndMode::Ownership;
            s.external_mic_active = true;
            s.external_mic_active_since = s.external_mic_active_since.or(Some(now));
            s.ownership_quiet_since = None;
            s.fast_arm_at = None;
            return None;
        }
        if !s.external_mic_active {
            return None;
        }
        s.external_mic_active = false;
        let held_long =
            AutoEndSession::elapsed(now, s.external_mic_active_since, OWNERSHIP_MIN_ACTIVE_MS);
        if s.mode == AutoEndMode::Ownership && held_long {
            // Row 4: confirm in tick.
            s.ownership_quiet_since = Some(now);
            s.fast_arm_at = Some(now);
        } else {
            // Row 5: a short grab (Siri, a permission prompt, the input meter). Revision R2: also fall back (JS), or an
            // Ownership session without a holder could never end.
            s.external_mic_active_since = None;
            if s.mode == AutoEndMode::Ownership {
                s.fall_back(now);
            }
        }
        None
    }

    /// Row 6.
    pub fn handle_audio_activity(&mut self, now: Instant, a: Activity) -> Option<StopReason> {
        let s = self.live_session()?;
        s.mic_active = a.mic_active;
        s.system_active = a.system_active;
        if s.quiet() {
            if s.quiet_since.is_none() {
                s.quiet_since = Some(now);
            }
        } else {
            // Someone is still talking after the release: keep going.
            s.quiet_since = None;
            s.fast_arm_at = None;
        }
        None
    }

    /// Row 7.
    pub fn handle_meeting_process_exit(&mut self, _now: Instant) -> Option<StopReason> {
        let s = self.live_session()?;
        s.stopped = true;
        Some(StopReason::ProcessExit)
    }

    /// Rows 8–13.
    pub fn tick(&mut self, now: Instant) -> Option<StopReason> {
        let s = self.live_session()?;
        // Row 8: sleep gap resets the quiet timers.
        if now.saturating_duration_since(s.last_seen_at) > Duration::from_millis(TICK_GAP_MS) {
            s.quiet_since = s.quiet().then_some(now);
            s.ownership_quiet_since = s.ownership_quiet_since.map(|_| now);
            s.fast_arm_at = None;
            s.last_seen_at = now;
            return None;
        }
        s.last_seen_at = now;
        // Row 12: someone owns the mic: in call even if silent.
        if s.mode == AutoEndMode::Ownership && s.external_mic_active {
            return None;
        }
        // Row 9.
        if s.mode == AutoEndMode::Ownership
            && AutoEndSession::elapsed(now, s.ownership_quiet_since, OWNERSHIP_CONFIRM_MS)
        {
            s.stopped = true;
            return Some(StopReason::MicReleased);
        }
        // Row 10. The window starts at max(quiet_since, fast_arm_at) (JS; Revision R2: the table's `now - quiet_since`
        // would end a call that was silent before the release 0.5 s after it, bypassing the 5 s confirm).
        let fast_start = s.fast_arm_at.zip(s.quiet_since).map(|(a, q)| a.max(q));
        if AutoEndSession::elapsed(now, fast_start, FAST_SILENCE_MS) {
            s.stopped = true;
            return Some(StopReason::Silence);
        }
        // Row 11.
        if s.mode == AutoEndMode::Fallback
            && AutoEndSession::elapsed(now, s.quiet_since, SILENCE_WINDOW_MS)
        {
            s.stopped = true;
            return Some(StopReason::Silence);
        }
        None
    }

    /// Row 15.
    pub fn end_session(&mut self) {
        self.session = None;
    }

    /// The armed session's mode.
    pub fn mode(&self) -> Option<AutoEndMode> {
        self.session.as_ref().map(|s| s.mode)
    }

    /// True after a stop reason was returned (until `resume_after_keep`).
    pub fn is_stopped(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.stopped)
    }

    /// Row 14. Grace "Keep Recording": re-arm so the same evidence does not immediately fire again.
    pub fn resume_after_keep(&mut self, now: Instant) {
        if let Some(s) = self.session.as_mut() {
            s.stopped = false;
            s.quiet_since = Some(now);
            s.ownership_quiet_since = None;
            s.fast_arm_at = None;
            s.last_seen_at = now;
            if s.mode == AutoEndMode::Ownership && !s.external_mic_active {
                s.mode = AutoEndMode::Fallback;
            }
        }
    }

    /// Row 13: a stopped (or absent) session ignores everything.
    fn live_session(&mut self) -> Option<&mut AutoEndSession> {
        self.session.as_mut().filter(|s| !s.stopped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    const QUIET: Activity = Activity {
        mic_active: false,
        system_active: false,
    };
    const TALK: Activity = Activity {
        mic_active: false,
        system_active: true,
    };

    fn begin(reliable: bool, ext: bool, mic: bool, sys: bool) -> (AutoEndController, Instant) {
        let t0 = Instant::now();
        let mut c = AutoEndController::new();
        assert_eq!(
            c.begin_session(
                t0,
                BeginArgs {
                    reliable,
                    external_mic_active: ext,
                    mic_active: mic,
                    system_active: sys
                }
            ),
            None
        );
        (c, t0)
    }

    fn session(c: &AutoEndController) -> &AutoEndSession {
        c.session.as_ref().expect("session")
    }

    /// Ticks every second from `from` to `to` (inclusive), returning the first stop and when.
    fn run(
        c: &mut AutoEndController,
        t0: Instant,
        from: u64,
        to: u64,
    ) -> Option<(u64, StopReason)> {
        (from..=to).find_map(|s| c.tick(t0 + ms(s * 1000)).map(|r| (s, r)))
    }

    #[test]
    fn row01_begin_session() {
        let (c, t0) = begin(true, true, false, false);
        let s = session(&c);
        assert_eq!(s.mode, AutoEndMode::Ownership);
        assert_eq!(s.external_mic_active_since, Some(t0));
        assert_eq!(s.quiet_since, Some(t0));
        assert!(!s.stopped && s.fast_arm_at.is_none() && s.ownership_quiet_since.is_none());
        let (c, _) = begin(false, true, true, false);
        assert_eq!(c.mode(), Some(AutoEndMode::Fallback));
        assert_eq!(session(&c).quiet_since, None);
        // Revision R2: reliable but nobody holds the mic → Fallback (JS), so the session can end on silence.
        let (c, _) = begin(true, false, false, false);
        assert_eq!(c.mode(), Some(AutoEndMode::Fallback));
    }

    #[test]
    fn row02_unreliable_drops_to_fallback() {
        let (mut c, t0) = begin(true, true, false, false);
        assert_eq!(
            c.handle_external_mic_state(t0 + ms(1000), false, false),
            None
        );
        let s = session(&c);
        assert_eq!(s.mode, AutoEndMode::Fallback);
        assert_eq!(s.ownership_quiet_since, None);
        assert_eq!(s.quiet_since, Some(t0 + ms(1000)), "fresh quiet window");
    }

    #[test]
    fn row03_external_active_upgrades() {
        let (mut c, t0) = begin(true, false, false, false);
        assert_eq!(c.mode(), Some(AutoEndMode::Fallback));
        c.handle_external_mic_state(t0 + ms(2000), true, true);
        let s = session(&c);
        assert_eq!(s.mode, AutoEndMode::Ownership);
        assert!(s.external_mic_active);
        assert_eq!(s.external_mic_active_since, Some(t0 + ms(2000)));
        // since is kept on repeats.
        c.handle_external_mic_state(t0 + ms(9000), true, true);
        assert_eq!(session(&c).external_mic_active_since, Some(t0 + ms(2000)));
    }

    #[test]
    fn row04_long_hold_release_arms_confirm() {
        let (mut c, t0) = begin(true, true, false, false);
        c.handle_external_mic_state(t0 + ms(31_000), true, false);
        let s = session(&c);
        assert!(!s.external_mic_active);
        assert_eq!(s.ownership_quiet_since, Some(t0 + ms(31_000)));
        assert_eq!(s.fast_arm_at, Some(t0 + ms(31_000)));
    }

    #[test]
    fn row05_short_hold_release_has_no_timers() {
        let (mut c, t0) = begin(true, false, false, false);
        c.handle_external_mic_state(t0 + ms(1000), true, true);
        c.handle_external_mic_state(t0 + ms(5000), true, false);
        let s = session(&c);
        assert!(!s.external_mic_active);
        assert_eq!(s.external_mic_active_since, None);
        assert_eq!(s.ownership_quiet_since, None);
        assert_eq!(s.fast_arm_at, None);
        assert_eq!(s.mode, AutoEndMode::Fallback);
        // No MicReleased; the fallback silence window still applies.
        assert_eq!(run(&mut c, t0, 1, 30), None);
    }

    #[test]
    fn row06_audio_activity_tracks_quiet() {
        let (mut c, t0) = begin(false, false, false, true);
        assert_eq!(session(&c).quiet_since, None);
        c.handle_audio_activity(t0 + ms(1000), QUIET);
        assert_eq!(session(&c).quiet_since, Some(t0 + ms(1000)));
        c.handle_audio_activity(t0 + ms(2000), QUIET);
        assert_eq!(session(&c).quiet_since, Some(t0 + ms(1000)), "kept");
        c.session.as_mut().expect("s").fast_arm_at = Some(t0);
        c.handle_audio_activity(t0 + ms(3000), TALK);
        assert_eq!(session(&c).quiet_since, None);
        assert_eq!(session(&c).fast_arm_at, None);
    }

    #[test]
    fn row07_process_exit() {
        let (mut c, t0) = begin(true, true, false, true);
        assert_eq!(
            c.handle_meeting_process_exit(t0),
            Some(StopReason::ProcessExit)
        );
        assert!(c.is_stopped());
        assert_eq!(c.handle_meeting_process_exit(t0), None);
    }

    #[test]
    fn row08_sleep_gap_resets_timers() {
        let (mut c, t0) = begin(false, false, false, false);
        assert_eq!(c.tick(t0 + ms(1000)), None);
        // 59 s of quiet, then the machine sleeps for 10 minutes.
        assert_eq!(run(&mut c, t0, 2, 59), None);
        assert_eq!(c.tick(t0 + ms(659_000)), None);
        assert_eq!(session(&c).quiet_since, Some(t0 + ms(659_000)));
        // The full window applies again after wake.
        assert_eq!(run(&mut c, t0, 660, 718), None);
        assert_eq!(c.tick(t0 + ms(719_000)), Some(StopReason::Silence));
    }

    #[test]
    fn row09_ownership_release_confirmed() {
        let (mut c, t0) = begin(true, true, false, false);
        assert_eq!(run(&mut c, t0, 1, 40), None, "row 12 while held");
        c.handle_external_mic_state(t0 + ms(40_500), true, false);
        assert_eq!(run(&mut c, t0, 41, 50), Some((46, StopReason::MicReleased)));
    }

    #[test]
    fn row10_fast_silence() {
        let (mut c, t0) = begin(true, true, false, true);
        assert_eq!(run(&mut c, t0, 1, 31), None);
        c.handle_external_mic_state(t0 + ms(31_000), true, false);
        // The listener dies right after the release: Fallback, but the fast arm stands.
        c.session.as_mut().expect("s").mode = AutoEndMode::Fallback;
        c.handle_audio_activity(t0 + ms(32_000), QUIET);
        let s = session(&c);
        assert!(s.fast_arm_at.is_some());
        assert_eq!(run(&mut c, t0, 33, 50), Some((42, StopReason::Silence)));
    }

    #[test]
    fn row11_fallback_silence_window() {
        let (mut c, t0) = begin(false, false, false, false);
        assert_eq!(run(&mut c, t0, 1, 59), None);
        assert_eq!(c.tick(t0 + ms(60_000)), Some(StopReason::Silence));
    }

    #[test]
    fn row12_ownership_with_holder_ignores_quiet() {
        let (mut c, t0) = begin(true, true, false, false);
        assert_eq!(run(&mut c, t0, 1, 300), None);
    }

    #[test]
    fn row13_stopped_is_a_no_op() {
        let (mut c, t0) = begin(false, false, false, false);
        assert_eq!(run(&mut c, t0, 1, 60), Some((60, StopReason::Silence)));
        assert_eq!(c.tick(t0 + ms(61_000)), None);
        assert_eq!(c.handle_audio_activity(t0, TALK), None);
        assert_eq!(c.handle_external_mic_state(t0, true, true), None);
        assert_eq!(c.handle_meeting_process_exit(t0), None);
        assert_eq!(c.mode(), Some(AutoEndMode::Fallback), "untouched");
    }

    #[test]
    fn row14_resume_after_keep() {
        let (mut c, t0) = begin(true, true, false, false);
        assert_eq!(run(&mut c, t0, 1, 31), None);
        c.handle_external_mic_state(t0 + ms(31_000), true, false);
        assert_eq!(run(&mut c, t0, 32, 40), Some((36, StopReason::MicReleased)));
        c.resume_after_keep(t0 + ms(40_000));
        let s = session(&c);
        assert!(!s.stopped);
        assert_eq!(s.mode, AutoEndMode::Fallback);
        assert_eq!(s.quiet_since, Some(t0 + ms(40_000)));
        assert_eq!(s.ownership_quiet_since, None);
        // A silent room ends after a further 60 s, not immediately.
        assert_eq!(run(&mut c, t0, 41, 99), None);
        assert_eq!(c.tick(t0 + ms(100_000)), Some(StopReason::Silence));
    }

    #[test]
    fn row15_end_session() {
        let (mut c, t0) = begin(false, false, false, false);
        c.end_session();
        assert_eq!(c.mode(), None);
        assert_eq!(c.tick(t0 + ms(120_000)), None);
        assert_eq!(c.handle_meeting_process_exit(t0), None);
    }

    #[test]
    fn scenario_teams_hang_up() {
        // Teams holds the mic, people talk, then the user hangs up: mic released within ~5 s.
        let (mut c, t0) = begin(true, true, true, true);
        for s in 1..=600u64 {
            let now = t0 + ms(s * 1000);
            let a = if s % 7 == 0 { QUIET } else { TALK };
            c.handle_audio_activity(now, a);
            assert_eq!(c.tick(now), None, "t={s}");
        }
        c.handle_external_mic_state(t0 + ms(600_200), true, false);
        c.handle_audio_activity(t0 + ms(601_000), QUIET);
        assert_eq!(
            run(&mut c, t0, 601, 620),
            Some((606, StopReason::MicReleased))
        );
    }

    #[test]
    fn scenario_left_call_kept_mic() {
        // The listener is not reliable (aggregate mode): only silence can end it.
        let (mut c, t0) = begin(false, false, true, true);
        for s in 1..=120u64 {
            let now = t0 + ms(s * 1000);
            c.handle_external_mic_state(now, false, true);
            c.handle_audio_activity(now, TALK);
            assert_eq!(c.tick(now), None);
        }
        c.handle_audio_activity(t0 + ms(120_500), QUIET);
        assert_eq!(run(&mut c, t0, 121, 200), Some((181, StopReason::Silence)));
    }

    #[test]
    fn stop_reason_wire_strings() {
        assert_eq!(StopReason::MicReleased.as_str(), "mic-released");
        assert_eq!(
            serde_json::to_string(&StopReason::ProcessExit).expect("json"),
            "\"process-exit\""
        );
    }
}
