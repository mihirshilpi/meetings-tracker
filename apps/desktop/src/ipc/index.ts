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
  Appearance,
  Backend,
  CommandArgs,
  CommandName,
  CommandResult,
  EngineId,
  EventHandler,
  EventName,
  ExportKind,
  Frame,
  GroupInfo,
  GroupList,
  GroupRules,
  HudAction,
  HudVariant,
  ListMeetingsResult,
  McpCheck,
  McpConfig,
  MeetingDetail,
  ModelsInfo,
  PermissionKind,
  Permissions,
  RecordingStateSnapshot,
  SearchResult,
  Segment,
  Settings,
  SettingsPaneId,
  SidebarScope,
  StorageInfo,
  Suggestion,
  UiState,
  Unsubscribe,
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
export const getRecordingState = (): Promise<RecordingStateSnapshot> => invoke("get_recording_state", undefined);
export const getRecentSegments = (id: string, limit = 2): Promise<Segment[]> =>
  invoke("get_recent_segments", { id, limit });
export const getSuggestions = (meetingId: string): Promise<Suggestion[]> =>
  invoke("get_suggestions", { meeting_id: meetingId });
export const getSettings = (): Promise<Settings> => invoke("get_settings", undefined);
export const getPermissions = (): Promise<Permissions> => invoke("get_permissions", undefined);
export const getModels = (): Promise<ModelsInfo> => invoke("get_models", undefined);
export const getStorage = (): Promise<StorageInfo> => invoke("get_storage", undefined);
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
export const getAppInfo = (): Promise<AppInfo> => invoke("get_app_info", undefined);
export const openSettings = (pane?: SettingsPaneId): Promise<void> => invoke("open_settings", pane === undefined ? {} : { pane });
export const openOnboarding = (): Promise<void> => invoke("open_onboarding", undefined);
export const closeOnboarding = (): Promise<void> => invoke("close_onboarding", undefined);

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
