//! Problem copy and the set of currently raised problems (BACKEND-SPEC 1.1.15; copy from UI-SPEC 2.12).

use std::collections::BTreeMap;

use crate::ids::MeetingId;
pub use crate::ipc::{Affects, Problem, ProblemAction, ProblemCode};
use crate::ipc::{ProblemClearedEvent, ProblemRaisedEvent};

impl Problem {
    /// UI-SPEC 2.12 copy, verbatim, keyed by code. `action.command` is the invoke command the frontend should call
    /// ("open_privacy_pane:screen", "open_logs", "open_settings:storage", "open_settings:transcription",
    /// "rerun_diarization", "report_issue:ax_adapter").
    pub fn for_code(code: ProblemCode) -> Problem {
        todo!()
    }

    /// Same as `for_code` but selects an alternative body for codes with several causes.
    pub fn for_code_variant(code: ProblemCode, variant: ProblemVariant) -> Problem {
        todo!()
    }
}

/// Alternative bodies for codes with several causes. `model_missing` has `EngineCrashed`
/// ("Transcription stopped — the speech engine crashed and could not be restarted. Audio is still being recorded.";
/// action "Open Logs" → `open_logs`). The UI-SPEC code set is not extended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemVariant {
    Default,
    EngineCrashed,
}

/// Priority order for `ProblemSet::current` (highest first).
pub const PRIORITY: [ProblemCode; 9] = [
    ProblemCode::ScreenRevoked,
    ProblemCode::DiskFull,
    ProblemCode::DiskLow,
    ProblemCode::AudioTap,
    ProblemCode::MicRevoked,
    ProblemCode::ModelMissing,
    ProblemCode::FramesSidecar,
    ProblemCode::AxAdapter,
    ProblemCode::DiarizationFailed,
];

/// Set of currently raised problems; raise/clear are idempotent and return whether the UI must be told.
#[derive(Debug, Default)]
pub struct ProblemSet {
    active: BTreeMap<ProblemCode, (Problem, Option<MeetingId>)>,
}

impl ProblemSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn raise(
        &mut self,
        code: ProblemCode,
        meeting: Option<MeetingId>,
    ) -> Option<ProblemRaisedEvent> {
        todo!()
    }

    pub fn raise_variant(
        &mut self,
        code: ProblemCode,
        variant: ProblemVariant,
        meeting: Option<MeetingId>,
    ) -> Option<ProblemRaisedEvent> {
        todo!()
    }

    pub fn clear(&mut self, code: ProblemCode) -> Option<ProblemClearedEvent> {
        todo!()
    }

    /// Highest priority raised problem per `PRIORITY`.
    pub fn current(&self) -> Option<&Problem> {
        todo!()
    }

    pub fn is_raised(&self, code: ProblemCode) -> bool {
        self.active.contains_key(&code)
    }
}
