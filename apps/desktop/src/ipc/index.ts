/**
 * Typed IPC surface for the whole frontend. Import from "@/ipc" (or relative
 * "../ipc") — never call Tauri `invoke` / `listen` directly in a screen.
 *
 * Backend selection happens once, at module load: Tauri when the webview
 * exposes `window.__TAURI_INTERNALS__`, otherwise the in-memory mock so the
 * app runs in a plain browser (`npm run dev`).
 */
import type {
  AppInfo,
  AudioCleanupPreview,
  AudioRetention,
  CalendarStatus,
  Appearance,
  Automation,
  Backend,
  CommandArgs,
  CommandName,
  CommandResult,
  EngineId,
  EventHandler,
  EventName,
  ExportAllResult,
  ExportKind,
  Frame,
  GroupInfo,
  GroupList,
  GroupRules,
  HudAction,
  HookTestResult,
  HudVariant,
  ListMeetingsResult,
  ClaudeDesktopStatus,
  Mark,
  McpCheck,
  McpConfig,
  McpInstall,
  McpInstallTarget,
  MeetingDetail,
  ModelsInfo,
  PermissionKind,
  Permissions,
  Person,
  PersonDetail,
  PersonLines,
  PersonSummary,
  RecordingStateSnapshot,
  ReprocessMode,
  SearchFacets,
  SearchResult,
  Segment,
  Settings,
  SettingsPaneId,
  SidebarScope,
  SnapshotCleanup,
  StorageInfo,
  Suggestion,
  Term,
  UiState,
  Unsubscribe,
  VocabularyApplied,
  VocabularyView,
} from "./types";
import { createTauriBackend } from "./tauri";
import { createMockBackend } from "./mock";

export * from "./types";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && window.__TAURI_INTERNALS__ !== undefined;
}

let backend: Backend | null = null;

/** The active transport. Resolved lazily so tests can swap it before first use. */
export function getBackend(): Backend {
  if (backend === null) backend = isTauri() ? createTauriBackend() : createMockBackend();
  return backend;
}

export function setBackend(next: Backend): void {
  backend = next;
}

/** Raw typed invoke; prefer the named functions below. */
export function invoke<K extends CommandName>(command: K, args: CommandArgs<K>): Promise<CommandResult<K>> {
  return getBackend().invoke(command, args);
}

/** Typed listen. Returns a synchronous unsubscribe. */
export function subscribe<E extends EventName>(event: E, handler: EventHandler<E>): Unsubscribe {
  return getBackend().listen(event, handler);
}

/** URL for a frame image. Use for `<img src>` on `Frame.path` / `Frame.thumb_path`. */
export function assetUrl(path: string): string {
  return getBackend().assetUrl(path);
}

/* ───────────── Queries (UI-SPEC 10.2) ───────────── */

export const listMeetings = (scope: SidebarScope, groupId?: string | null): Promise<ListMeetingsResult> =>
  invoke("list_meetings", groupId ? { scope, group_id: groupId } : { scope });
export const listGroups = (): Promise<GroupList> => invoke("list_groups", undefined);
export const getMeeting = (id: string): Promise<MeetingDetail> => invoke("get_meeting", { id });
export const getTranscript = (id: string, range?: { from_ms?: number; to_ms?: number }): Promise<Segment[]> =>
  invoke("get_transcript", { id, ...range });
export const getFrames = (id: string): Promise<Frame[]> => invoke("get_frames", { id });
export const search = (query: string, scope: SidebarScope | "all", limit = 50): Promise<SearchResult> =>
  invoke("search", { query, scope, limit });
export const searchFacets = (): Promise<SearchFacets> => invoke("search_facets", undefined);
export const getRecordingState = (): Promise<RecordingStateSnapshot> => invoke("get_recording_state", undefined);
export const getRecentSegments = (id: string, limit = 2): Promise<Segment[]> =>
  invoke("get_recent_segments", { id, limit });
export const getSuggestions = (meetingId: string): Promise<Suggestion[]> =>
  invoke("get_suggestions", { meeting_id: meetingId });
