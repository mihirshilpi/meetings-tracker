/**
 * Application store — a small typed external store consumed through React
 * context + `useSyncExternalStore` (see hooks.ts / StoreProvider.tsx).
 *
 * It owns everything shared between columns and windows: library rows,
 * selection and scope, search, the recording state machine, per-meeting data
 * (detail, segments, frames, partial) including the live meeting's growing
 * buffer, `playhead_ms` per meeting, settings, permissions, appearance and the
 * problem list. It subscribes to every IPC event and reconciles per UI-SPEC
 * §10.5: subscribe first, then `get_recording_state`; events are idempotent by
 * `meeting_id` / `segment.id` / `frame.index`; `transcript://segment` for an
 * unknown meeting is ignored unless that meeting is the live one.
 *
 * Levels (`recording://levels`, 20 Hz) deliberately bypass the store: the
 * Waveform subscribes directly with `subscribe("recording://levels", …)`.
 */
import * as ipc from "../ipc";
import { appearanceFromMedia, applyAppearance } from "../lib/appearance";
import { colourIndexForKey, formatOffset } from "../lib/format";
import type {
  Appearance,
  DetectedCall,
  Frame,
  Mark,
  GroupInfo,
  GroupRules,
  MeetingDetail,
  MeetingSummary,
  OpenMeetingEvent,
  Partial as PartialText,
  Permissions,
  Problem,
  ProblemCode,
  ProcessingStage,
  RecordingPhase,
  SearchResult,
  Segment,
  Settings,
  SidebarScope,
  Streams,
  Unsubscribe,
} from "../ipc";

/* ───────────────────────── State ───────────────────────── */

export interface MeetingData {
  detail: MeetingDetail | null;
  segments: Segment[];
  frames: Frame[];
  /** Recogniser's unfinalised tail (live only). */
  partial: PartialText | null;
  /** AX active speaker (live only). */
  activeSpeaker: { name: string | null; available: boolean } | null;
  /** detail + transcript + frames fetched at least once. */
  loaded: boolean;
  loading: boolean;
  error: string | null;
  /** Increments on each (re)load; grouping in the Transcript is memoised on it so relabels never regroup. */
  generation: number;
  /** Frame indices appended live that the user has not seen as active yet ("new since you looked"). */
  newFrames: number[];
  /** Increments when line text changes or lines are deleted; the Transcript regroups on it without a scroll restore. */
  revision: number;
  /** Increments when rows are added or removed away from the tail (deleted lines, marks): row measurements reset. */
  shape: number;
  /** Marked moments, in time order. */
  marks: Mark[];
}

export interface RecordingState {
  phase: RecordingPhase;
  /** Detected call awaiting a decision (also kept while recording for "hop calls"). */
  call: DetectedCall | null;
  canRecord: boolean;
  blockedReason: "screen_permission" | null;
  /** A second call detected while recording (banner "New Teams call started"). */
  newCall: DetectedCall | null;
  meetingId: string | null;
  startedAt: string | null;
  graceEndsAt: string | null;
  app: "teams" | "manual" | null;
  streams: Streams;
  processingStage: ProcessingStage | null;
  processingProgress: number | null;
  /** Shown once the first segment arrives ("Starting transcription…" before that). */
  hasFirstSegment: boolean;
}

export interface LibraryState {
  rows: MeetingSummary[];
  count: number;
  bytes: number;
  loaded: boolean;
}

export interface SearchState {
  query: string;
  scope: "selection" | "all";
  result: SearchResult | null;
  searching: boolean;
  /** Index into the flattened hit list (⌘G / ↑↓ in the results); -1 until a hit is picked or stepped to for this result. */
  activeHit: number;
}

/** The ⌘K palette: one box that searches every meeting, whatever the sidebar shows. */
export interface PaletteState {
  open: boolean;
  query: string;
  result: SearchResult | null;
  searching: boolean;
  /** Filter values for autocomplete; loaded when the palette opens. */
  facets: ipc.SearchFacets | null;
}

export interface AppState {
  booted: boolean;
  /** Window is key: selection paints accent, otherwise grey. */
  windowKey: boolean;
  scope: SidebarScope;
  /** What columns 2 and 3 show: the meeting library, or People. */
  view: "library" | "people";
  /** The person open in the People view. */
  personId: string | null;
  /** The sidebar's selected group; when set the list shows that group's meetings (all dates) instead of `scope`. */
  groupId: string | null;
  /** Groups in sidebar order, with meeting counts. */
  groups: GroupInfo[];
  selectedId: string | null;
  sidebarCollapsed: boolean;
  sidebarWidth: number;
  listWidth: number;
  library: LibraryState;
  search: SearchState;
  palette: PaletteState;
  meetings: Record<string, MeetingData>;
  /** `playhead_ms` per meeting (single source of truth for transcript/filmstrip/scrubber/caption). */
  playhead: Record<string, number>;
  recording: RecordingState;
  problems: Problem[];
  settings: Settings | null;
  permissions: Permissions | null;
  appearance: Appearance | null;
  /** A deep link / HUD request to open a meeting at an offset; the detail column consumes and clears it. */
  pendingOpen: OpenMeetingEvent | null;
  /** Bumped by `ui://focus_search`; the search field focuses on change. */
  focusSearchNonce: number;
  /** Last status announcement for the visually hidden role="status" node. */
  announcement: string;
  /** Diarization relabels for the open meeting since load; the Transcript applies name changes in place. */
  relabelNonce: number;
}

export const emptyStreams: Streams = { mic: true, system: true, snapshots: true, names: true };

export const emptyMeetingData = (): MeetingData => ({
  detail: null,
  segments: [],
  frames: [],
  partial: null,
  activeSpeaker: null,
  loaded: false,
  loading: false,
  error: null,
  generation: 0,
  newFrames: [],
  revision: 0,
  shape: 0,
  marks: [],
});

export const initialRecordingState: RecordingState = {
  phase: "idle",
  call: null,
  canRecord: true,
  blockedReason: null,
  newCall: null,
  meetingId: null,
  startedAt: null,
  graceEndsAt: null,
  app: null,
  streams: emptyStreams,
  processingStage: null,
  processingProgress: null,
  hasFirstSegment: false,
};

