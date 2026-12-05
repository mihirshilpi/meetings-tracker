/**
 * IPC contract — UI-SPEC §10. Field names are snake_case exactly as the Rust
 * side emits them. All times are ISO 8601 UTC strings or `offset_ms` integers
 * relative to `started_at`. All ids are strings.
 */

/* ───────────────────────── 10.1 Shared types ───────────────────────── */

export type SidebarScope = "all" | "today" | "week";
export type PermissionKind = "microphone" | "screen" | "accessibility";
export type ProcessingStage = "transcribing" | "finalising" | "diarizing" | "indexing";
export type AudioRetention = "off" | "7d" | "30d" | "90d" | "forever";
export type AudioStream = "system" | "mic";

/** One kept audio file; it lives at `<folder_path>/audio/<file>`. */
export interface AudioFileInfo {
  stream: AudioStream;
  file: string;
  duration_ms: number;
  bytes: number;
}

export type PurgeReason = "retention" | "user";

/** Kept audio of a meeting. `files` is empty once the audio has been removed. */
export interface AudioBlock {
  files: AudioFileInfo[];
  codec?: string;
  pinned: boolean;
  purged_at?: string;
  purge_reason?: PurgeReason;
}

/** What a shorter "Keep audio for" setting would remove right away. */
export interface AudioCleanupPreview {
  meetings: number;
  bytes: number;
}

export type ReprocessMode = "speakers" | "transcript";

export interface MeetingSummary {
  id: string;
  title: string | null;
  app: "teams" | "manual" | "zoom" | "meet" | "slack";
  started_at: string;
  ended_at: string | null;
  duration_ms: number;
  participants: string[]; // display order, "Me" last
  frame_count: number;
  recovered: boolean;
  unreadable: boolean;
  processing: ProcessingStage | null;
  /** The group the meeting is in (`GroupInfo.id`), or null. */
  group_id: string | null;
}

/* ───────────────────────── Groups ───────────────────────── */

/** One automatic test of a group. Text matches ignore case; weekdays are 0 = Monday … 6 = Sunday. */
export type GroupCondition =
  | { kind: "title_contains"; text: string }
  | { kind: "participant"; text: string }
  | { kind: "people_count"; min: number | null; max: number | null }
  | { kind: "weekday"; days: number[] }
  | { kind: "app"; app: "teams" | "manual" };

export interface GroupRules {
  match: "any" | "all";
  conditions: GroupCondition[];
}

export interface GroupInfo {
  id: string;
  name: string;
  /** 0..7, see `groupTints`. */
  colour_index: number;
  icon: string | null;
  rules: GroupRules;
  meeting_count: number;
}

export interface GroupList {
  groups: GroupInfo[];
  ungrouped: number;
}

export interface Speaker {
  key: string;
  name: string | null;
  colour_index: number;
  source: "ax" | "diarization" | "user" | "mic";
  segment_count: number;
  speech_ms: number;
}

export interface CalendarStatus {
  authorized: boolean;
  status: string; // "authorized" | "not_determined" | "denied" | "restricted" | "write_only" | "unavailable"
}

export interface CalendarPerson {
  name: string | null;
  email: string | null;
  status: string | null; // "accepted" | "declined" | "tentative" | "pending" | "unknown"
  is_self: boolean;
}

/** The calendar event a meeting was matched to. Invitees are kept apart from `participants` (people seen or heard). */
export interface CalendarLink {
  event_id: string;
  series_id?: string | null; // meetings of one recurring series share it
  event_title: string;
  start: string;
  end: string;
  organizer?: CalendarPerson | null;
  expected_attendees: CalendarPerson[];
  join_kind?: string | null; // "teams" | "zoom" | "meet" | "slack"
  confidence: "confident" | "weak";
  matched_by: string[];
}

export interface MeetingDetail extends MeetingSummary {
  speakers: Speaker[];
  folder_path: string;
  has_audio: boolean;
  /** Capture report; absent from older backends and mocks. */
  health?: HealthReport;
  /** Playable files, pin and removal mark; absent when the meeting never kept audio. */
  audio?: AudioBlock | null;
  /** True when "Restore Previous Transcript" has something to restore. */
  has_backup?: boolean;
  calendar?: CalendarLink | null;
  series_meetings?: number; // other stored meetings of the same recurring series
}

export type HealthSeverity = "green" | "amber" | "red";
export type HealthVerdict = "not_checked" | "complete" | "partial" | "nothing";