export const getSettings = (): Promise<Settings> => invoke("get_settings", undefined);
export const getPermissions = (): Promise<Permissions> => invoke("get_permissions", undefined);
export const getModels = (): Promise<ModelsInfo> => invoke("get_models", undefined);
export const getStorage = (): Promise<StorageInfo> => invoke("get_storage", undefined);
export const cleanSnapshots = (dryRun: boolean): Promise<SnapshotCleanup> => invoke("clean_snapshots", { dry_run: dryRun });
export const getMcpConfig = (): Promise<McpConfig> => invoke("get_mcp_config", undefined);
export const checkMcp = (): Promise<McpCheck> => invoke("check_mcp", undefined);
export const getAppearance = (): Promise<Appearance> => invoke("get_appearance", undefined);
export const getUiState = (): Promise<UiState> => invoke("get_ui_state", undefined);

/* ───────────── Commands (UI-SPEC 10.3) ───────────── */

export const startRecording = (callId?: string): Promise<void> =>
  invoke("start_recording", callId === undefined ? {} : { call_id: callId });
export const stopRecording = (): Promise<void> => invoke("stop_recording", undefined);
export const keepRecording = (): Promise<void> => invoke("keep_recording", undefined);
export const ignoreCall = (callId: string): Promise<void> => invoke("ignore_call", { call_id: callId });
export const switchRecording = (callId: string): Promise<void> => invoke("switch_recording", { call_id: callId });
export const setTitle = (id: string, title: string | null): Promise<void> => invoke("set_title", { id, title });
/**
 * Renames a speaker cluster, or only some segments of it: pass one segment id
 * (`segment_id`) or several (`segment_ids`, one transcript group in one call).
 */
export const renameSpeaker = (id: string, speakerKey: string, name: string, segments?: string | readonly string[]): Promise<void> => {
  const scope =
    segments === undefined ? {} : typeof segments === "string" ? { segment_id: segments } : segments.length === 1 ? { segment_id: segments[0] as string } : { segment_ids: [...segments] };
  return invoke("rename_speaker", { id, speaker_key: speakerKey, name, ...scope });
};
export const rerunDiarization = (id: string): Promise<void> => invoke("rerun_diarization", { id });
export const setAudioPinned = (id: string, pinned: boolean): Promise<MeetingDetail> => invoke("set_audio_pinned", { id, pinned });
export const deleteMeetingAudio = (id: string): Promise<MeetingDetail> => invoke("delete_meeting_audio", { id });
export const previewAudioCleanup = (retention: AudioRetention): Promise<AudioCleanupPreview> =>
  invoke("preview_audio_cleanup", { retention });
export const confirmAudioCleanup = (retention: AudioRetention): Promise<boolean> => invoke("confirm_audio_cleanup", { retention });
export const reprocessMeeting = (id: string, mode: ReprocessMode): Promise<void> => invoke("reprocess_meeting", { id, mode });
export const restorePreviousTranscript = (id: string): Promise<boolean> => invoke("restore_previous_transcript", { id });
export const deleteMeeting = (id: string): Promise<{ deleted: boolean }> => invoke("delete_meeting", { id });
export const createGroup = (group: { name: string; colour_index?: number; icon?: string; rules?: GroupRules }): Promise<GroupInfo> =>
  invoke("create_group", group);
export const updateGroup = (id: string, patch: { name?: string; colour_index?: number; icon?: string; rules?: GroupRules }): Promise<GroupInfo> =>
  invoke("update_group", { id, ...patch });
export const deleteGroup = (id: string): Promise<{ deleted: boolean }> => invoke("delete_group", { id });
export const reorderGroups = (ids: string[]): Promise<GroupList> => invoke("reorder_groups", { ids });
export const setMeetingGroup = (id: string, groupId: string | null): Promise<void> => invoke("set_meeting_group", { id, group_id: groupId });
export const applyGroupRules = (): Promise<{ changed: number }> => invoke("apply_group_rules", undefined);
export const addStarterGroups = (): Promise<GroupList> => invoke("add_starter_groups", undefined);
export const exportMarkdown = (id: string): Promise<void> => invoke("export_markdown", { id });
export const copyTranscript = (id: string, forClaude: boolean): Promise<void> =>
  invoke("copy_transcript", { id, for_claude: forClaude });