export const initialState: AppState = {
  booted: false,
  windowKey: true,
  scope: "all",
  groupId: null,
  groups: [],
  selectedId: null,
  sidebarCollapsed: false,
  sidebarWidth: 200,
  listWidth: 320,
  library: { rows: [], count: 0, bytes: 0, loaded: false },
  search: { query: "", scope: "selection", result: null, searching: false, activeHit: -1 },
  palette: { open: false, query: "", result: null, searching: false, facets: null },
  meetings: {},
  playhead: {},
  recording: initialRecordingState,
  problems: [],
  settings: null,
  permissions: null,
  appearance: null,
  pendingOpen: null,
  view: "library",
  personId: null,
  focusSearchNonce: 0,
  announcement: "",
  relabelNonce: 0,
};

/* ───────────────────────── Store core ───────────────────────── */

export type Listener = () => void;
export type Updater = Partial<AppState> | ((state: AppState) => Partial<AppState>);

export interface Store {
  getState(): AppState;
  setState(update: Updater): void;
  subscribe(listener: Listener): Unsubscribe;
}

export function createStore(state: AppState = initialState): Store {
  let current = state;
  const listeners = new Set<Listener>();
  return {
    getState: () => current,
    setState(update) {
      const patch = typeof update === "function" ? update(current) : update;
      if (!patch) return;
      let changed = false;
      for (const key in patch) {
        if (!Object.is((patch as Record<string, unknown>)[key], (current as unknown as Record<string, unknown>)[key])) {
          changed = true;
          break;
        }
      }
      if (!changed) return;
      current = { ...current, ...patch };
      for (const l of Array.from(listeners)) l();
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

/* ───────────────────────── Appearance → DOM ───────────────────────── */

export { applyAppearance };

/* ───────────────────────── Actions ───────────────────────── */

export interface AppActions {
  /** Subscribe to all events, then load everything. Idempotent. Returns a disposer. */
  bootstrap(): Promise<Unsubscribe>;
  setWindowKey(key: boolean): void;
  /** Merge an appearance change (e.g. the webview's prefers-color-scheme flipped) and mirror it onto <html>. */
  mergeAppearance(patch: Partial<Appearance>): void;

  setScope(scope: SidebarScope): void;
  /** Show one group's meetings in the list (the sidebar's group rows). */
  setGroup(groupId: string): void;
  createGroup(group: { name: string; colour_index?: number; icon?: string; rules?: GroupRules }): Promise<GroupInfo>;
  updateGroup(id: string, patch: { name?: string; colour_index?: number; icon?: string; rules?: GroupRules }): Promise<GroupInfo>;
  /** Asks for confirmation when the group has meetings. Resolves false when the user cancelled. */
  deleteGroup(id: string): Promise<boolean>;
  /** Move a group one place up (-1) or down (+1) in the sidebar, which is also the order rules are tried in. */
  moveGroup(id: string, delta: -1 | 1): Promise<void>;
  setMeetingGroup(id: string, groupId: string | null): Promise<void>;
  applyGroupRules(): Promise<number>;
  addStarterGroups(): Promise<void>;
  select(id: string | null): void;
  toggleSidebar(): void;
  setSidebarCollapsed(collapsed: boolean): void;
  setSidebarWidth(px: number): void;
  setListWidth(px: number): void;

  refreshLibrary(): void;
  /** `replace` drops what is in memory first (after a re-run the old lines must not be merged back in). */
  loadMeeting(id: string, options?: { replace?: boolean }): Promise<void>;
  /** Kept audio: pin, delete, run again, restore. Each leaves the open meeting showing the new state. */
  setAudioPinned(id: string, pinned: boolean): Promise<void>;
  deleteAudio(id: string): Promise<void>;
  reprocess(id: string, mode: ipc.ReprocessMode): Promise<void>;
  restoreTranscript(id: string): Promise<void>;
  setPlayhead(id: string, ms: number): void;
  /** Mark a live-appended frame as seen (clears its "new since you looked" dot). */
  markFrameSeen(id: string, index: number): void;

  setQuery(query: string): void;
  setSearchScope(scope: "selection" | "all"): void;
  clearSearch(): void;
  setActiveHit(index: number): void;
  /** Open hit `index` of the flattened results: select its meeting and move the playhead there now. */
  pickHit(index: number): void;
  /**
   * ⌘G / ⇧⌘G and ↑↓ in the results: step the active hit (the first step lands on the first / last hit),
   * then open it after the 80 ms settle so key repeat does not thrash the detail (UI-SPEC §6).
   */
  stepHit(delta: number): void;
  requestFocusSearch(): void;

  /** ⌘K: open the palette (keeps the last query so a second ⌘K returns to the same results). */
  openPalette(): void;
  closePalette(): void;
  setPaletteQuery(query: string): void;
  /**
   * Open hit `index` of the palette's flattened results at its timestamp. The palette's query becomes the
   * window's search (scope All), so the transcript highlights the words and ⌘G steps through the other hits.
   */
  pickPaletteHit(index: number): void;
  /** Open a meeting from the palette without a search (recent meetings, filter-only results). */
  pickPaletteMeeting(id: string): void;

  record(callId?: string): Promise<void>;
  stop(): Promise<void>;
  keepRecording(): Promise<void>;
  ignoreCall(callId: string): Promise<void>;
  switchTo(callId: string): Promise<void>;
  dismissNewCall(): void;

  renameTitle(id: string, title: string | null): Promise<void>;
  /** Renames the cluster, or only the given segment(s) (one transcript group in one call). */
  renameSpeaker(id: string, speakerKey: string, name: string, segments?: string | readonly string[]): Promise<void>;
  deleteMeeting(id: string): Promise<boolean>;
  updateSettings(patch: Partial<Settings>): Promise<void>;
  refreshPermissions(): Promise<void>;
  dismissProblem(code: ProblemCode): void;
  consumePendingOpen(): void;
  announce(text: string): void;
  /** Switch columns 2 and 3 between the library and People. */
  setView(view: "library" | "people"): void;
  selectPerson(id: string | null): void;
  /** Leave People and open a meeting at an offset (a person's meeting or line was picked). */
  openMeetingAt(id: string, offsetMs?: number): void;
}

export interface AppStore extends Store {
  actions: AppActions;
}

const SEARCH_DEBOUNCE_MS = 120;
const LIBRARY_DEBOUNCE_MS = 200;

export function createAppStore(initial: AppState = initialState): AppStore {
  const store = createStore(initial);
  const { getState, setState } = store;

  let booted: Promise<Unsubscribe> | null = null;
  let bootRefs = 0;
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  let libraryTimer: ReturnType<typeof setTimeout> | null = null;
  let searchSeq = 0;
  let hitTimer: ReturnType<typeof setTimeout> | null = null;
  /** Set while a recording started from this window is pending: its meeting is selected when it starts. */
  let openOnStart = false;
  let paletteTimer: ReturnType<typeof setTimeout> | null = null;
  let paletteSeq = 0;
  const HIT_SETTLE_MS = 80;
  /** Meetings whose transcript is being rewritten by "Detect Speakers Again" / "Transcribe Again" / restore. */
  const rerunning = new Set<string>();

  const flatHits = (s: AppState): ipc.SearchHit[] => (s.search.result ? s.search.result.groups.flatMap((g) => g.hits) : []);
  const openHit = (hit: ipc.SearchHit): void => {
    actions.select(hit.meeting_id);
    actions.setPlayhead(hit.meeting_id, hit.offset_ms);
  };

  const meetingOf = (state: AppState, id: string): MeetingData => state.meetings[id] ?? emptyMeetingData();

  const patchMeeting = (id: string, fn: (m: MeetingData) => Partial<MeetingData>): void => {
    setState((s) => {
      const m = meetingOf(s, id);
      return { meetings: { ...s.meetings, [id]: { ...m, ...fn(m) } } };
    });
  };

  const patchRow = (id: string, fn: (row: MeetingSummary) => MeetingSummary): void => {
    setState((s) => ({ library: { ...s.library, rows: s.library.rows.map((r) => (r.id === id ? fn(r) : r)) } }));
  };

  const isKnown = (s: AppState, id: string): boolean => id in s.meetings || s.recording.meetingId === id;

  /**
   * Live meetings are built from events, so speakers named by the AX adapter only
   * arrive through `get_meeting`. Debounced; merges the backend's list (names,
   * colour indices) with any cluster that streamed in after the request.
   */
  let speakersTimer: ReturnType<typeof setTimeout> | null = null;
  const refreshLiveSpeakers = (id: string): void => {
    if (speakersTimer) clearTimeout(speakersTimer);
    speakersTimer = setTimeout(async () => {
      speakersTimer = null;
      try {
        const fresh = await ipc.getMeeting(id);
        if (getState().recording.meetingId !== id) return;
        patchMeeting(id, (m) => {
          if (!m.detail) return {};
          const known = new Set(fresh.speakers.map((sp) => sp.key));
          const speakers = [...fresh.speakers, ...m.detail.speakers.filter((sp) => !known.has(sp.key))];
          return { detail: { ...m.detail, speakers, participants: fresh.participants, title: m.detail.title ?? fresh.title } };
        });
      } catch {
        /* keep the provisional speakers */
      }
    }, 300);
  };

  const refreshLibrary = (): void => {
    if (libraryTimer) clearTimeout(libraryTimer);
    libraryTimer = setTimeout(async () => {
      libraryTimer = null;
      const { scope, groupId } = getState();
      try {
        const res = await ipc.listMeetings(groupId ? "all" : scope, groupId);
        if (getState().scope !== scope || getState().groupId !== groupId) return;
        setState({ library: { rows: res.rows, count: res.count, bytes: res.bytes, loaded: true } });
      } catch {
        /* keep the previous rows */
      }
    }, LIBRARY_DEBOUNCE_MS);
  };

  const loadLibraryNow = async (scope: SidebarScope): Promise<void> => {
    const groupId = getState().groupId;
    const res = await ipc.listMeetings(groupId ? "all" : scope, groupId);
    if (getState().scope !== scope || getState().groupId !== groupId) return;
    setState({ library: { rows: res.rows, count: res.count, bytes: res.bytes, loaded: true } });
  };

  /** Adopt a fresh group list; a selected group that no longer exists falls back to All Meetings. */
  const applyGroups = (list: ipc.GroupList): void => {
    const s = getState();
    const gone = s.groupId !== null && !list.groups.some((g) => g.id === s.groupId);
    setState(gone ? { groups: list.groups, groupId: null, scope: "all", library: { ...s.library, loaded: false } } : { groups: list.groups });
    if (gone) ipc.persistUiState({ group_id: null, scope: "all" });
  };

  const runSearch = async (): Promise<void> => {
    const { search, scope } = getState();
    const q = search.query.trim();
    if (!q) {
      setState((s) => ({ search: { ...s.search, result: null, searching: false, activeHit: -1 } }));
      return;
    }
    const seq = ++searchSeq;
    setState((s) => ({ search: { ...s.search, searching: true } }));
    try {
      const groupId = search.scope === "all" ? null : getState().groupId;
      const found = await ipc.search(q, search.scope === "all" || groupId ? "all" : scope);
      if (seq !== searchSeq) return;
      // "This selection" with a group selected: keep that group's meetings only.
      const groups = groupId ? found.groups.filter((g) => g.meeting.group_id === groupId) : found.groups;
      const result = groupId ? { groups, meetings: groups.length, hits: groups.reduce((n, g) => n + g.total, 0) } : found;
      setState((s) => ({ search: { ...s.search, result, searching: false, activeHit: -1 } }));
    } catch {
      if (seq === searchSeq) setState((s) => ({ search: { ...s.search, searching: false } }));
    }
  };

  const applyRecordingSnapshot = (snap: ipc.RecordingStateSnapshot): void => {
    setState((s) => ({
      recording: {
        ...s.recording,
        phase: snap.state,
        call: snap.call ?? null,
        canRecord: s.permissions ? s.permissions.screen : s.recording.canRecord,
        meetingId: snap.meeting_id ?? null,
        startedAt: snap.started_at ?? null,
        graceEndsAt: snap.grace_ends_at ?? null,
        streams: snap.streams,
        app: snap.meeting_id ? (snap.call ? "teams" : s.recording.app ?? "teams") : null,
      },
      problems: snap.problem ? [snap.problem] : s.problems,
    }));
  };

  const subscribeAll = (): Unsubscribe => {
    const subs: Unsubscribe[] = [];
    const on = <E extends ipc.EventName>(event: E, handler: ipc.EventHandler<E>) => subs.push(ipc.subscribe(event, handler));

    on("call://detected", (e) => {
      const { while_recording, can_record, blocked_reason, ...call } = e;
      setState((s) => ({
        recording: while_recording
          ? { ...s.recording, newCall: call }
          : { ...s.recording, phase: s.recording.phase === "idle" ? "detected" : s.recording.phase, call, canRecord: can_record, blockedReason: blocked_reason ?? null },
      }));
    });
    on("call://ignored", ({ call_id }) => {
      setState((s) => {
        const r = s.recording;
        if (r.newCall?.call_id === call_id) return { recording: { ...r, newCall: null } };
        if (r.call?.call_id === call_id) return { recording: { ...r, call: null, phase: r.phase === "detected" ? "idle" : r.phase } };
        return {};
      });
    });
    on("call://ended", ({ call_id }) => {
      setState((s) => {
        const r = s.recording;
        if (r.newCall?.call_id === call_id) return { recording: { ...r, newCall: null } };
        if (r.call?.call_id === call_id && r.phase === "detected") return { recording: { ...r, call: null, phase: "idle" } };
        return {};
      });
    });

    on("recording://started", (e) => {
      setState((s) => {
        const call = s.recording.call;
        const callTitle = call && call.call_id === e.call_id ? call.title : null;
        return {
        recording: {
          ...s.recording,
          phase: "recording",
          meetingId: e.meeting_id,
          startedAt: e.started_at,
          app: e.app,
          streams: e.streams,
          graceEndsAt: null,
          call: null,
          blockedReason: null,
          processingStage: null,
          processingProgress: null,
          hasFirstSegment: false,
        },
        meetings: {
          ...s.meetings,
          [e.meeting_id]: {
            ...emptyMeetingData(),
            loaded: true,
            generation: 1,
            detail: {
              id: e.meeting_id,
              title: callTitle,
              app: e.app,
              started_at: e.started_at,
              ended_at: null,
              duration_ms: 0,
              participants: ["Me"],
              frame_count: 0,
              recovered: false,
              unreadable: false,
              processing: null,
              group_id: null,
              speakers: [{ key: "mic", name: "Me", colour_index: 0, source: "mic", segment_count: 0, speech_ms: 0 }],
              folder_path: "",
              has_audio: false,
            },
          },
        },
        announcement: "Recording started",
        };
      });
      if (openOnStart) {
        openOnStart = false;
        actions.select(e.meeting_id);
      }
      refreshLibrary();
    });
    on("recording://grace", (e) => setState((s) => ({ recording: { ...s.recording, phase: "grace", graceEndsAt: e.ends_at, meetingId: e.meeting_id } })));
    on("recording://grace_cancelled", () => setState((s) => ({ recording: { ...s.recording, phase: "recording", graceEndsAt: null } })));
    on("recording://resumed", (e) => setState((s) => ({ recording: { ...s.recording, phase: "recording", meetingId: e.meeting_id, graceEndsAt: null, processingStage: null } })));
    on("recording://finished", (e) => {
      setState((s) => ({ recording: { ...s.recording, phase: "processing", graceEndsAt: null, meetingId: e.meeting_id }, announcement: "Recording stopped" }));
      patchMeeting(e.meeting_id, (m) => ({
        partial: null,
        activeSpeaker: null,
        detail: m.detail ? { ...m.detail, ended_at: e.ended_at, duration_ms: e.duration_ms, processing: "finalising" } : m.detail,
      }));
      refreshLibrary();
    });

    on("transcript://partial", (e) => {
      const s = getState();
      if (!isKnown(s, e.meeting_id)) return;
      const { meeting_id, ...partial } = e;
      patchMeeting(meeting_id, () => ({ partial: partial.text ? partial : null }));
    });
    on("transcript://segment", (e) => {
      const s = getState();
      if (!isKnown(s, e.meeting_id)) return;
      const { meeting_id, ...segment } = e;
      let newSpeaker = false;
      patchMeeting(meeting_id, (m) => {
        if (m.segments.some((x) => x.id === segment.id)) return {};
        const segments = [...m.segments, segment];
        if (!m.detail || m.detail.speakers.some((sp) => sp.key === segment.speaker_key)) return { segments };
        // A cluster the UI has not seen: give it a stable colour now (same index everywhere it is drawn),
        // then fetch the backend's speaker list for names / authoritative indices.
        newSpeaker = true;
        const colour = colourIndexForKey(segment.speaker_key, m.detail.speakers.map((sp) => sp.colour_index));
        const speaker = { key: segment.speaker_key, name: null, colour_index: colour, source: segment.source === "mic" ? ("mic" as const) : ("diarization" as const), segment_count: 0, speech_ms: 0 };
        return { segments, detail: { ...m.detail, speakers: [...m.detail.speakers, speaker] } };
      });
      if (newSpeaker && s.recording.meetingId === meeting_id) refreshLiveSpeakers(meeting_id);
      if (s.recording.meetingId === e.meeting_id && !s.recording.hasFirstSegment) {
        setState((st) => ({ recording: { ...st.recording, hasFirstSegment: true } }));
      }
    });
    on("frames://kept", (e) => {
      const s = getState();
      if (!isKnown(s, e.meeting_id)) return;
      const { meeting_id, ...frame } = e;
      patchMeeting(meeting_id, (m) => {
        if (m.frames.some((f) => f.index === frame.index)) return {};
        const frames = [...m.frames, frame].sort((a, b) => a.index - b.index);
        return { frames, newFrames: [...m.newFrames, frame.index], detail: m.detail ? { ...m.detail, frame_count: frames.length } : m.detail };
      });
    });
    on("speaker://active", (e) => {
      if (!isKnown(getState(), e.meeting_id)) return;
      patchMeeting(e.meeting_id, () => ({ activeSpeaker: { name: e.name, available: e.available } }));
    });

    on("meeting://processing", (e) => {
      setState((s) => (s.recording.meetingId === e.meeting_id ? { recording: { ...s.recording, phase: "processing", processingStage: e.stage, processingProgress: e.progress } } : {}));
      patchRow(e.meeting_id, (r) => ({ ...r, processing: e.stage }));
      if (isKnown(getState(), e.meeting_id)) patchMeeting(e.meeting_id, (m) => ({ detail: m.detail ? { ...m.detail, processing: e.stage } : m.detail }));
    });
    on("meeting://speakers_updated", (e) => {
      if (!isKnown(getState(), e.meeting_id)) return;
      const map = new Map(e.relabels.map((r) => [r.segment_id, r.speaker_key] as const));
      patchMeeting(e.meeting_id, (m) => ({
        detail: m.detail ? { ...m.detail, speakers: e.speakers, participants: [...e.speakers.filter((sp) => sp.key !== "mic" && sp.name).map((sp) => sp.name as string), "Me"] } : m.detail,
        segments: map.size ? m.segments.map((seg) => (map.has(seg.id) ? { ...seg, speaker_key: map.get(seg.id) as string } : seg)) : m.segments,
      }));
      setState((s) => ({ relabelNonce: s.relabelNonce + 1 }));
    });
    on("meeting://ready", (e) => {
      const { meeting_id, ...summary } = e;
      setState((s) => ({
        recording: s.recording.meetingId === meeting_id ? { ...initialRecordingState, streams: s.recording.streams, canRecord: s.recording.canRecord } : s.recording,
        library: {
          ...s.library,
          rows: s.library.rows.some((r) => r.id === meeting_id) ? s.library.rows.map((r) => (r.id === meeting_id ? { ...summary, processing: null } : r)) : s.library.rows,
        },
        announcement: "Meeting saved",
      }));
      if (isKnown(getState(), meeting_id)) {
        patchMeeting(meeting_id, (m) => ({ detail: m.detail ? { ...m.detail, ...summary, processing: null } : m.detail, partial: null }));
        if (rerunning.delete(meeting_id)) {
          // A re-run rewrote the transcript: read everything again.
          void actions.loadMeeting(meeting_id, { replace: true });
        } else {
          // Processing swapped the working audio for the kept files: refresh what can be played.
          void ipc.getMeeting(meeting_id).then(
            (detail) => patchMeeting(meeting_id, (m) => (m.detail ? { detail: { ...m.detail, has_audio: detail.has_audio, audio: detail.audio, has_backup: detail.has_backup } } : {})),
            () => undefined,
          );
        }
      }
      refreshLibrary();
    });
    on("groups://changed", (list) => {
      applyGroups(list);
      // Meetings may have moved between groups (rules, a deleted group): reload the rows and their group ids.
      refreshLibrary();
    });
    on("meeting://updated", (summary) => {
      patchRow(summary.id, (r) => ({ ...r, ...summary }));
      if (isKnown(getState(), summary.id)) patchMeeting(summary.id, (m) => ({ detail: m.detail ? { ...m.detail, ...summary } : m.detail }));
    });
    on("meeting://deleted", ({ meeting_id }) => {
      setState((s) => {
        const rows = s.library.rows.filter((r) => r.id !== meeting_id);
        const { [meeting_id]: _gone, ...meetings } = s.meetings;
        const { [meeting_id]: _ph, ...playhead } = s.playhead;
        let selectedId = s.selectedId;
        if (selectedId === meeting_id) {
          const idx = s.library.rows.findIndex((r) => r.id === meeting_id);
          selectedId = rows[Math.min(idx, rows.length - 1)]?.id ?? null;
        }
        return { library: { ...s.library, rows, count: Math.max(0, s.library.count - 1) }, meetings, playhead, selectedId };
      });
      refreshLibrary();
    });
    on("meeting://recovered", () => refreshLibrary());

    on("problem://raised", (e) => {
      const { meeting_id: _m, ...problem } = e;
      setState((s) => ({
        problems: [...s.problems.filter((p) => p.code !== problem.code), problem],
        recording: {
          ...s.recording,
          streams: {
            mic: s.recording.streams.mic && !problem.affects.includes("mic"),
            system: s.recording.streams.system && !problem.affects.includes("system_audio"),
            snapshots: s.recording.streams.snapshots && !problem.affects.includes("snapshots"),
            names: s.recording.streams.names && !problem.affects.includes("names"),
          },
        },
      }));
    });
    on("problem://cleared", ({ code }) => {
      setState((s) => {
        const cleared = s.problems.find((p) => p.code === code);
        const problems = s.problems.filter((p) => p.code !== code);
        const streams = cleared
          ? {
              mic: s.recording.streams.mic || cleared.affects.includes("mic"),
              system: s.recording.streams.system || cleared.affects.includes("system_audio"),
              snapshots: s.recording.streams.snapshots || cleared.affects.includes("snapshots"),
              names: s.recording.streams.names || cleared.affects.includes("names"),
            }
          : s.recording.streams;
        return { problems, recording: { ...s.recording, streams } };
      });
    });
    on("permission://changed", (e) => {
      setState((s) => ({
        permissions: {
          ...(s.permissions ?? { microphone: false, screen: false, accessibility: false, screen_needs_relaunch: false }),
          [e.kind]: e.granted,
          screen_needs_relaunch: e.kind === "screen" ? e.needs_relaunch : (s.permissions?.screen_needs_relaunch ?? false),
        },
        recording: e.kind === "screen" ? { ...s.recording, canRecord: e.granted, blockedReason: e.granted ? null : "screen_permission" } : s.recording,
      }));
    });
    on("settings://changed", (settings) => setState({ settings }));
    on("system://appearance", (appearance) => {
      applyAppearance(appearance);
      setState({ appearance });
    });
    on("meeting://transcript_edited", (e) => {
      if (!isKnown(getState(), e.meeting_id)) return;
      const changed = new Map(e.segments.map((seg) => [seg.id, seg] as const));
      const gone = new Set(e.deleted);
      patchMeeting(e.meeting_id, (m) => ({
        segments: m.segments.filter((seg) => !gone.has(seg.id)).map((seg) => changed.get(seg.id) ?? seg),
        revision: m.revision + 1,
        shape: gone.size ? m.shape + 1 : m.shape,
      }));
    });
    on("meeting://marks_changed", (e) => {
      if (isKnown(getState(), e.meeting_id)) patchMeeting(e.meeting_id, (m) => ({ marks: e.marks, shape: m.shape + 1 }));
    });
    on("meeting://mark_added", (e) => {
      const { meeting_id, ...mark } = e;
      if (isKnown(getState(), meeting_id)) {
        patchMeeting(meeting_id, (m) => (m.marks.some((x) => x.id === mark.id) ? {} : { marks: [...m.marks, mark].sort((a, b) => a.offset_ms - b.offset_ms), shape: m.shape + 1 }));
      }
      setState({ announcement: `Marked ${formatOffset(mark.offset_ms)}` });
    });
    on("ui://open_meeting", (e) => {
      setState((s) => ({
        view: "library",
        selectedId: e.meeting_id,
        pendingOpen: e,
        playhead: e.offset_ms === undefined ? s.playhead : { ...s.playhead, [e.meeting_id]: e.offset_ms },
      }));
    });
    on("ui://focus_search", () => setState((s) => ({ focusSearchNonce: s.focusSearchNonce + 1 })));
    on("ui://toggle_sidebar", () => actions.toggleSidebar());
    on("ui://show_shortcuts", () => window.dispatchEvent(new Event("mt:show-shortcuts")));

    return () => {
      for (const u of subs) u();
    };
  };

  const actions: AppActions = {
    bootstrap() {
      // Ref-counted: every caller gets its own disposer, and the shared event
      // subscriptions are torn down only when the last caller disposes. This keeps
      // React StrictMode's mount → unmount → mount from killing live subscriptions.
      bootRefs += 1;
      let released = false;
      const release = () => {
        if (released) return;
        released = true;
        bootRefs -= 1;
        if (bootRefs === 0 && booted) {
          const current = booted;
          booted = null;
          void current.then((unsubscribeAll) => unsubscribeAll());
        }
      };
      if (booted) return booted.then(() => release);
      booted = (async () => {
        const unsubscribe = subscribeAll();
        const [recording, settings, permissions, appearance, uiState] = await Promise.all([
          ipc.getRecordingState(),
          ipc.getSettings().catch(() => null),
          ipc.getPermissions().catch(() => null),
          ipc.getAppearance().catch(() => null),
          ipc.getUiState().catch(() => null),
        ]);
        const groupList = await ipc.listGroups().catch(() => null);
        if (appearance) applyAppearance(appearance);
        setState((s) => ({
          settings,
          permissions,
          appearance,
          scope: uiState?.scope ?? s.scope,
          groups: groupList?.groups ?? s.groups,
          groupId: uiState?.group_id && groupList?.groups.some((g) => g.id === uiState.group_id) ? uiState.group_id : null,
          selectedId: uiState?.selected_id ?? s.selectedId,
          sidebarCollapsed: uiState?.sidebar_collapsed ?? s.sidebarCollapsed,
          sidebarWidth: uiState?.sidebar_width ?? s.sidebarWidth,
          listWidth: uiState?.list_width ?? s.listWidth,
          playhead: uiState?.scroll ? { ...uiState.scroll, ...s.playhead } : s.playhead,
        }));
        applyRecordingSnapshot(recording);
        if (permissions) setState((s) => ({ recording: { ...s.recording, canRecord: permissions.screen, blockedReason: permissions.screen ? null : "screen_permission" } }));
        await loadLibraryNow(getState().scope);
        const s = getState();
        const restoredGone = s.selectedId !== null && s.scope === "all" && s.selectedId !== s.recording.meetingId && !s.library.rows.some((r) => r.id === s.selectedId);
        if ((s.selectedId === null || restoredGone) && s.library.rows[0]) {
          // Nothing (valid) selected: pick the first row (the live row only when nothing else exists, §2.2).
          const first = s.library.rows.find((r) => r.id !== s.recording.meetingId) ?? s.library.rows[0];
          setState({ selectedId: first.id });
        }
        // Load the restored (or picked) meeting so the detail column opens with it (select() is not called here).
        const selected = getState().selectedId;
        if (selected) void actions.loadMeeting(selected);
        setState({ booted: true });
        return unsubscribe;
      })();
      return booted.then(() => release);
    },
    setWindowKey: (windowKey) => setState({ windowKey }),
    mergeAppearance(patch) {
      const next = { ...(getState().appearance ?? appearanceFromMedia()), ...patch };
      applyAppearance(next);
      setState({ appearance: next });
    },

    setScope(scope) {
      if (getState().view !== "library") setState({ view: "library" });
      if (getState().scope === scope && getState().groupId === null) return;
      setState({ scope, groupId: null, library: { ...getState().library, loaded: false } });
      ipc.persistUiState({ scope, group_id: null });
      void loadLibraryNow(scope);
      if (getState().search.query) void runSearch();
    },
    setGroup(groupId) {
      if (getState().view !== "library") setState({ view: "library" });
      if (getState().groupId === groupId) return;
      setState({ groupId, library: { ...getState().library, loaded: false } });
      ipc.persistUiState({ group_id: groupId });
      void loadLibraryNow(getState().scope);
      if (getState().search.query) void runSearch();
    },
    // Every group command ends with `groups://changed`, which refreshes the list and the rows.
    createGroup: (group) => ipc.createGroup(group),
    updateGroup: (id, patch) => ipc.updateGroup(id, patch),
    async deleteGroup(id) {
      const { deleted } = await ipc.deleteGroup(id);
      return deleted;
    },
    async moveGroup(id, delta) {
      const ids = getState().groups.map((g) => g.id);
      const from = ids.indexOf(id);
      const to = from + delta;
      if (from < 0 || to < 0 || to >= ids.length) return;
      ids.splice(to, 0, ...ids.splice(from, 1));
      // Reorder at once so the row moves under the pointer; the event confirms it.
      setState((s) => ({ groups: ids.flatMap((gid) => s.groups.filter((g) => g.id === gid)) }));
      await ipc.reorderGroups(ids);
    },
    async setMeetingGroup(id, groupId) {
      await ipc.setMeetingGroup(id, groupId);
    },
    async applyGroupRules() {
      const { changed } = await ipc.applyGroupRules();
      setState({ announcement: changed === 0 ? "Every meeting is already in the right group" : `${changed} meeting${changed === 1 ? "" : "s"} moved` });
      return changed;
    },
    async addStarterGroups() {
      await ipc.addStarterGroups();
    },
    select(id) {
      const s = getState();
      if (s.selectedId === id) return;
      if (s.selectedId) {
        const ph = s.playhead[s.selectedId];
        if (ph !== undefined) ipc.persistUiState({ scroll: { [s.selectedId]: ph } });
      }
      setState({ selectedId: id });
      ipc.persistUiState({ selected_id: id });
      if (id) void actions.loadMeeting(id);
    },
    toggleSidebar() {
      actions.setSidebarCollapsed(!getState().sidebarCollapsed);
    },
    setSidebarCollapsed(collapsed) {
      setState({ sidebarCollapsed: collapsed });
      ipc.persistUiState({ sidebar_collapsed: collapsed });
    },
    setSidebarWidth(px) {
      const w = Math.round(Math.max(180, Math.min(280, px)));
      setState({ sidebarWidth: w });
      ipc.persistUiState({ sidebar_width: w });
    },
    setListWidth(px) {
      const w = Math.round(Math.max(260, Math.min(420, px)));
      setState({ listWidth: w });
      ipc.persistUiState({ list_width: w });
    },

    refreshLibrary,
    async loadMeeting(id, options) {
      const existing = getState().meetings[id];
      if (existing?.loading) return;
      const isLive = getState().recording.meetingId === id;
      if (existing?.loaded && isLive) return; // the live buffer is already complete
      const replace = options?.replace === true;
      patchMeeting(id, () => ({ loading: true, error: null }));
      try {
        const [detail, segments, frames, marks] = await Promise.all([
          ipc.getMeeting(id),
          ipc.getTranscript(id),
          ipc.getFrames(id),
          ipc.listMarks(id).catch((): Mark[] => []),
        ]);
        patchMeeting(id, (m) => {
          // Merge with anything that streamed in while loading (idempotent by id / index).
          const segIds = new Set(segments.map((x) => x.id));
          const frameIdx = new Set(frames.map((f) => f.index));
          return {
            detail,
            segments: replace ? segments : [...segments, ...m.segments.filter((x) => !segIds.has(x.id))].sort((a, b) => a.offset_ms - b.offset_ms),
            frames: replace ? frames : [...frames, ...m.frames.filter((f) => !frameIdx.has(f.index))].sort((a, b) => a.index - b.index),
            loaded: true,
            loading: false,
            generation: m.generation + 1,
            newFrames: [],
            marks,
          };
        });
      } catch (err) {
        patchMeeting(id, () => ({ loading: false, loaded: false, error: err instanceof Error ? err.message : String(err) }));
      }
    },
    async setAudioPinned(id, pinned) {
      const detail = await ipc.setAudioPinned(id, pinned);
      if (isKnown(getState(), id)) patchMeeting(id, () => ({ detail }));
      actions.announce(pinned ? "Audio kept forever" : "Audio follows the usual period again");
    },
    async deleteAudio(id) {
      const detail = await ipc.deleteMeetingAudio(id);
      if (isKnown(getState(), id)) patchMeeting(id, () => ({ detail }));
    },
    async reprocess(id, mode) {
      rerunning.add(id);
      try {
        await ipc.reprocessMeeting(id, mode);
      } catch (err) {
        rerunning.delete(id);
        throw err;
      }
    },
    async restoreTranscript(id) {
      rerunning.add(id);
      const restored = await ipc.restorePreviousTranscript(id).catch(() => false);
      if (!restored) {
        rerunning.delete(id);
        return;
      }
      // The index is rebuilt in the background and `meeting://ready` follows; reload now so the text is back at once.
      if (isKnown(getState(), id)) await actions.loadMeeting(id, { replace: true });
      actions.announce("Previous transcript restored");
    },
    setPlayhead(id, ms) {
      setState((s) => (s.playhead[id] === ms ? {} : { playhead: { ...s.playhead, [id]: ms } }));
    },
    markFrameSeen(id, index) {
      patchMeeting(id, (m) => (m.newFrames.includes(index) ? { newFrames: m.newFrames.filter((i) => i !== index) } : {}));
    },

    setQuery(query) {
      setState((s) => ({ search: { ...s.search, query } }));
      if (searchTimer) clearTimeout(searchTimer);
      searchTimer = setTimeout(() => {
        searchTimer = null;
        void runSearch();
      }, SEARCH_DEBOUNCE_MS);
    },
    setSearchScope(scope) {
      setState((s) => ({ search: { ...s.search, scope } }));
      void runSearch();
    },
    clearSearch() {
      if (searchTimer) clearTimeout(searchTimer);
      searchTimer = null;
      if (hitTimer) clearTimeout(hitTimer);
      hitTimer = null;
      searchSeq += 1;
      setState((s) => ({ search: { ...s.search, query: "", result: null, searching: false, activeHit: -1 } }));
    },
    setActiveHit: (index) => setState((s) => ({ search: { ...s.search, activeHit: index } })),
    pickHit(index) {
      const hit = flatHits(getState())[index];
      if (!hit) return;
      if (hitTimer) clearTimeout(hitTimer);
      hitTimer = null;
      setState((s) => ({ search: { ...s.search, activeHit: index } }));
      openHit(hit);
    },
    stepHit(delta) {
      const s = getState();
      const hits = flatHits(s);
      if (hits.length === 0 || delta === 0) return;
      const last = hits.length - 1;
      const next = s.search.activeHit < 0 ? (delta > 0 ? 0 : last) : Math.max(0, Math.min(last, s.search.activeHit + delta));
      if (next === s.search.activeHit) return;
      setState((st) => ({ search: { ...st.search, activeHit: next } }));
      const hit = hits[next] as ipc.SearchHit;
      if (hitTimer) clearTimeout(hitTimer);
      hitTimer = setTimeout(() => {
        hitTimer = null;
        openHit(hit);
      }, HIT_SETTLE_MS);
    },
    requestFocusSearch: () => setState((s) => ({ focusSearchNonce: s.focusSearchNonce + 1 })),

    openPalette() {
      setState((s) => ({ palette: { ...s.palette, open: true } }));
      void ipc
        .searchFacets()
        .then((facets) => setState((s) => ({ palette: { ...s.palette, facets } })))
        .catch(() => undefined);
    },
    closePalette: () => setState((s) => ({ palette: { ...s.palette, open: false } })),
    setPaletteQuery(query) {
      setState((s) => ({ palette: { ...s.palette, query } }));
      if (paletteTimer) clearTimeout(paletteTimer);
      const seq = ++paletteSeq;
      if (!query.trim()) {
        setState((s) => ({ palette: { ...s.palette, result: null, searching: false } }));
        return;
      }
      setState((s) => ({ palette: { ...s.palette, searching: true } }));
      paletteTimer = setTimeout(() => {
        paletteTimer = null;
        ipc
          .search(query.trim(), "all")
          .then((result) => {
            if (seq === paletteSeq) setState((s) => ({ palette: { ...s.palette, result, searching: false } }));
          })
          .catch(() => {
            if (seq === paletteSeq) setState((s) => ({ palette: { ...s.palette, searching: false } }));
          });
      }, SEARCH_DEBOUNCE_MS);
    },
    pickPaletteHit(index) {
      const { palette } = getState();
      const hit = palette.result?.groups.flatMap((g) => g.hits)[index];
      if (!hit || !palette.result) return;
      if (searchTimer) clearTimeout(searchTimer);
      searchTimer = null;
      searchSeq += 1;
      // Hand the results to the window's search first, then activate the hit: the detail seeks (and flashes)
      // when the active hit changes within a result it has already seen.
      setState((s) => ({
        palette: { ...s.palette, open: false },
        search: { query: palette.query.trim(), scope: "all", result: palette.result, searching: false, activeHit: -1 },
      }));
      openHit(hit);
      setTimeout(() => {
        if (getState().search.result === palette.result) setState((s) => ({ search: { ...s.search, activeHit: index } }));
      }, 0);
    },
    pickPaletteMeeting(id) {
      setState((s) => ({ palette: { ...s.palette, open: false } }));
      actions.select(id);
    },

    async record(callId) {
      // Started from this window: the new meeting opens as soon as the backend names it.
      openOnStart = true;
      try {
        await ipc.startRecording(callId);
      } catch (err) {
        openOnStart = false;
        throw err;
      }
      const rec = getState().recording;
      if (openOnStart && rec.phase === "recording" && rec.meetingId) {
        openOnStart = false;
        actions.select(rec.meetingId);
      }
    },
    stop: () => ipc.stopRecording(),
    keepRecording: () => ipc.keepRecording(),
    ignoreCall: (callId) => ipc.ignoreCall(callId),
    switchTo: (callId) => ipc.switchRecording(callId),
    dismissNewCall: () => setState((s) => ({ recording: { ...s.recording, newCall: null } })),

    renameTitle: (id, title) => ipc.setTitle(id, title),
    renameSpeaker: (id, key, name, segments) => ipc.renameSpeaker(id, key, name, segments),
    async deleteMeeting(id) {
      const { deleted } = await ipc.deleteMeeting(id);
      return deleted;
    },
    async updateSettings(patch) {
      setState((s) => ({ settings: s.settings ? { ...s.settings, ...patch } : s.settings }));
      await ipc.setSettings(patch);
    },
    async refreshPermissions() {
      const permissions = await ipc.getPermissions();
      setState((s) => ({ permissions, recording: { ...s.recording, canRecord: permissions.screen, blockedReason: permissions.screen ? null : "screen_permission" } }));
    },
    dismissProblem: (code) => setState((s) => ({ problems: s.problems.filter((p) => p.code !== code) })),
    consumePendingOpen: () => setState({ pendingOpen: null }),
    announce: (announcement) => setState({ announcement }),
    setView(view) {
      if (getState().view !== view) setState({ view });
    },
    selectPerson: (personId) => setState({ view: "people", personId }),
    openMeetingAt(id, offsetMs) {
      const e: OpenMeetingEvent = offsetMs === undefined ? { meeting_id: id } : { meeting_id: id, offset_ms: offsetMs };
      setState((s) => ({
        view: "library",
        selectedId: id,
        pendingOpen: e,
        playhead: offsetMs === undefined ? s.playhead : { ...s.playhead, [id]: offsetMs },
      }));
      if (!getState().meetings[id]?.loaded) void actions.loadMeeting(id);
    },
  };

  return { ...store, actions };
}

/* ───────────────────────── Selectors (pure) ───────────────────────── */

export const selectSelectedMeeting = (s: AppState): MeetingData | null => (s.selectedId ? (s.meetings[s.selectedId] ?? null) : null);
export const selectIsLiveSelected = (s: AppState): boolean => s.selectedId !== null && s.selectedId === s.recording.meetingId && (s.recording.phase === "recording" || s.recording.phase === "grace");
export const selectPlayhead = (id: string | null) => (s: AppState): number => (id ? (s.playhead[id] ?? 0) : 0);
export const selectTopProblem = (s: AppState): Problem | null => {
  // Banner priority (UI-SPEC §2.12): Screen Recording › disk › audio tap › microphone › accessibility nudge › diarization.
  const order: ProblemCode[] = ["screen_revoked", "disk_full", "disk_low", "audio_tap", "mic_revoked", "model_missing", "frames_sidecar", "ax_adapter", "diarization_failed"];
  for (const code of order) {
    const p = s.problems.find((x) => x.code === code);
    if (p) return p;
  }
  return null;
};
/** Sub-label for the live row (UI-SPEC §2.2): "Mic only" / "No microphone" / "Snapshots paused". */
export const selectLiveSubLabel = (s: AppState): string | null => {
  const r = s.recording;
  if (r.phase !== "recording" && r.phase !== "grace") return null;
  if (!r.streams.system) return "Mic only";
  if (!r.streams.mic) return "No microphone";
  if (!r.streams.snapshots) return "Snapshots paused";
  if (!r.hasFirstSegment) return "Starting transcription…";
  return null;
};
