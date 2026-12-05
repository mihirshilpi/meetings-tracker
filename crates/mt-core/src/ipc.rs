//! IPC contract with the frontend. Mirrors UI-SPEC.md section 10 exactly.
//! Rules: field names are snake_case as written here; every enum is `rename_all = "snake_case"`
//! unless noted; `Option<T>` + `skip_serializing_if` ONLY for fields UI-SPEC marks `?`;
//! `| null` fields are `Option<T>` and always serialised. Changes require a spec revision.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use schemars::JsonSchema;

use crate::ids::{CallId, MeetingId, SegmentId, SpeakerKey};

// ───────────────────────── 10.1 shared types ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidebarScope { All, Today, Week }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind { Microphone, Screen, Accessibility }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingStage { Transcribing, Finalising, Diarizing, Indexing }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum App { Teams, Manual, Zoom, Meet, Slack }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source { Mic, System }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpeakerSource { Ax, Diarization, User, Mic }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingSummary {
    pub id: MeetingId,
    pub title: Option<String>,
    pub app: App,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: u64,
    pub participants: Vec<String>,
    pub frame_count: u32,
    pub recovered: bool,
    pub unreadable: bool,
    pub processing: Option<ProcessingStage>,
    /// The group the meeting is in (a `GroupInfo.id`), or `null`. Groups revision.
    #[serde(default)]
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Speaker {
    pub key: SpeakerKey,
    pub name: Option<String>,
    pub colour_index: u8,
    pub source: SpeakerSource,
    pub segment_count: u32,
    pub speech_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingDetail {
    #[serde(flatten)]
    pub summary: MeetingSummary,
    pub speakers: Vec<Speaker>,
    pub folder_path: String,
    pub has_audio: bool,
    /// Capture report (verdict, banner line, gaps, findings). `verdict == not_checked` for older meetings.
    #[serde(default)] pub health: HealthReport,
    /// Playable files, pin and purge mark; `None` when the meeting never kept audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<crate::kept_audio::AudioBlock>,
    /// An earlier transcript can be restored (a re-run backed it up).
    #[serde(default)]
    pub has_backup: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<crate::calendar::CalendarLink>,   // the matched calendar event: its title, invitees, series
    #[serde(default)]
    pub series_meetings: u32,                     // other stored meetings of the same recurring series
}

/// What the meeting page shows about the capture's health.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HealthReport {
    pub verdict: crate::health::Verdict,
    /// Banner line; `None` when the capture was complete or never checked.
    pub summary: Option<String>,
    pub gaps: Vec<HealthGap>,
    pub findings: Vec<HealthFinding>,
}

/// A stretch that was not captured, with its divider text ("2 min 10 s not captured (call audio restarted)").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HealthGap { pub from_ms: u64, pub to_ms: u64, pub label: String }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HealthFinding { pub severity: crate::health::Severity, pub at_ms: u64, pub text: String, pub detail: Option<String> }

/// The state dot of the live recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HealthStatus { pub state: crate::health::Severity, pub headline: Option<String> }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HealthChangedEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub status: HealthStatus }

/// A notice the HUD shows once per cause per meeting (`recovered == false`) or its recovery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HealthNoticeEvent { pub meeting_id: MeetingId, pub severity: crate::health::Severity, pub text: String, pub recovered: bool }

