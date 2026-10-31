//! Auto-end controller, verbatim port of `meetingAutoEndController.js` (BACKEND-SPEC 1.2.8, table 4.4).

use std::time::Instant;

use serde::Serialize;

use crate::activity::Activity;
pub use crate::constants::{
    FAST_SILENCE_MS, OWNERSHIP_CONFIRM_MS, OWNERSHIP_MIN_ACTIVE_MS, SILENCE_WINDOW_MS, TICK_GAP_MS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StopReason {
    MicReleased,
    Silence,
    ProcessExit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoEndMode {
    Ownership,
    Fallback,
}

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

#[derive(Debug, Default)]
pub struct AutoEndController {
    session: Option<AutoEndSession>,
    next_session_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeginArgs {
    pub reliable: bool,
    pub external_mic_active: bool,
    pub mic_active: bool,
    pub system_active: bool,
}

impl AutoEndController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Row 1.
    pub fn begin_session(&mut self, now: Instant, args: BeginArgs) -> Option<StopReason> {
        todo!()
    }

    /// Rows 2–5.
    pub fn handle_external_mic_state(
        &mut self,
        now: Instant,
        reliable: bool,
        external_active: bool,
    ) -> Option<StopReason> {
        todo!()
    }

    /// Row 6.
    pub fn handle_audio_activity(&mut self, now: Instant, a: Activity) -> Option<StopReason> {
        todo!()
    }

    /// Row 7.
    pub fn handle_meeting_process_exit(&mut self, now: Instant) -> Option<StopReason> {
        todo!()
    }

    /// Rows 8–13.
    pub fn tick(&mut self, now: Instant) -> Option<StopReason> {
        todo!()
    }

    /// Row 15.
    pub fn end_session(&mut self) {
        self.session = None;
    }

    pub fn mode(&self) -> Option<AutoEndMode> {
        self.session.as_ref().map(|s| s.mode)
    }

    /// Row 14. Grace "Keep Recording": re-arm so the same evidence does not immediately fire again.
    pub fn resume_after_keep(&mut self, now: Instant) {
        todo!()
    }
}
