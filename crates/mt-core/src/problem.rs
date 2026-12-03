//! Problem copy and the set of currently raised problems (BACKEND-SPEC 1.1.15; copy from UI-SPEC 2.12).

use std::collections::BTreeMap;

use crate::ids::MeetingId;
pub use crate::ipc::{Affects, Problem, ProblemAction, ProblemCode};
use crate::ipc::{ProblemClearedEvent, ProblemRaisedEvent};

fn action(label: &str, command: &str) -> Option<ProblemAction> {
    Some(ProblemAction {
        label: label.to_owned(),
        command: command.to_owned(),
    })
}

fn problem(
    code: ProblemCode,
    title: &str,
    body: &str,
    action: Option<ProblemAction>,
    affects: &[Affects],
) -> Problem {
    Problem {
        code,
        title: title.to_owned(),
        body: body.to_owned(),
        action,
        affects: affects.to_vec(),
    }
}

impl Problem {
    /// UI-SPEC 2.12 copy, verbatim, keyed by code. `action.command` is the invoke command the frontend should call
    /// ("open_privacy_pane:screen", "open_logs", "open_settings:storage", "open_settings:transcription",
    /// "rerun_diarization", "report_issue:ax_adapter").
    ///
    /// Where UI-SPEC gives one sentence of banner copy, the first clause is the title and the rest the body.
    // Revision R4: UI-SPEC 2.12 has no copy for `frames_sidecar` beyond "Snapshots unavailable for the rest of this
    // meeting" and none for `disk_full` beyond the Saved HUD title "Saved what fit"; those are used as written.
    pub fn for_code(code: ProblemCode) -> Problem {
        Self::for_code_variant(code, ProblemVariant::Default)
    }