export interface HealthGap {
  from_ms: number;
  to_ms: number;
  /** "2 min 10 s not captured (call audio restarted)" */
  label: string;
}

export interface HealthFinding {
  severity: HealthSeverity;
  at_ms: number;
  text: string;
  detail: string | null;
}

export interface HealthReport {
  verdict: HealthVerdict;
  /** Banner line; null when the capture was complete or never checked. */
  summary: string | null;
  gaps: HealthGap[];
  findings: HealthFinding[];
}

/** The state dot of the live recording. */
export interface HealthStatus {
  state: HealthSeverity;
  headline: string | null;
}

export interface HealthChangedEvent extends HealthStatus {
  meeting_id: string;
}

export interface HealthNoticeEvent {
  meeting_id: string;
  severity: HealthSeverity;
  text: string;
  recovered: boolean;
}

export interface Segment {
  id: string;
  offset_ms: number;
  duration_ms: number;
  source: "mic" | "system";
  speaker_key: string;
  text: string;
  final: true;
  /** What the recogniser wrote, present only when `text` was corrected by hand or by the vocabulary. */
  asr_text?: string;
}

export interface Partial {
  source: "mic" | "system";
  speaker_key: string;
  text: string;
}

export interface Frame {
  index: number;
  offset_ms: number;
  path: string;
  thumb_path: string;
  window_title: string | null;
  /** Text read off the snapshot on device; null when it has not been read or shows no text. */
  text: string | null;
  width: number;
  height: number;
}

export interface DetectedCall {
  call_id: string;
  app: MeetingSummary["app"]; // never "manual"
  title: string | null;
  participant_count: number | null;
  detected_at: string;
  in_progress_at_launch: boolean;
}

export interface Levels {
  mic: number; // 0..1
  system: number; // 0..1
  bars: number[]; // 0..1, bars.length === 24
}

export type ProblemCode =
  | "screen_revoked"
  | "mic_revoked"
  | "audio_tap"
  | "frames_sidecar"
  | "disk_low"
  | "disk_full"
  | "model_missing"
  | "diarization_failed"
  | "ax_adapter";

export type StreamKind = "system_audio" | "mic" | "snapshots" | "names";

export interface Problem {
  code: ProblemCode;
  title: string;
  body: string;
  action: { label: string; command: string } | null;
  affects: StreamKind[];
}

export interface Suggestion {
  name: string;
  origin: "this_call" | "recent";
  meetings: number;
}

export interface SearchHit {
  meeting_id: string;
  offset_ms: number;
  speaker: string;
  snippet_html: string;
  kind: "segment" | "title" | "frame";
  /** How the hit was found; meaning-only hits carry no highlighted words. Absent means "keyword". */
  matched?: SearchMatch;
  /** Snapshot file name for frame hits. */
  frame_file?: string | null;
}

export type SearchMatch = "keyword" | "semantic" | "both";

/** A filter the search understood, e.g. `speaker:priya`; `raw` is the query text that produced it. */
export interface SearchChip {
  key: string;
  value: string;
  raw: string;
}

export interface SearchInfo {
  /** Lowercased words to highlight in an opened transcript. */
  terms: string[];
  chips: SearchChip[];
  /** Search by meaning took part in the ranking. */
  semantic: boolean;
  notes: string[];
}

export interface SearchFilters {
  speakers: string[];
  apps: string[];
  groups: string[];
  after: string | null;
  before: string | null;
  kinds: SearchHit["kind"][];
  meeting_id: string | null;
}

export interface SearchFacet {
  value: string;
  meetings: number;
}

export interface SearchFacets {
  speakers: SearchFacet[];
  apps: SearchFacet[];
  groups: SearchFacet[];
  semantic_ready: boolean;
  semantic_pending: number;
}

export interface SearchGroup {
  meeting: MeetingSummary;
  hits: SearchHit[];
  total: number;
}

export interface Appearance {
  accent: string;
  accent_text: string;
  dark: boolean;
  reduce_motion: boolean;
  reduce_transparency: boolean;
  increase_contrast: boolean;
}

/* ───────────────────────── 10.4 Settings object ───────────────────────── */