export const copyText = (text: string): Promise<void> => invoke("copy_text", { text });
export const revealInFinder = (id: string): Promise<void> => invoke("reveal_in_finder", { id });
export const revealPath = (path: string): Promise<void> => invoke("reveal_path", { path });
export const saveFrame = (id: string, index: number): Promise<string> => invoke("save_frame", { id, index });
export const setSettings = (patch: Partial<Settings>): Promise<void> => invoke("set_settings", patch);
export const requestPermission = (kind: PermissionKind): Promise<void> => invoke("request_permission", { kind });
export const openPrivacyPane = (kind: PermissionKind): Promise<void> => invoke("open_privacy_pane", { kind });
export const relaunch = (): Promise<void> => invoke("relaunch", undefined);
export const linkExternalModels = (): Promise<void> => invoke("link_external_models", undefined);
export const copyExternalModels = (): Promise<void> => invoke("copy_external_models", undefined);
export const cancelCopyExternalModels = (): Promise<void> => invoke("cancel_copy_external_models", undefined);
export const downloadModel = (engine: EngineId): Promise<void> => invoke("download_model", { engine });
export const cancelDownload = (engine: EngineId): Promise<void> => invoke("cancel_download", { engine });
export const setActiveEngine = (engine: EngineId): Promise<void> => invoke("set_active_engine", { engine });
export const chooseStorageLocation = (): Promise<string | null> => invoke("choose_storage_location", undefined);
export const setUiState = (patch: Partial<UiState>): Promise<void> => invoke("set_ui_state", patch);
export const subscribeLevels = (): Promise<void> => invoke("subscribe_levels", undefined);
export const unsubscribeLevels = (): Promise<void> => invoke("unsubscribe_levels", undefined);
export const showMainWindow = (meetingId?: string): Promise<void> =>
  invoke("show_main_window", meetingId === undefined ? {} : { meeting_id: meetingId });
export const hudAction = (variant: HudVariant, action: HudAction): Promise<void> =>
  invoke("hud_action", { variant, action });
export const startTestRecording = (): Promise<void> => invoke("start_test_recording", undefined);
export const reportIssue = (code: string): Promise<void> => invoke("report_issue", { code });
export const openLogs = (): Promise<void> => invoke("open_logs", undefined);
export const reinstallMcp = (): Promise<McpConfig> => invoke("reinstall_mcp", undefined);
export const getClaudeDesktopStatus = (): Promise<ClaudeDesktopStatus> => invoke("get_claude_desktop_status", undefined);
export const connectClaudeDesktop = (): Promise<ClaudeDesktopStatus> => invoke("connect_claude_desktop", undefined);
export const installMcp = (target: McpInstallTarget): Promise<McpInstall> => invoke("install_mcp", { target });
export const getAppInfo = (): Promise<AppInfo> => invoke("get_app_info", undefined);
export const calendarStatus = (): Promise<CalendarStatus> => invoke("calendar_status", undefined);
export const openCalendarPrivacyPane = (): Promise<void> => invoke("open_calendar_privacy_pane", undefined);
export const requestCalendarAccess = (): Promise<CalendarStatus> => invoke("request_calendar_access", undefined);
export const openSettings = (pane?: SettingsPaneId): Promise<void> => invoke("open_settings", pane === undefined ? {} : { pane });
export const openOnboarding = (): Promise<void> => invoke("open_onboarding", undefined);
export const closeOnboarding = (): Promise<void> => invoke("close_onboarding", undefined);

/* ───────────── Transcript editing and marks ───────────── */

export const editSegmentText = (id: string, segmentId: string, text: string): Promise<Segment> =>
  invoke("edit_segment_text", { id, segment_id: segmentId, text });
export const revertSegmentText = (id: string, segmentId: string): Promise<Segment> =>
  invoke("revert_segment_text", { id, segment_id: segmentId });