    /// Same as `for_code` but selects an alternative body for codes with several causes.
    pub fn for_code_variant(code: ProblemCode, variant: ProblemVariant) -> Problem {
        use Affects as A;
        use ProblemCode as C;
        match (code, variant) {
            (C::ScreenRevoked, _) => problem(
                code,
                "Screen Recording was turned off",
                "Recording your microphone only.",
                action("Open System Settings", "open_privacy_pane:screen"),
                &[A::SystemAudio, A::Snapshots],
            ),
            (C::MicRevoked, _) => problem(
                code,
                "Microphone access is off",
                "Your voice won't be transcribed.",
                action("Open System Settings", "open_privacy_pane:microphone"),
                &[A::Mic],
            ),
            (C::AudioTap, _) => problem(
                code,
                "Can't capture Teams audio",
                "Try leaving and rejoining the call. Your microphone is still recording.",
                action("Open Log", "open_logs"),
                &[A::SystemAudio],
            ),
            (C::FramesSidecar, _) => problem(
                code,
                "Snapshots unavailable",
                "Snapshots unavailable for the rest of this meeting.",
                action("Open Log", "open_logs"),
                &[A::Snapshots],
            ),
            (C::DiskLow, _) => problem(
                code,
                "Less than 2 GB free",
                "Snapshots are paused; the transcript continues.",
                action("Open Storage Settings", "open_settings:storage"),
                &[A::Snapshots],
            ),
            (C::DiskFull, _) => problem(
                code,
                "Saved what fit",
                "The disk is almost full, so recording stopped.",
                action("Open Storage Settings", "open_settings:storage"),
                &[],
            ),
            (C::ModelMissing, ProblemVariant::EngineCrashed) => problem(
                code,
                "Transcription stopped",
                "Transcription stopped — the speech engine crashed and could not be restarted. Audio is still being recorded.",
                action("Open Logs", "open_logs"),
                &[],
            ),
            (C::ModelMissing, ProblemVariant::Default) => problem(
                code,
                "Transcription is off",
                "No speech model is installed. Snapshots are still recorded.",
                action("Open Transcription Settings", "open_settings:transcription"),
                &[],
            ),
            (C::DiarizationFailed, _) => problem(
                code,
                "Couldn't separate speakers this time",
                "Names from Teams were kept.",
                action("Try Again", "rerun_diarization"),
                &[A::Names],
            ),
            (C::AxAdapter, _) => problem(
                code,
                "Speaker names from Teams aren't available right now",
                "Speakers are labelled Speaker 1, 2, … and you can name them later. What Teams exposed was saved for a fix.",
                action("Report", "report_issue:ax_adapter"),
                &[A::Names],
            ),
        }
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
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Raises the default copy for `code`. Returns the event to emit, or `None` when the identical problem (same
    /// copy, same meeting) is already raised.
    pub fn raise(
        &mut self,
        code: ProblemCode,
        meeting: Option<MeetingId>,
    ) -> Option<ProblemRaisedEvent> {
        self.raise_variant(code, ProblemVariant::Default, meeting)
    }

    /// Like [`ProblemSet::raise`] with an alternative body. Raising a different variant or meeting for an already
    /// raised code replaces it and is reported again.
    pub fn raise_variant(
        &mut self,
        code: ProblemCode,
        variant: ProblemVariant,
        meeting: Option<MeetingId>,
    ) -> Option<ProblemRaisedEvent> {
        let problem = Problem::for_code_variant(code, variant);
        if let Some((p, m)) = self.active.get(&code)
            && *p == problem
            && *m == meeting
        {
            return None;
        }
        tracing::info!(?code, ?variant, meeting = ?meeting.as_ref().map(MeetingId::as_str), "problem raised");
        self.active.insert(code, (problem.clone(), meeting.clone()));
        Some(ProblemRaisedEvent {
            problem,
            meeting_id: meeting,
        })
    }

    /// Clears `code`. Returns the event to emit, or `None` when it was not raised.
    pub fn clear(&mut self, code: ProblemCode) -> Option<ProblemClearedEvent> {
        self.active.remove(&code).map(|_| {
            tracing::info!(?code, "problem cleared");
            ProblemClearedEvent { code }
        })
    }

    /// Highest priority raised problem per `PRIORITY`.
    pub fn current(&self) -> Option<&Problem> {
        PRIORITY
            .iter()
            .find_map(|c| self.active.get(c).map(|(p, _)| p))
    }

    /// Clears every problem tied to `meeting` (when it finishes). Returns one event per cleared code.
    pub fn clear_meeting(&mut self, meeting: &MeetingId) -> Vec<ProblemClearedEvent> {
        let codes: Vec<ProblemCode> = self
            .active
            .iter()
            .filter(|(_, (_, m))| m.as_ref() == Some(meeting))
            .map(|(c, _)| *c)
            .collect();
        codes.into_iter().filter_map(|c| self.clear(c)).collect()
    }

    /// Every raised problem with its meeting, in priority order.
    pub fn all(&self) -> Vec<(&Problem, Option<&MeetingId>)> {
        PRIORITY
            .iter()
            .filter_map(|c| self.active.get(c).map(|(p, m)| (p, m.as_ref())))
            .collect()
    }

    /// Whether `code` is currently raised.
    pub fn is_raised(&self, code: ProblemCode) -> bool {
        self.active.contains_key(&code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_CODES: [ProblemCode; 9] = PRIORITY;

    /// Every code's copy plus the `model_missing` variant, keyed `<code>` / `<code>:<variant>`.
    fn snapshot() -> serde_json::Value {
        let mut map = serde_json::Map::new();
        for c in ALL_CODES {
            let key = serde_json::to_value(c)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            map.insert(
                key,
                serde_json::to_value(Problem::for_code(c)).unwrap_or_default(),
            );
        }
        map.insert(
            "model_missing:engine_crashed".into(),
            serde_json::to_value(Problem::for_code_variant(
                ProblemCode::ModelMissing,
                ProblemVariant::EngineCrashed,
            ))
            .unwrap_or_default(),
        );
        serde_json::Value::Object(map)
    }

    #[test]
    fn copy_matches_golden() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/problems.json");
        let actual = snapshot();
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            let mut s = serde_json::to_string_pretty(&actual).expect("ser");
            s.push('\n');
            std::fs::write(path, s).expect("write golden");
        }
        let golden: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("golden exists"))
                .expect("golden json");
        pretty_assertions::assert_eq!(actual, golden);
    }

    #[test]
    fn every_code_has_copy_and_a_known_command() {
        for c in ALL_CODES {
            let p = Problem::for_code(c);
            assert_eq!(p.code, c);
            assert!(!p.title.is_empty());
            let cmd = p.action.map(|a| a.command).unwrap_or_default();
            let verb = cmd.split(':').next().unwrap_or_default();
            assert!(
                [
                    "open_privacy_pane",
                    "open_logs",
                    "open_settings",
                    "rerun_diarization",
                    "report_issue"
                ]
                .contains(&verb),
                "{cmd}"
            );
        }
    }

    #[test]
    fn set_is_idempotent_and_prioritised() {
        let mut set = ProblemSet::new();
        let m = MeetingId::parse("m1").expect("id");
        assert!(set.current().is_none());
        assert!(set.raise(ProblemCode::DiarizationFailed, None).is_some());
        assert!(set.raise(ProblemCode::DiarizationFailed, None).is_none());
        assert!(set.raise(ProblemCode::AudioTap, Some(m.clone())).is_some());
        assert_eq!(set.current().map(|p| p.code), Some(ProblemCode::AudioTap));
        assert!(
            set.raise(ProblemCode::ScreenRevoked, Some(m.clone()))
                .is_some()
        );
        assert_eq!(
            set.current().map(|p| p.code),
            Some(ProblemCode::ScreenRevoked)
        );
        // A different variant is a change worth telling the UI about.
        assert!(set.raise(ProblemCode::ModelMissing, None).is_some());
        let ev = set
            .raise_variant(
                ProblemCode::ModelMissing,
                ProblemVariant::EngineCrashed,
                None,
            )
            .expect("variant change");
        assert_eq!(ev.problem.title, "Transcription stopped");
        assert!(
            set.raise_variant(
                ProblemCode::ModelMissing,
                ProblemVariant::EngineCrashed,
                None
            )
            .is_none()
        );
        assert_eq!(
            set.clear(ProblemCode::ScreenRevoked).map(|e| e.code),
            Some(ProblemCode::ScreenRevoked)
        );
        assert!(set.clear(ProblemCode::ScreenRevoked).is_none());
        assert_eq!(set.clear_meeting(&m).len(), 1);
        assert!(!set.is_raised(ProblemCode::AudioTap));
        assert_eq!(set.all().len(), 2);
    }
}