export interface Settings {
  on_call: "ask" | "always" | "never";
  record_shortcut: string; // "Control+Alt+Super+R"
  show_menu_bar_timer: boolean; // true
  launch_at_login: boolean; // true
  snapshots_enabled: boolean; // true
  snapshot_interval_s: 2 | 5 | 10 | 30; // 5
  snapshot_sensitivity: 1 | 2 | 3 | 4 | 5; // 3
  snapshot_drop_repeats: boolean; // true
  read_speaker_names: boolean; // true
  diarize: boolean; // true
  engine: "orukeet" | "whisper"; // "orukeet"
  keep_audio: boolean; // derived: audio_retention !== "off"
  audio_retention: AudioRetention; // "30d"
  storage_location: string;
  onboarding_complete: boolean;
  accessibility_nudge_dismissed: boolean;
  on_call_zoom: "ask" | "always" | "never"; // "ask"
  on_call_meet: "ask" | "always" | "never"; // "ask"
  on_call_slack: "ask" | "always" | "never"; // "ask"
  min_call_seconds: number; // 15; 0..600, 0 keeps every call
  calendar_meetings_only: boolean; // false
}

/* ───────────────────────── 10.2 Query results ───────────────────────── */

export interface Streams {
  mic: boolean;
  system: boolean;
  snapshots: boolean;
  names: boolean;
}

export type RecordingPhase = "idle" | "detected" | "recording" | "grace" | "processing";

export interface RecordingStateSnapshot {
  state: RecordingPhase;
  call?: DetectedCall;
  meeting_id?: string;
  started_at?: string;
  grace_ends_at?: string;
  streams: Streams;
  problem?: Problem;
  health?: HealthStatus;
}

export interface ListMeetingsResult {
  rows: MeetingSummary[];
  count: number;
  bytes: number;
}

export interface SearchResult {
  groups: SearchGroup[];
  meetings: number;
  hits: number;
  info?: SearchInfo | null;
}

export interface Permissions {
  microphone: boolean;
  screen: boolean;
  accessibility: boolean;
  screen_needs_relaunch: boolean;
}

export type EngineId = Settings["engine"];

export interface ModelInfo {
  engine: EngineId;
  name: string; // "Orukeet v0.1.0"
  version: string;
  bytes: number;
  installed: boolean;
  live: boolean; // transcribes while you talk
  /** False in v1: models come from the OpenWhispr cache, not a download. */
  downloadable: boolean;
  downloading: { bytes: number; total: number; eta_s: number | null } | null;
}

export interface ModelsInfo {
  engines: ModelInfo[];
  speaker_models_installed: boolean;
  external: { path: string; bytes: number } | null;
  active_engine: EngineId;
}

export interface StorageInfo {
  location: string;
  used_bytes: number;
  free_bytes: number;
  snapshots_bytes: number;
  transcripts_bytes: number;
  audio_bytes: number;
}

/** What `clean_snapshots` removed, or with dry_run would remove. */
export interface SnapshotCleanup {
  meetings: number;
  frames: number;
  bytes: number;
  unread: number;
}

export interface McpConfig {
  desktop_json: string;
  code_command: string;
  binary_path: string;
  binary_present: boolean;
}

export interface ClaudeDesktopStatus {
  installed: boolean;
  connected: boolean;
  config_path: string;
}

export interface McpCheck {
  ok: boolean;
  version?: string;
  meetings?: number;
  error?: string;
}

/** Result of `install_mcp` (the JSON line of `meetings-mcp install <client> --json`). */
export interface McpInstall {
  ok: boolean;
  target: McpInstallTarget;
  /** One or two plain sentences for the user. */
  message: string;
  /** The command to run by hand when `ok` is false, or the command that was run. */
  command?: string;
  /** The extension file that was written (Claude Desktop). */
  path?: string;
}

export type McpInstallTarget = "claude-code" | "claude-desktop";

export interface UiState {
  sidebar_collapsed: boolean;
  sidebar_width: number;
  list_width: number;
  scope: SidebarScope;
  selected_id: string | null;
  scroll: Record<string, number>;
  /** The sidebar's selected group, when a group row (not a Library row) is selected. Frontend-owned. */
  group_id?: string | null;
}

/**
 * HUD panel variants (UI-SPEC §2.7) plus "grace": "Call ended · finishing in N s"
 * with Keep Recording, shown during the stop grace (integration addition).
 */
export type HudVariant = "detected" | "blocked" | "recording" | "grace" | "saved" | "problem" | "newCall";

