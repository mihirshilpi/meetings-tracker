//! Prints the JSON Schema of every IPC type (BACKEND-SPEC Appendix B) as one JSON object keyed by type name.
//!
//! `cargo run -p mt-core --example dump-ipc-schema > ipc-schema.json` is the input of `scripts/check-ipc-types.mjs`,
//! which compares field names against `apps/desktop/src/ipc.ts`.

use std::io::Write;

use mt_core::autoexport::{ExportFormat, HookOutcome};
use mt_core::automation::Automation;
use mt_core::ipc::*;
use mt_core::ipc_ext::*;
use mt_core::people::{Person, PersonLine, PersonLines, PersonMeeting, PersonSummary};
use mt_core::store::frames::FrameIndex;
use mt_core::store::marks::Mark;
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::transcript::TranscriptLine;
use mt_core::vocabulary::{Term, TermSource, TermSuggestion};

macro_rules! schemas {
    ($($t:ty),* $(,)?) => {{
        let mut map = serde_json::Map::new();
        $(
            let schema = schemars::schema_for!($t);
            map.insert(stringify!($t).to_owned(), serde_json::to_value(&schema)?);
        )*
        map
    }};
}

fn main() -> anyhow::Result<()> {
    let map = schemas!(
        // 10.1 shared types
        SidebarScope,
        PermissionKind,
        ProcessingStage,
        App,
        Source,
        SpeakerSource,
        MeetingSummary,
        Speaker,
        MeetingDetail,
        Segment,
        Partial,
        Frame,
        DetectedCall,
        Levels,
        ProblemCode,
        Affects,
        ProblemAction,
        Problem,
        SuggestionOrigin,
        Suggestion,
        SearchHitKind,
        SearchHit,
        SearchGroup,
        SearchMatch,
        SearchChip,
        SearchInfo,
        SearchFilters,
        SearchFacet,
        SearchFacets,
        Appearance,
        // 10.4 settings
        OnCall,
        EngineKind,
        SnapshotInterval,
        Settings,
        // 10.2 query responses
        MeetingList,
        SearchResult,
        SnapshotCleanup,
        RecordingStateKind,
        Streams,
        RecordingState,
        Permissions,
        ModelInfo,
        ExternalModels,
        Models,
        Storage,
        McpConfig,
        McpCheck,
        ClaudeDesktopStatus,
        UiState,
        // 10.2 / 10.3 command arguments
        ListMeetingsArgs,
        IdArgs,
        GetTranscriptArgs,
        SearchArgs,
        SearchScope,
        GetRecentSegmentsArgs,
        MeetingIdArgs,
        StartRecordingArgs,
        CallIdArgs,
        SetTitleArgs,
        RenameSpeakerArgs,
        CopyTranscriptArgs,
        CopyTextArgs,
        SaveFrameArgs,
        RequestPermissionArgs,
        OpenPrivacyPaneArgs,
        DownloadModelArgs,
        SetActiveEngineArgs,
        ShowMainWindowArgs,
        ReportIssueArgs,
        HudAction,
        HudActionArgs,
        DeleteResult,
        InvokeError,
        // 10.5 events
        BlockedReason,
        CallDetectedEvent,
        CallIgnoredEvent,
        CallEndedEvent,
        RecordingStartedEvent,
        RecordingGraceEvent,
        RecordingGraceCancelledEvent,
        RecordingResumedEvent,
        RecordingFinishedEvent,
        TranscriptPartialEvent,
        TranscriptSegmentEvent,
        FramesKeptEvent,
        SpeakerActiveEvent,
        MeetingProcessingEvent,
        Relabel,
        MeetingSpeakersUpdatedEvent,
        MeetingReadyEvent,
        MeetingDeletedEvent,
        ProblemRaisedEvent,
        ProblemClearedEvent,
        PermissionChangedEvent,
        ModelsProgressEvent,
        ModelsFoundExternalEvent,
        UiOpenMeetingEvent,
        HudVariant,
        HudShowEvent,
        TestDoneEvent,
        // editing, marks, vocabulary, people, automation (ipc_ext)
        Mark,
        Term,
        TermSource,
        TermSuggestion,
        VocabularyView,
        VocabularyApplied,
        Person,
        PersonSummary,
        PersonMeeting,
        PersonLine,
        PersonLines,
        PersonDetail,
        ExportFormat,
        Automation,
        ExportAllResult,
        HookOutcome,
        HookTestResult,
        TranscriptEditedEvent,
        MarksChangedEvent,
        MarkAddedEvent,
        AutomationProblemEvent,
        // on-disk formats (BACKEND-SPEC 5.1–5.3), for the 7.4 folder validation
        MeetingJson,
        TranscriptLine,
        FrameIndex,
    );
    let mut out = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &serde_json::Value::Object(map))?;
    writeln!(out)?;
    Ok(())
}
