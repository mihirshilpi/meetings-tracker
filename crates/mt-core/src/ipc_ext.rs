//! IPC types added after the frozen `ipc.rs` contract: transcript editing, vocabulary, people, marks and
//! automation. Mirrored by hand in `apps/desktop/src/ipc/types.ts` and checked by `scripts/check-ipc-types.mjs`
//! like the rest.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ids::{MeetingId, SegmentId};
use crate::ipc::Segment;
use crate::people::{PersonMeeting, PersonSummary};
use crate::store::marks::Mark;
use crate::vocabulary::{Term, TermSuggestion};

/// Lines of a finished meeting were edited, reverted or removed.
pub const EVENT_MEETING_TRANSCRIPT_EDITED: &str = "meeting://transcript_edited";
/// A mark was added, changed or removed (`MarksChangedEvent`).
pub const EVENT_MEETING_MARKS_CHANGED: &str = "meeting://marks_changed";
/// A mark was just added during a recording (`MarkAddedEvent`); the live feed listens to this.
pub const EVENT_MEETING_MARK_ADDED: &str = "meeting://mark_added";
/// The vocabulary or its suggestions changed (`VocabularyView`).
pub const EVENT_VOCABULARY_CHANGED: &str = "vocabulary://changed";
/// The people list changed (no payload worth reading; re-query).
pub const EVENT_PEOPLE_CHANGED: &str = "people://changed";
/// The automation settings changed (`Automation`).
pub const EVENT_AUTOMATION_CHANGED: &str = "automation://changed";
/// The meeting-ended hook or auto-export failed (`AutomationProblemEvent`).
pub const EVENT_AUTOMATION_PROBLEM: &str = "automation://problem";

/// Payload of [`EVENT_MEETING_TRANSCRIPT_EDITED`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptEditedEvent {
    pub meeting_id: MeetingId,
    /// Lines as they now stand (changed text).
    pub segments: Vec<Segment>,
    /// Lines that no longer exist.
    pub deleted: Vec<SegmentId>,
}

/// Payload of [`EVENT_MEETING_MARKS_CHANGED`]: every mark of the meeting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MarksChangedEvent {
    pub meeting_id: MeetingId,
    pub marks: Vec<Mark>,
}

/// Payload of [`EVENT_MEETING_MARK_ADDED`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MarkAddedEvent {
    pub meeting_id: MeetingId,
    #[serde(flatten)]
    pub mark: Mark,
}

/// The vocabulary as Settings shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VocabularyView {
    pub terms: Vec<Term>,
    /// Corrections made by hand more than once, offered as terms.
    pub suggestions: Vec<TermSuggestion>,
    /// Near-miss matching is available (a system word list was found).
    pub near_miss: bool,
}

/// Result of applying the vocabulary to past meetings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VocabularyApplied {
    pub meetings: u32,
    pub lines: u32,
}

/// A person's page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PersonDetail {
    #[serde(flatten)]
    pub summary: PersonSummary,
    /// Every meeting the person spoke in, newest first. (`meetings` is the count, from the summary.)
    pub history: Vec<PersonMeeting>,
}

/// Result of "export all past meetings".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExportAllResult {
    pub exported: u32,
    pub failed: u32,
}

/// Payload of [`EVENT_AUTOMATION_PROBLEM`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AutomationProblemEvent {
    pub meeting_id: MeetingId,
    /// "export" | "command" | "webhook"
    pub step: String,
    pub message: String,
}

/// Result of the Settings "Run now" button: what each configured step did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookTestResult {
    pub meeting_id: MeetingId,
    pub command: Option<crate::autoexport::HookOutcome>,
    pub webhook: Option<crate::autoexport::HookOutcome>,
}