/** "hover" / "unhover" exist on the Rust side for a backend-run dismiss timer; the HUD runs its own timer and never sends them. */
export type HudAction = "primary" | "secondary" | "close" | "hover" | "unhover";

export type ExportKind = "markdown" | "copy_transcript" | "copy_for_claude" | "reveal";

/** `get_app_info` (integration addition): replaces reading tauri.conf.json at build time. */
export interface AppInfo {
  name: string; // "Meetings Tracker"
  version: string; // "0.1.0"
  /** Build identifier shown after the version, e.g. a short commit; null when unknown. */
  build: string | null;
}

/** Settings window panes, addressable by `open_settings { pane }`. */
export type SettingsPaneId = "general" | "recording" | "transcription" | "vocabulary" | "export" | "storage" | "permissions" | "connect" | "live" | "about";

/* ───────────────────────── 10.2 / 10.3 Command map ───────────────────────── */

/** `Partial` above is the recogniser's unfinalised text (spec name); this is TS's utility under another name. */
export type PartialOf<T> = { [K in keyof T]?: T[K] };

/** Every `invoke` command: `args` and `result`. `void` args means no payload. */
export interface Commands {
  // Queries
  list_meetings: { args: { scope: SidebarScope; group_id?: string }; result: ListMeetingsResult };
  list_groups: { args: void; result: GroupList };
  get_meeting: { args: { id: string }; result: MeetingDetail };
  get_transcript: { args: { id: string; from_ms?: number; to_ms?: number }; result: Segment[] };
  get_frames: { args: { id: string }; result: Frame[] };
  search: { args: { query: string; scope: SidebarScope | "all"; limit?: number; filters?: PartialOf<SearchFilters>; semantic?: boolean }; result: SearchResult };
  search_facets: { args: void; result: SearchFacets };
  get_recording_state: { args: void; result: RecordingStateSnapshot };
  get_recent_segments: { args: { id: string; limit: number }; result: Segment[] };
  get_suggestions: { args: { meeting_id: string }; result: Suggestion[] };
  get_settings: { args: void; result: Settings };
  get_permissions: { args: void; result: Permissions };
  get_models: { args: void; result: ModelsInfo };
  get_storage: { args: void; result: StorageInfo };
  clean_snapshots: { args: { dry_run: boolean }; result: SnapshotCleanup };
  get_mcp_config: { args: void; result: McpConfig };
  check_mcp: { args: void; result: McpCheck };
  get_appearance: { args: void; result: Appearance };
  get_ui_state: { args: void; result: UiState };

  // Commands
  start_recording: { args: { call_id?: string }; result: void };
  stop_recording: { args: void; result: void };
  keep_recording: { args: void; result: void };
  ignore_call: { args: { call_id: string }; result: void };
  switch_recording: { args: { call_id: string }; result: void };
  set_title: { args: { id: string; title: string | null }; result: void };
  /** `segment_ids` (integration addition) renames one transcript group in one call; `segment_id` is the single-segment form. */
  rename_speaker: { args: { id: string; speaker_key: string; name: string; segment_id?: string; segment_ids?: string[] }; result: void };
  rerun_diarization: { args: { id: string }; result: void };
  /** Keep (or stop keeping) this meeting's audio past the retention period. */
  set_audio_pinned: { args: { id: string; pinned: boolean }; result: MeetingDetail };
  delete_meeting_audio: { args: { id: string }; result: MeetingDetail };
  preview_audio_cleanup: { args: { retention: AudioRetention }; result: AudioCleanupPreview };
  /** Asks (native sheet) before a shorter setting removes audio already on disk; true = go ahead and save it. */
  confirm_audio_cleanup: { args: { retention: AudioRetention }; result: boolean };
  /** Runs speaker detection, or the whole transcription, again from the kept audio. The old transcript is backed up first. */
  reprocess_meeting: { args: { id: string; mode: ReprocessMode }; result: void };
  /** Puts the most recent backed-up transcript back; false when there is none. */
  restore_previous_transcript: { args: { id: string }; result: boolean };
  delete_meeting: { args: { id: string }; result: { deleted: boolean } };
  export_markdown: { args: { id: string }; result: void };
  copy_transcript: { args: { id: string; for_claude: boolean }; result: void };
  copy_text: { args: { text: string }; result: void };
  reveal_in_finder: { args: { id: string }; result: void };
  /** Integration addition: reveal an arbitrary path (Storage › Show in Finder for the storage folder). */
  reveal_path: { args: { path: string }; result: void };
  save_frame: { args: { id: string; index: number }; result: string };
  set_settings: { args: PartialOf<Settings>; result: void };
  request_permission: { args: { kind: PermissionKind }; result: void };
  open_privacy_pane: { args: { kind: PermissionKind }; result: void };
  relaunch: { args: void; result: void };
  link_external_models: { args: void; result: void };
  copy_external_models: { args: void; result: void };
  /** Integration addition: stops a running copy; `models://progress` follows with `done: true, error: "cancelled"`. */
  cancel_copy_external_models: { args: void; result: void };
  download_model: { args: { engine: EngineId }; result: void };
  cancel_download: { args: { engine: EngineId }; result: void };
  set_active_engine: { args: { engine: EngineId }; result: void };
  choose_storage_location: { args: void; result: string | null };
  set_ui_state: { args: PartialOf<UiState>; result: void };
  subscribe_levels: { args: void; result: void };
  unsubscribe_levels: { args: void; result: void };
  show_main_window: { args: { meeting_id?: string }; result: void };
  hud_action: { args: { variant: HudVariant; action: HudAction }; result: void };
  start_test_recording: { args: void; result: void };
  report_issue: { args: { code: string }; result: void };
  open_logs: { args: void; result: void };