/// What changing "Keep audio for" to a shorter setting would remove.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AudioCleanupPreview { pub meetings: u32, pub bytes: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Segment {
    pub id: SegmentId,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub source: Source,
    pub speaker_key: SpeakerKey,
    pub text: String,
    /// Always `true`; present so the frontend can distinguish Segment from Partial by shape.
    #[serde(rename = "final")]
    pub is_final: bool,
    /// The recogniser's wording when `text` was corrected (by the vocabulary pass or by hand); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Partial { pub source: Source, pub speaker_key: SpeakerKey, pub text: String }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Frame {
    pub index: u32,
    pub offset_ms: u64,
    pub path: String,
    pub thumb_path: String,
    pub window_title: Option<String>,
    /// Text read off the snapshot on device; `None` when it has not been read or shows no text.
    pub text: Option<String>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DetectedCall {
    pub call_id: CallId,
    pub app: App,                       // always Teams in v1
    pub title: Option<String>,
    pub participant_count: Option<u32>,
    pub detected_at: DateTime<Utc>,
    pub in_progress_at_launch: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Levels { pub mic: f32, pub system: f32, pub bars: Vec<f32> /* len 24 */ }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode { ScreenRevoked, MicRevoked, AudioTap, FramesSidecar, DiskLow, DiskFull, ModelMissing, DiarizationFailed, AxAdapter }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Affects { SystemAudio, Mic, Snapshots, Names }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProblemAction { pub label: String, pub command: String }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Problem {
    pub code: ProblemCode,
    pub title: String,
    pub body: String,
    pub action: Option<ProblemAction>,
    pub affects: Vec<Affects>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionOrigin { ThisCall, Recent }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Suggestion { pub name: String, pub origin: SuggestionOrigin, pub meetings: u32 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchHitKind { Segment, Title, Frame }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchHit {
    pub meeting_id: MeetingId,
    pub offset_ms: u64,
    pub speaker: String,
    pub snippet_html: String,
    pub kind: SearchHitKind,
    /// How the hit was found (docs/SEARCH.md). Keyword hits carry `<b>` markers; meaning-only hits do not.
    #[serde(default)]
    pub matched: SearchMatch,
    /// Basename of the snapshot for `frame` hits (`frames/<file>`), so the UI can show its thumbnail.
    #[serde(default)]
    pub frame_file: Option<String>,
}

/// How a search hit was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchMatch { #[default] Keyword, Semantic, Both }

/// One filter the search understood, echoed back so the UI can show it as a removable chip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchChip {
    /// "speaker", "app", "group", "after", "before", "on" or "in".
    pub key: String,
    /// The value as typed (or as passed in `filters`).
    pub value: String,
    /// The exact query text that produced the chip (empty for chips that came from `filters`).
    pub raw: String,
}

/// What the search did with the query (docs/SEARCH.md).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct SearchInfo {
    /// Lowercased words to highlight in an opened transcript (filters and excluded words removed).
    pub terms: Vec<String>,
    pub chips: Vec<SearchChip>,
    /// True when search by meaning took part in the ranking.
    pub semantic: bool,
    /// Short human-readable notes, e.g. a filter value that could not be understood.
    pub notes: Vec<String>,
}

/// Structured search filters. Every list is "any of"; the different filters combine with AND.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SearchFilters {
    /// Speaker names (case-insensitive substring).
    pub speakers: Vec<String>,
    /// "teams" or "manual".
    pub apps: Vec<String>,
    /// Group names or ids; "none" means ungrouped.
    pub groups: Vec<String>,
    /// Only meetings that started at or after this (RFC 3339, "YYYY-MM-DD", "today", "7d", ...).
    pub after: Option<String>,
    /// Only meetings that started before this.
    pub before: Option<String>,
    /// Limit hits to these kinds; empty means all.
    pub kinds: Vec<SearchHitKind>,
    /// Limit the search to one meeting.
    pub meeting_id: Option<MeetingId>,
}

