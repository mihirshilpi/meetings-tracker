//! Teams detector state machine (BACKEND-SPEC 1.2.12, states and arrows in 4.2). Classifies only; spawns nothing.

use std::time::Instant;

use mt_core::ids::CallId;
use mt_core::ipc;

use crate::mic_listener::ExternalMicState;
use crate::observer::{ObservedApp, ObservedWindows};

#[derive(Clone, Debug)]
pub struct DetectorConfig {
    /// ["com.microsoft.teams"]
    pub bundle_prefixes: Vec<String>,
    pub dwell_confirmed_ms: u64,
    pub dwell_mic_only_ms: u64,
    pub prompt_auto_dismiss_ms: u64,
    pub ignore_cooldown_ms: u64,
    pub resume_window_ms: u64,
    pub call_end_confirm_ms: u64,
}

impl Default for DetectorConfig {
    fn default() -> Self {
        use crate::constants::*;
        Self {
            bundle_prefixes: vec!["com.microsoft.teams".to_owned()],
            dwell_confirmed_ms: DETECT_DWELL_CONFIRMED_MS,
            dwell_mic_only_ms: DETECT_DWELL_MIC_ONLY_MS,
            prompt_auto_dismiss_ms: PROMPT_AUTO_DISMISS_MS,
            ignore_cooldown_ms: IGNORE_COOLDOWN_MS,
            resume_window_ms: RESUME_WINDOW_MS,
            call_end_confirm_ms: CALL_END_CONFIRM_MS,
        }
    }
}

/// The six states of BACKEND-SPEC 4.2.
#[derive(Clone, Debug)]
pub enum DetectorState {
    Idle,
    Candidate {
        since: Instant,
        confirmed_at: Option<Instant>,
        call_id: CallId,
    },
    Detected {
        call_id: CallId,
        prompt_shown_at: Option<Instant>,
        title: Option<String>,
        participant_count: Option<u32>,
        evidence_lost_at: Option<Instant>,
    },
    Ignored {
        call_id: CallId,
        until: Instant,
        evidence_lost_at: Option<Instant>,
    },
    InCall {
        call_id: CallId,
        mic_lost_at: Option<Instant>,
    },
    Cooldown {
        call_id: CallId,
        until: Instant,
    },
}

pub enum DetectorInput<'a> {
    ExternalMic(&'a ExternalMicState),
    Apps(&'a [ObservedApp]),
    Windows(&'a ObservedWindows),
    Tick(Instant),
    UserIgnored(&'a CallId),
    RecordingStarted { call_id: Option<&'a CallId> },
    RecordingEnded,
    PromptShown,
    PromptTimedOut,
    SleepGap,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DetectorOutput {
    CallDetected(ipc::DetectedCall),
    CallTitleUpdated {
        call_id: CallId,
        title: String,
        participant_count: Option<u32>,
    },
    CallEnded {
        call_id: CallId,
    },
    CallIgnored {
        call_id: CallId,
    },
    /// Same episode resumed inside a grace or resume window.
    Rejoined {
        call_id: CallId,
    },
}

pub struct TeamsDetector {
    state: DetectorState,
    cfg: DetectorConfig,
    mic: Option<ExternalMicState>,
    apps: Vec<ObservedApp>,
    windows: Option<ObservedWindows>,
    current_call: Option<ipc::DetectedCall>,
    last_input_at: Option<Instant>,
}

impl TeamsDetector {
    pub fn new(cfg: DetectorConfig) -> Self {
        Self {
            state: DetectorState::Idle,
            cfg,
            mic: None,
            apps: Vec::new(),
            windows: None,
            current_call: None,
            last_input_at: None,
        }
    }

    pub fn step(&mut self, input: DetectorInput<'_>) -> Vec<DetectorOutput> {
        todo!()
    }

    pub fn current_call(&self) -> Option<&ipc::DetectedCall> {
        self.current_call.as_ref()
    }

    pub fn state(&self) -> &DetectorState {
        &self.state
    }

    /// "idle" | "candidate" | "detected" | "ignored" | "in_call" | "cooldown"
    pub fn state_name(&self) -> &'static str {
        match self.state {
            DetectorState::Idle => "idle",
            DetectorState::Candidate { .. } => "candidate",
            DetectorState::Detected { .. } => "detected",
            DetectorState::Ignored { .. } => "ignored",
            DetectorState::InCall { .. } => "in_call",
            DetectorState::Cooldown { .. } => "cooldown",
        }
    }

    /// Derived predicates of 4.2, exposed for the controller (sleep/wake decision) and tests.
    pub fn teams_running(&self) -> bool {
        todo!()
    }
    pub fn teams_has_mic(&self) -> bool {
        todo!()
    }
    pub fn call_window(&self) -> bool {
        todo!()
    }
    pub fn episode_evidence(&self) -> bool {
        self.teams_has_mic() || self.call_window()
    }
}