  // Groups
  create_group: { args: { name: string; colour_index?: number; icon?: string; rules?: GroupRules }; result: GroupInfo };
  /** Only the given fields change; an empty `icon` clears it. New rules re-file the library. */
  update_group: { args: { id: string; name?: string; colour_index?: number; icon?: string; rules?: GroupRules }; result: GroupInfo };
  delete_group: { args: { id: string }; result: { deleted: boolean } };
  reorder_groups: { args: { ids: string[] }; result: GroupList };
  /** `group_id: null` removes the meeting from its group. A choice made here is never changed by rules. */
  set_meeting_group: { args: { id: string; group_id: string | null }; result: void };
  apply_group_rules: { args: void; result: { changed: number } };
  add_starter_groups: { args: void; result: GroupList };

  // Integration additions (see docs/integration/frontend-gaps.md › Backend needs)
  /** Copies meetings-mcp back from the bundle resources; returns the refreshed config. */
  reinstall_mcp: { args: void; result: McpConfig };
  get_claude_desktop_status: { args: void; result: ClaudeDesktopStatus };
  connect_claude_desktop: { args: void; result: ClaudeDesktopStatus };
  /** One-click connect: registers with Claude Code, or builds the Claude Desktop extension and opens it. */
  install_mcp: { args: { target: McpInstallTarget }; result: McpInstall };
  get_app_info: { args: void; result: AppInfo };
  /** Calendar access as macOS has it now; never prompts. */
  calendar_status: { args: void; result: CalendarStatus };
  /** Shows the system's calendar prompt once; afterwards only reports the status. */
  request_calendar_access: { args: void; result: CalendarStatus };
  open_calendar_privacy_pane: { args: void; result: void };
  /** Shows (or focuses) the Settings window, optionally on a pane. Replaces the old `mt:open-settings` DOM event. */
  open_settings: { args: { pane?: SettingsPaneId }; result: void };
  /** Shows the onboarding window ("Set Up Again…"). */
  open_onboarding: { args: void; result: void };
  /** Closes the onboarding window and shows the main window. Replaces the `mt:close-onboarding` DOM event. */
  close_onboarding: { args: void; result: void };