/// Values the search filters can take, for autocomplete.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct SearchFacets {
    /// Named speakers, most meetings first.
    pub speakers: Vec<SearchFacet>,
    pub apps: Vec<SearchFacet>,
    /// Empty until the app has meeting groups.
    pub groups: Vec<SearchFacet>,
    /// True when the on-device model for search by meaning is installed.
    pub semantic_ready: bool,
    /// Meetings still waiting to be prepared for search by meaning.
    pub semantic_pending: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchFacet { pub value: String, pub meetings: u32 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchGroup { pub meeting: MeetingSummary, pub hits: Vec<SearchHit>, pub total: u32 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Appearance {
    pub accent: String,
    pub accent_text: String,
    pub dark: bool,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub increase_contrast: bool,
}

// ───────────────────────── 10.4 settings ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OnCall { Ask, Always, Never }
impl OnCall {
    /// Serde default of the per-app policies added after the first release.
    pub fn ask() -> Self { OnCall::Ask }
}
/// Default of `Settings::min_call_seconds`.
pub const DEFAULT_MIN_CALL_SECONDS: u32 = 15;
fn default_min_call_seconds() -> u32 { DEFAULT_MIN_CALL_SECONDS }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind { Orukeet, Whisper }

/// Serialised as the bare integer 2 | 5 | 10 | 30.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "u32", into = "u32")]
pub enum SnapshotInterval { S2 = 2, S5 = 5, S10 = 10, S30 = 30 }

fn default_true() -> bool { true }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Settings {
    pub on_call: OnCall,
    pub record_shortcut: String,
    pub show_menu_bar_timer: bool,
    pub launch_at_login: bool,
    pub snapshots_enabled: bool,
    pub snapshot_interval_s: SnapshotInterval,
    pub snapshot_sensitivity: u8,                 // 1..=5, validated
    /// After a meeting, delete snapshots that show the same thing as the one before them.
    #[serde(default = "default_true")]
    pub snapshot_drop_repeats: bool,
    pub read_speaker_names: bool,
    pub diarize: bool,
    pub engine: EngineKind,
    pub keep_audio: bool,                         // derived: audio_retention != off
    #[serde(default)]
    pub audio_retention: crate::kept_audio::AudioRetention,
    pub storage_location: String,
    pub onboarding_complete: bool,
    pub accessibility_nudge_dismissed: bool,
    #[serde(default = "OnCall::ask")]
    pub on_call_zoom: OnCall,
    #[serde(default = "OnCall::ask")]
    pub on_call_meet: OnCall,
    #[serde(default = "OnCall::ask")]
    pub on_call_slack: OnCall,
    #[serde(default = "default_min_call_seconds")]
    pub min_call_seconds: u32,                    // 0..=600, 0 = keep every call
    #[serde(default)]
    pub calendar_meetings_only: bool,
    #[serde(flatten, skip_serializing_if = "serde_json::Map::is_empty", default)]
    pub extra: serde_json::Map<String, serde_json::Value>,   // unknown fields round-trip; never read
}

// ───────────────────────── groups (revision: meeting groups) ─────────────────────────

pub use crate::groups::{Condition as GroupCondition, GroupRules, GroupSource, MatchMode as GroupMatchMode};

/// A group as the sidebar shows it: the definition plus how many meetings are in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GroupInfo {
    pub id: String,
    pub name: String,
    pub colour_index: u8,
    pub icon: Option<String>,
    pub rules: GroupRules,
    pub meeting_count: u64,
}
/// `list_groups`: groups in sidebar order, and how many meetings are in none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GroupList { pub groups: Vec<GroupInfo>, pub ungrouped: u64 }
/// Result of `apply_group_rules` and of any group edit that re-files meetings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupRulesResult { pub changed: u32 }
pub const EVENT_GROUPS_CHANGED: &str = "groups://changed";
pub type GroupsChangedEvent = GroupList;

// ───────────────────────── 10.2 query responses ─────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingList { pub rows: Vec<MeetingSummary>, pub count: u64, pub bytes: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchResult {
    pub groups: Vec<SearchGroup>,
    pub meetings: u32,
    pub hits: u32,
    /// Present for searches run through the query language (docs/SEARCH.md).
    #[serde(default)]
    pub info: Option<SearchInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordingStateKind { Idle, Detected, Recording, Grace, Processing }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct Streams { pub mic: bool, pub system: bool, pub snapshots: bool, pub names: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RecordingState {
    pub state: RecordingStateKind,
    #[serde(skip_serializing_if = "Option::is_none")] pub call: Option<DetectedCall>,
    #[serde(skip_serializing_if = "Option::is_none")] pub meeting_id: Option<MeetingId>,
    #[serde(skip_serializing_if = "Option::is_none")] pub started_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")] pub grace_ends_at: Option<DateTime<Utc>>,
    pub streams: Streams,
    #[serde(skip_serializing_if = "Option::is_none")] pub problem: Option<Problem>,
    /// State dot while recording.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub health: Option<HealthStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Permissions { pub microphone: bool, pub screen: bool, pub accessibility: bool, pub screen_needs_relaunch: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelInfo {
    pub engine: EngineKind,
    pub name: String,            // "Orukeet v0.1.0" | "Whisper large-v3-turbo"
    pub live: bool,              // true: transcribes while you talk
    pub installed: bool,
    pub bytes: u64,              // installed size, or expected download size
    pub downloadable: bool,      // false in v1 for both
    pub downloading: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExternalModels { pub path: String, pub bytes: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Models {
    pub engines: Vec<ModelInfo>,
    pub speaker_models_installed: bool,
    pub external: Option<ExternalModels>,
    pub active_engine: EngineKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Storage {
    pub location: String,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub snapshots_bytes: u64,
    pub transcripts_bytes: u64,
    pub audio_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpConfig { pub desktop_json: String, pub code_command: String, pub binary_path: String, pub binary_present: bool }

/// Whether Claude Desktop is set up on this Mac and already lists our server (Settings › Connect to Claude).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClaudeDesktopStatus { pub installed: bool, pub connected: bool, pub config_path: String }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpCheck {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub meetings: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")] pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiState {
    pub sidebar_collapsed: bool,
    pub sidebar_width: u32,
    pub list_width: u32,
    pub scope: SidebarScope,
    pub selected_id: Option<MeetingId>,
    pub scroll: std::collections::BTreeMap<String, f64>,
    /// The group the library is narrowed to, if any. Groups revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(flatten, skip_serializing_if = "serde_json::Map::is_empty", default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}
impl Default for UiState {
    fn default() -> Self {
        Self { sidebar_collapsed: false, sidebar_width: 220, list_width: 320, scope: SidebarScope::Week,
               selected_id: None, scroll: Default::default(), group_id: None, extra: Default::default() }
    }
}

// ───────────────────────── 10.2 / 10.3 command arguments ─────────────────────────

#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct ListMeetingsArgs { pub scope: SidebarScope, #[serde(default)] pub group_id: Option<String> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct IdArgs { pub id: MeetingId }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct GetTranscriptArgs { pub id: MeetingId, pub from_ms: Option<u64>, pub to_ms: Option<u64> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SearchArgs { pub query: String, pub scope: SearchScope, pub limit: Option<u32>, #[serde(default)] pub filters: Option<SearchFilters>, #[serde(default)] pub semantic: Option<bool> }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)] #[serde(rename_all = "snake_case")]
pub enum SearchScope { All, Today, Week }      // UI-SPEC: SidebarScope | "all" — identical value set, kept separate for clarity
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct GetRecentSegmentsArgs { pub id: MeetingId, pub limit: u32 }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct MeetingIdArgs { pub meeting_id: MeetingId }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct StartRecordingArgs { pub call_id: Option<CallId> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct CallIdArgs { pub call_id: CallId }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SetTitleArgs { pub id: MeetingId, pub title: Option<String> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct RenameSpeakerArgs { pub id: MeetingId, pub speaker_key: SpeakerKey, pub name: String, pub segment_id: Option<SegmentId>, #[serde(default)] pub segment_ids: Option<Vec<SegmentId>> }   // segment_ids: revision R1
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct CopyTranscriptArgs { pub id: MeetingId, pub for_claude: bool }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct CopyTextArgs { pub text: String }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct CleanSnapshotsArgs { pub dry_run: bool }
/// What `clean_snapshots` removed (or, for a dry run, would remove) across the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotCleanup {
    /// Meetings with at least one repeated snapshot.
    pub meetings: u32,
    /// Repeated snapshots.
    pub frames: u32,
    /// Bytes of their images and thumbnails.
    pub bytes: u64,
    /// Snapshots whose text could not be read, so they were left alone.
    pub unread: u32,
}
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SaveFrameArgs { pub id: MeetingId, pub index: u32 }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct RequestPermissionArgs { pub kind: PermissionKind }   // only Microphone accepted
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct OpenPrivacyPaneArgs { pub kind: PermissionKind }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct DownloadModelArgs { pub engine: EngineKind }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SetActiveEngineArgs { pub engine: EngineKind }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct ShowMainWindowArgs { pub meeting_id: Option<MeetingId> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct ReportIssueArgs { pub code: ProblemCode }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)] #[serde(rename_all = "snake_case")]
pub enum HudAction { Primary, Secondary, Close, Hover, Unhover }   // Hover/Unhover are backend extras (section 1.5.5)
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct HudActionArgs { pub variant: HudVariant, pub action: HudAction }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DeleteResult { pub deleted: bool }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InvokeError { pub code: String, pub message: String }   // `{ code: "screen_permission" }` etc.; Tauri commands return Result<T, InvokeError>

// ───────────────────────── 10.5 events ─────────────────────────

pub const EVENT_CALL_DETECTED: &str = "call://detected";
pub const EVENT_CALL_IGNORED: &str = "call://ignored";
pub const EVENT_CALL_ENDED: &str = "call://ended";
pub const EVENT_RECORDING_STARTED: &str = "recording://started";
pub const EVENT_RECORDING_LEVELS: &str = "recording://levels";
pub const EVENT_RECORDING_GRACE: &str = "recording://grace";
pub const EVENT_RECORDING_GRACE_CANCELLED: &str = "recording://grace_cancelled";
pub const EVENT_RECORDING_RESUMED: &str = "recording://resumed";
pub const EVENT_RECORDING_FINISHED: &str = "recording://finished";
pub const EVENT_TRANSCRIPT_PARTIAL: &str = "transcript://partial";
pub const EVENT_TRANSCRIPT_SEGMENT: &str = "transcript://segment";
pub const EVENT_FRAMES_KEPT: &str = "frames://kept";
pub const EVENT_SPEAKER_ACTIVE: &str = "speaker://active";
pub const EVENT_MEETING_PROCESSING: &str = "meeting://processing";
pub const EVENT_MEETING_SPEAKERS_UPDATED: &str = "meeting://speakers_updated";
pub const EVENT_MEETING_READY: &str = "meeting://ready";
pub const EVENT_MEETING_UPDATED: &str = "meeting://updated";
pub const EVENT_MEETING_DELETED: &str = "meeting://deleted";
pub const EVENT_MEETING_RECOVERED: &str = "meeting://recovered";
pub const EVENT_PROBLEM_RAISED: &str = "problem://raised";
pub const EVENT_PROBLEM_CLEARED: &str = "problem://cleared";
pub const EVENT_HEALTH_CHANGED: &str = "health://changed";
pub const EVENT_HEALTH_NOTICE: &str = "health://notice";
pub const EVENT_PERMISSION_CHANGED: &str = "permission://changed";
pub const EVENT_SETTINGS_CHANGED: &str = "settings://changed";
pub const EVENT_MODELS_PROGRESS: &str = "models://progress";
pub const EVENT_MODELS_FOUND_EXTERNAL: &str = "models://found_external";
pub const EVENT_STORAGE_CHANGED: &str = "storage://changed";
pub const EVENT_SYSTEM_APPEARANCE: &str = "system://appearance";
pub const EVENT_UI_OPEN_MEETING: &str = "ui://open_meeting";
pub const EVENT_UI_FOCUS_SEARCH: &str = "ui://focus_search";
pub const EVENT_UI_TOGGLE_SIDEBAR: &str = "ui://toggle_sidebar";
pub const EVENT_UI_SHOW_SHORTCUTS: &str = "ui://show_shortcuts";
pub const EVENT_HUD_SHOW: &str = "hud://show";
pub const EVENT_HUD_HIDE: &str = "hud://hide";
pub const EVENT_TEST_DONE: &str = "test://done";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockedReason { ScreenPermission }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CallDetectedEvent {
    #[serde(flatten)] pub call: DetectedCall,
    pub while_recording: bool,
    pub can_record: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub blocked_reason: Option<BlockedReason>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct CallIgnoredEvent { pub call_id: CallId }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct CallEndedEvent { pub call_id: CallId }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RecordingStartedEvent {
    pub meeting_id: MeetingId,
    pub started_at: DateTime<Utc>,
    pub app: App,
    #[serde(skip_serializing_if = "Option::is_none")] pub call_id: Option<CallId>,
    pub streams: Streams,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingGraceEvent { pub meeting_id: MeetingId, pub ends_at: DateTime<Utc> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingGraceCancelledEvent { pub meeting_id: MeetingId }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingResumedEvent { pub meeting_id: MeetingId }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingFinishedEvent { pub meeting_id: MeetingId, pub ended_at: DateTime<Utc>, pub duration_ms: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptPartialEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub partial: Partial }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptSegmentEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub segment: Segment }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FramesKeptEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub frame: Frame }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerActiveEvent { pub meeting_id: MeetingId, pub name: Option<String>, pub available: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingProcessingEvent { pub meeting_id: MeetingId, pub stage: ProcessingStage, pub progress: Option<f32> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Relabel { pub segment_id: SegmentId, pub speaker_key: SpeakerKey }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingSpeakersUpdatedEvent { pub meeting_id: MeetingId, pub speakers: Vec<Speaker>, pub relabels: Vec<Relabel> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingReadyEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub summary: MeetingSummary }
pub type MeetingUpdatedEvent = MeetingSummary;
pub type MeetingRecoveredEvent = MeetingSummary;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct MeetingDeletedEvent { pub meeting_id: MeetingId }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProblemRaisedEvent { #[serde(flatten)] pub problem: Problem, #[serde(skip_serializing_if = "Option::is_none")] pub meeting_id: Option<MeetingId> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct ProblemClearedEvent { pub code: ProblemCode }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PermissionChangedEvent { pub kind: PermissionKind, pub granted: bool, pub needs_relaunch: bool }
pub type SettingsChangedEvent = Settings;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelsProgressEvent {
    pub engine: EngineKind,
    pub bytes: u64,
    pub total: u64,
    pub eta_s: Option<u64>,
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct ModelsFoundExternalEvent { pub path: String, pub bytes: u64 }
pub type StorageChangedEvent = Storage;
pub type SystemAppearanceEvent = Appearance;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiOpenMeetingEvent { pub meeting_id: MeetingId, #[serde(skip_serializing_if = "Option::is_none")] pub offset_ms: Option<u64> }

/// UI-SPEC 2.7 variants. Serialised exactly as the frontend's union: camelCase for `newCall`.
/// `Grace` (revision R1): the stop-grace panel of frontend-gaps, serialised `"grace"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HudVariant { Detected, Blocked, Recording, Saved, Problem, NewCall, Grace }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HudShowEvent {
    pub variant: HudVariant,
    #[serde(skip_serializing_if = "Option::is_none")] pub call: Option<DetectedCall>,
    #[serde(skip_serializing_if = "Option::is_none")] pub meeting: Option<MeetingSummary>,
    #[serde(skip_serializing_if = "Option::is_none")] pub problem: Option<Problem>,
    pub auto_dismiss_ms: Option<u64>,
    /// Revision R1: ISO end of the stop grace (variant `grace` only).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub grace_ends_at: Option<DateTime<Utc>>,
    /// Revision R1: overrides the variant's default headline (e.g. "Saved what fit" after a disk-full stop).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub title: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct TestDoneEvent { pub segments: Vec<Segment> }

// ───────────────────────── helpers ─────────────────────────

impl Segment {
    pub fn new(id: SegmentId, offset_ms: u64, duration_ms: u64, source: Source, speaker_key: SpeakerKey, text: String) -> Self {
        Self { id, offset_ms, duration_ms, source, speaker_key, text, is_final: true, asr_text: None }
    }
}

impl TryFrom<u32> for SnapshotInterval {
    type Error = String;
    fn try_from(v: u32) -> Result<Self, String> {
        match v { 2 => Ok(Self::S2), 5 => Ok(Self::S5), 10 => Ok(Self::S10), 30 => Ok(Self::S30), _ => Err(format!("snapshot_interval_s must be 2|5|10|30, got {v}")) }
    }
}
impl From<SnapshotInterval> for u32 { fn from(s: SnapshotInterval) -> u32 { s as u32 } }
impl SnapshotInterval { pub fn as_ms(self) -> u32 { u32::from(self) * 1000 } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn segment_serialises_final() {
        let s = Segment::new(SegmentId::parse("s-000001").unwrap(), 0, 10, Source::System, SpeakerKey::me(), "x".into());
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["final"], true); assert!(v.get("is_final").is_none());
    }
    #[test] fn hud_variant_camel() { assert_eq!(serde_json::to_string(&HudVariant::NewCall).unwrap(), "\"newCall\""); }
    #[test] fn hud_grace_r1() {
        assert_eq!(serde_json::from_str::<HudVariant>("\"grace\"").unwrap(), HudVariant::Grace);
        let ev = HudShowEvent { variant: HudVariant::Grace, call: None, meeting: None, problem: None, auto_dismiss_ms: None, grace_ends_at: Some("2026-01-01T00:00:00Z".parse().unwrap()), title: None };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["variant"], "grace"); assert_eq!(v["grace_ends_at"], "2026-01-01T00:00:00Z"); assert!(v.get("title").is_none());
    }
    #[test] fn snapshot_interval_roundtrip() {
        assert_eq!(serde_json::from_str::<SnapshotInterval>("5").unwrap(), SnapshotInterval::S5);
        assert!(serde_json::from_str::<SnapshotInterval>("7").is_err());
    }
    #[test] fn settings_unknown_fields_roundtrip() {
        let j = r#"{"on_call":"ask","record_shortcut":"Control+Alt+Super+R","show_menu_bar_timer":true,"launch_at_login":true,"snapshots_enabled":true,"snapshot_interval_s":5,"snapshot_sensitivity":3,"read_speaker_names":true,"diarize":true,"engine":"orukeet","keep_audio":false,"storage_location":"/x","onboarding_complete":false,"accessibility_nudge_dismissed":false,"future_field":1}"#;
        let s: Settings = serde_json::from_str(j).unwrap();
        assert_eq!(s.extra["future_field"], 1);
        assert!(serde_json::to_string(&s).unwrap().contains("future_field"));
    }
}