export const deleteSegments = (id: string, segmentIds: readonly string[]): Promise<void> =>
  invoke("delete_segments", { id, segment_ids: [...segmentIds] });
export const listMarks = (id: string): Promise<Mark[]> => invoke("list_marks", { id });
/** Without `offsetMs`, marks the current moment of the live recording. */
export const addMark = (id: string, offsetMs?: number, note?: string): Promise<Mark | null> =>
  invoke("add_mark", { id, ...(offsetMs === undefined ? {} : { offset_ms: Math.round(offsetMs) }), ...(note ? { note } : {}) });
export const setMarkNote = (id: string, markId: string, note: string | null): Promise<Mark> =>
  invoke("set_mark_note", { id, mark_id: markId, note });
export const deleteMark = (id: string, markId: string): Promise<void> => invoke("delete_mark", { id, mark_id: markId });

/* ───────────── Vocabulary ───────────── */

export const getVocabulary = (): Promise<VocabularyView> => invoke("get_vocabulary", undefined);
export const setVocabulary = (terms: Term[]): Promise<VocabularyView> => invoke("set_vocabulary", { terms });
export const dismissVocabularySuggestion = (from: string, term: string): Promise<VocabularyView> =>
  invoke("dismiss_vocabulary_suggestion", { from, term });
export const applyVocabularyToPast = (): Promise<VocabularyApplied> => invoke("apply_vocabulary_to_past", undefined);

/* ───────────── People ───────────── */

export const listPeople = (): Promise<PersonSummary[]> => invoke("list_people", undefined);
export const getPerson = (id: string): Promise<PersonDetail> => invoke("get_person", { id });
export const getPersonLines = (id: string, query?: string, limit = 100, offset = 0): Promise<PersonLines> =>
  invoke("get_person_lines", { id, ...(query ? { query } : {}), limit, offset });
export const addPerson = (name: string): Promise<Person> => invoke("add_person", { name });
export const updatePerson = (id: string, patch: { name?: string; aliases?: string[]; hidden?: boolean }): Promise<Person> =>
  invoke("update_person", { id, ...patch });
export const mergePeople = (into: string, from: string): Promise<Person> => invoke("merge_people", { into, from });
export const removePerson = (id: string): Promise<void> => invoke("remove_person", { id });

/* ───────────── Automation: mark shortcut, auto-export, meeting-ended hook ───────────── */

export const getAutomation = (): Promise<Automation> => invoke("get_automation", undefined);
export const setAutomation = (patch: Partial<Automation>): Promise<Automation> => invoke("set_automation", patch);
export const chooseExportFolder = (): Promise<string | null> => invoke("choose_export_folder", undefined);
export const exportNow = (id: string): Promise<string | null> => invoke("export_now", { id });
export const exportAll = (): Promise<ExportAllResult> => invoke("export_all", undefined);
export const testMeetingHook = (): Promise<HookTestResult> => invoke("test_meeting_hook", undefined);

/** Convenience for the detail toolbar's ⤓ menu. */
export function runExport(id: string, kind: ExportKind): Promise<void> {
  switch (kind) {
    case "markdown":
      return exportMarkdown(id);
    case "copy_transcript":
      return copyTranscript(id, false);
    case "copy_for_claude":
      return copyTranscript(id, true);
    case "reveal":
      return revealInFinder(id);
  }
}

/** Debounced `set_ui_state` (UI-SPEC 10.3: 500 ms). */
let uiStateTimer: ReturnType<typeof setTimeout> | null = null;
let uiStatePending: Partial<UiState> = {};
export function persistUiState(patch: Partial<UiState>): void {
  const scroll = patch.scroll || uiStatePending.scroll ? { ...uiStatePending.scroll, ...patch.scroll } : undefined;
  uiStatePending = { ...uiStatePending, ...patch, ...(scroll ? { scroll } : {}) };
  if (uiStateTimer !== null) clearTimeout(uiStateTimer);
  uiStateTimer = setTimeout(() => {
    const p = uiStatePending;
    uiStatePending = {};
    uiStateTimer = null;
    void setUiState(p);
  }, 500);
}