  // Transcript editing and marks. Refused (`not_found` / `io`) while the meeting is live or processing.
  edit_segment_text: { args: { id: string; segment_id: string; text: string }; result: Segment };
  revert_segment_text: { args: { id: string; segment_id: string }; result: Segment };
  delete_segments: { args: { id: string; segment_ids: string[] }; result: void };
  list_marks: { args: { id: string }; result: Mark[] };
  /** Without `offset_ms`, marks the current moment of the live recording (null when nothing is recording). */
  add_mark: { args: { id: string; offset_ms?: number; note?: string }; result: Mark | null };
  set_mark_note: { args: { id: string; mark_id: string; note: string | null }; result: Mark };
  delete_mark: { args: { id: string; mark_id: string }; result: void };
  // Vocabulary
  get_vocabulary: { args: void; result: VocabularyView };
  set_vocabulary: { args: { terms: Term[] }; result: VocabularyView };
  dismiss_vocabulary_suggestion: { args: { from: string; term: string }; result: VocabularyView };
  apply_vocabulary_to_past: { args: void; result: VocabularyApplied };
  // People
  list_people: { args: void; result: PersonSummary[] };
  get_person: { args: { id: string }; result: PersonDetail };
  get_person_lines: { args: { id: string; query?: string; limit?: number; offset?: number }; result: PersonLines };
  add_person: { args: { name: string }; result: Person };
  update_person: { args: { id: string; name?: string; aliases?: string[]; hidden?: boolean }; result: Person };
  merge_people: { args: { into: string; from: string }; result: Person };
  remove_person: { args: { id: string }; result: void };
  // Automation: mark shortcut, auto-export, meeting-ended hook
  get_automation: { args: void; result: Automation };
  set_automation: { args: PartialOf<Automation>; result: Automation };
  choose_export_folder: { args: void; result: string | null };
  /** Exports one meeting with the auto-export settings; the path written, or null when no folder is set. */
  export_now: { args: { id: string }; result: string | null };
  export_all: { args: void; result: ExportAllResult };
  /** Runs the hook against the newest meeting. */
  test_meeting_hook: { args: void; result: HookTestResult };
}

export type CommandName = keyof Commands;
export type CommandArgs<K extends CommandName> = Commands[K]["args"];
export type CommandResult<K extends CommandName> = Commands[K]["result"];

/** Error shape rejected by `start_recording` when Screen Recording is off. */
export interface IpcError {
  code: "screen_permission" | "not_found" | "io" | "unknown";
  message?: string;
}

/* ───────────── Editing, marks, vocabulary, people, automation (mt_core::ipc_ext) ───────────── */

export interface Mark {
  id: string;
  offset_ms: number;
  note?: string;
  created_at: string;
}

export interface Term {
  term: string;
  sounds_like: string[];
  enabled: boolean;
  source: "user" | "person";
}

export interface TermSuggestion {
  term: string;
  sounds_like: string[];
  count: number;
}

export interface VocabularyView {
  terms: Term[];
  suggestions: TermSuggestion[];
  /** False when the Mac has no word list, so only exact "sounds like" spellings are corrected. */
  near_miss: boolean;
}

export interface VocabularyApplied {
  meetings: number;
  lines: number;
}

export interface Person {
  id: string;
  name: string;
  aliases: string[];
  hidden: boolean;
  manual: boolean;
  created_at: string;
}

export interface PersonSummary extends Person {
  meetings: number;
  lines: number;
  speech_ms: number;
  last_meeting_at: string | null;
}

export interface PersonMeeting {
  meeting: MeetingSummary;
  lines: number;
  speech_ms: number;
}

/** A person's page: the summary plus every meeting they spoke in, newest first. */
export interface PersonDetail extends PersonSummary {
  history: PersonMeeting[];
}

export interface PersonLine {
  meeting_id: string;
  meeting_title: string | null;
  meeting_started_at: string;
  segment_id: string;
  offset_ms: number;
  text: string;
}

export interface PersonLines {
  lines: PersonLine[];
  total: number;
}

export interface Automation {
  mark_shortcut: string;
  auto_export_enabled: boolean;
  auto_export_dir: string;
  auto_export_format: "markdown" | "json" | "both";
  auto_export_template: string;
  auto_export_frames: boolean;
  meeting_ended_command: string;
  meeting_ended_webhook: string;
}

export interface ExportAllResult {
  exported: number;
  failed: number;
}

export interface HookOutcome {
  ok: boolean;
  detail: string;
  output: string;
}

export interface HookTestResult {
  meeting_id: string;
  command: HookOutcome | null;
  webhook: HookOutcome | null;
}

/* ───────────────────────── 10.5 Events ───────────────────────── */

export interface CallDetectedEvent extends DetectedCall {
  while_recording: boolean;
  can_record: boolean;
  blocked_reason?: "screen_permission";
}

export interface RecordingStartedEvent {
  meeting_id: string;
  started_at: string;
  app: "teams" | "manual";
  call_id?: string;
  streams: Streams;
}

export interface RecordingGraceEvent {
  meeting_id: string;
  ends_at: string;
}

export interface RecordingFinishedEvent {
  meeting_id: string;
  ended_at: string;
  duration_ms: number;
}

export type TranscriptPartialEvent = { meeting_id: string } & Partial;
export type TranscriptSegmentEvent = { meeting_id: string } & Segment;
export type FrameKeptEvent = { meeting_id: string } & Frame;

export interface SpeakerActiveEvent {
  meeting_id: string;
  name: string | null;
  available: boolean;
}

export interface MeetingProcessingEvent {
  meeting_id: string;
  stage: ProcessingStage;
  progress: number | null;
}

export interface SpeakersUpdatedEvent {
  meeting_id: string;
  speakers: Speaker[];
  relabels: { segment_id: string; speaker_key: string }[];
}

export type MeetingReadyEvent = { meeting_id: string } & MeetingSummary;

export type ProblemRaisedEvent = Problem & { meeting_id?: string };

export interface PermissionChangedEvent {
  kind: PermissionKind;
  granted: boolean;
  needs_relaunch: boolean;
}

export interface ModelsProgressEvent {
  engine: EngineId;
  bytes: number;
  total: number;
  eta_s: number | null;
  done: boolean;
  error?: string;
}

export interface OpenMeetingEvent {
  meeting_id: string;
  offset_ms?: number;
}

export interface HudShowEvent {
  variant: HudVariant;
  call?: DetectedCall;
  meeting?: MeetingSummary;
  problem?: Problem;
  /** variant "grace" only: ISO instant the stop grace elapses. */
  grace_ends_at?: string;
  /** Optional heading override sent by the backend (e.g. "Saved what fit"). */
  title?: string;
  auto_dismiss_ms: number | null;
}

/** Every `listen` event and its payload. `void` means an empty payload. */
export interface Events {
  "call://detected": CallDetectedEvent;
  "call://ignored": { call_id: string };
  "call://ended": { call_id: string };
  "recording://started": RecordingStartedEvent;
  "recording://levels": Levels;
  "recording://grace": RecordingGraceEvent;
  "recording://grace_cancelled": { meeting_id: string };
  "recording://resumed": { meeting_id: string };
  "recording://finished": RecordingFinishedEvent;
  "transcript://partial": TranscriptPartialEvent;
  "transcript://segment": TranscriptSegmentEvent;
  "frames://kept": FrameKeptEvent;
  "speaker://active": SpeakerActiveEvent;
  "meeting://processing": MeetingProcessingEvent;
  "meeting://speakers_updated": SpeakersUpdatedEvent;
  "meeting://ready": MeetingReadyEvent;
  "meeting://updated": MeetingSummary;
  "meeting://deleted": { meeting_id: string };
  "meeting://recovered": MeetingSummary;
  /** Groups, their order or their counts changed; meeting rows may have moved between groups. */
  "groups://changed": GroupList;
  "problem://raised": ProblemRaisedEvent;
  "problem://cleared": { code: ProblemCode };
  "permission://changed": PermissionChangedEvent;
  "settings://changed": Settings;
  "models://progress": ModelsProgressEvent;
  "models://found_external": { path: string; bytes: number };
  "storage://changed": StorageInfo;
  "system://appearance": Appearance;
  "ui://open_meeting": OpenMeetingEvent;
  "ui://focus_search": void;
  "ui://toggle_sidebar": void;
  "ui://show_shortcuts": void;
  "hud://show": HudShowEvent;
  "hud://hide": void;
  "test://done": { segments: Segment[] };
  "meeting://transcript_edited": { meeting_id: string; segments: Segment[]; deleted: string[] };
  "meeting://marks_changed": { meeting_id: string; marks: Mark[] };
  "meeting://mark_added": { meeting_id: string } & Mark;
  "vocabulary://changed": void;
  "people://changed": void;
  "automation://changed": Automation;
  "automation://problem": { meeting_id: string; step: string; message: string };
}

export type EventName = keyof Events;
export type EventPayload<E extends EventName> = Events[E];
export type EventHandler<E extends EventName> = (payload: EventPayload<E>) => void;
export type Unsubscribe = () => void;

/** The transport both backends implement. */
export interface Backend {
  readonly kind: "tauri" | "mock";
  invoke<K extends CommandName>(command: K, args: CommandArgs<K>): Promise<CommandResult<K>>;
  listen<E extends EventName>(event: E, handler: EventHandler<E>): Unsubscribe;
  /** Turns a backend file path (`Frame.path`, `Frame.thumb_path`) into a URL an <img> can load. */
  assetUrl(path: string): string;
}
