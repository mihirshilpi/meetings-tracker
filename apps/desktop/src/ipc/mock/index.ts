import type {
  Appearance,
  Backend,
  CommandArgs,
  CommandName,
  CommandResult,
  DetectedCall,
  EventHandler,
  EventName,
  Frame,
  GroupInfo,
  GroupList,
  GroupRules,
  HudShowEvent,
  IpcError,
  McpConfig,
  MeetingDetail,
  MeetingSummary,
  ModelInfo,
  Permissions,
  PermissionKind,
  ProcessingStage,
  ProblemCode,
  RecordingStateSnapshot,
  SearchGroup,
  SearchHit,
  Segment,
  Settings,
  SidebarScope,
  StorageInfo,
  Streams,
  Suggestion,
  UiState,
  Unsubscribe,
} from "../types";
import { EventBus } from "./bus";
import { bytesOf, generateDataset, summaryOf, type MockMeeting } from "./dataset";
import { createExtras, NOT_HANDLED } from "./extras";
import { LiveSimulator } from "./live";
import { problemCatalog } from "./problems";
import { Rng } from "./random";
import { cleanRules, emptyRules, firstMatch } from "../../lib/groups";

type MockGroup = Omit<GroupInfo, "meeting_count">;
const title = (text: string) => ({ kind: "title_contains" as const, text });
const starterGroups: readonly Omit<MockGroup, "id" | "colour_index">[] = [
  { name: "1:1s", icon: "person.fill", rules: { match: "any", conditions: [title("1:1"), title("1-1"), title("one on one"), { kind: "people_count", min: 2, max: 2 }] } },
  { name: "Standups", icon: "clock", rules: { match: "any", conditions: [title("standup"), title("stand-up"), title("daily"), title("scrum")] } },
  { name: "Client calls", icon: "star.fill", rules: { match: "any", conditions: [title("client"), title("customer")] } },
  { name: "Interviews", icon: "person", rules: { match: "any", conditions: [title("interview")] } },
];

/** Dev-only controls exposed as `window.__mock` in mock mode. */
export interface MockControls {
  /** Emit `call://detected` (and `hud://show`). Pass `{ blocked: true }` to simulate Screen Recording off. */
  detectCall(options?: { title?: string | null; participants?: number | null; blocked?: boolean }): void;
  /** The Teams call ended: begins the 10 s stop grace while recording; otherwise ends the detected call. */
  endCall(): void;
  /** Start / stop a recording programmatically. */
  startRecording(): Promise<void>;
  stopRecording(): Promise<void>;
  /** Raise or clear a problem (UI-SPEC §2.12). */
  raiseProblem(code: ProblemCode): void;
  clearProblem(code: ProblemCode): void;
  /** Flip a permission; emits `permission://changed`. */
  setPermission(kind: PermissionKind, granted: boolean): void;
  /** Push appearance changes as the Rust side would (`system://appearance`). */
  setAppearance(patch: Partial<Appearance>): void;
  /** Simulate `models://found_external`. */
  foundExternalModels(): void;
  /** Show a HUD variant on the hud page (`hud://show`). */
  showHud(payload: HudShowEvent): void;
  hideHud(): void;
  /** Emit `ui://open_meeting` for the given meeting. */
  openMeeting(meetingId: string, offsetMs?: number): void;
  /** Mark the newest meeting as a crash recovery. */
  recoverMeeting(): void;
  /** The in-memory dataset, for inspection. */
  meetings(): MockMeeting[];
  /** What the global mark shortcut does: marks the current moment of the live recording. */
  markNow(): void;
}

declare global {
  interface Window {
    __mock?: MockControls;
  }
}

/** Blob URLs of the stand-in audio, one per meeting file, made on first use. */
const audioUrls = new Map<string, string>();

/**
 * Stand-in audio for the browser mock: a quiet 220 Hz hum of the right length (4 kHz 8-bit mono WAV, about 14 MB
 * per hour), so play, seek and line-following can be tried without the Rust side.
 */
function mockAudioUrl(meetings: MockMeeting[], path: string): string | null {
  if (!/\/audio\/[^/]+\.(m4a|wav)$/.test(path)) return null;
  const cached = audioUrls.get(path);
  if (cached) return cached;
  const m = meetings.find((x) => path.startsWith(`${x.detail.folder_path}/audio/`));
  const file = m?.detail.audio?.files.find((f) => path.endsWith(`/${f.file}`));
  if (!file || typeof URL.createObjectURL !== "function") return null;
  const rate = 4000;
  const n = Math.floor((file.duration_ms / 1000) * rate);
  const buf = new ArrayBuffer(44 + n);
  const v = new DataView(buf);
  const tag = (o: number, t: string) => { for (let i = 0; i < 4; i += 1) v.setUint8(o + i, t.charCodeAt(i)); };
  tag(0, "RIFF"); v.setUint32(4, 36 + n, true); tag(8, "WAVE"); tag(12, "fmt ");
  v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, rate, true); v.setUint32(28, rate, true); v.setUint16(32, 1, true); v.setUint16(34, 8, true);
  tag(36, "data"); v.setUint32(40, n, true);
  const bytes = new Uint8Array(buf, 44);
  const hz = file.stream === "mic" ? 330 : 220;
  for (let i = 0; i < n; i += 1) bytes[i] = 128 + Math.round(3 * Math.sin((2 * Math.PI * hz * i) / rate));
  const url = URL.createObjectURL(new Blob([buf], { type: "audio/wav" }));
  audioUrls.set(path, url);
  return url;
}
let calendarGranted = false;

const defaultSettings: Settings = {
  on_call: "always",
  record_shortcut: "Control+Alt+Super+R",
  show_menu_bar_timer: true,
  launch_at_login: true,
  snapshots_enabled: true,
  snapshot_interval_s: 5,
  snapshot_sensitivity: 3,
  snapshot_drop_repeats: true,
  read_speaker_names: true,
  diarize: true,
  engine: "orukeet",
  keep_audio: true,
  audio_retention: "30d",
  storage_location: "~/Library/Application Support/MeetingsTracker",
  onboarding_complete: true,
  accessibility_nudge_dismissed: false,
  on_call_zoom: "ask",
  on_call_meet: "ask",
  on_call_slack: "ask",
  min_call_seconds: 15,
  calendar_meetings_only: false,
};

const defaultAppearance: Appearance = {
  accent: "#007AFF",
  accent_text: "#FFFFFF",
  dark: typeof matchMedia === "function" ? matchMedia("(prefers-color-scheme: dark)").matches : false,
  reduce_motion: typeof matchMedia === "function" ? matchMedia("(prefers-reduced-motion: reduce)").matches : false,
  reduce_transparency: false,
  increase_contrast: false,
};

const MCP_BINARY = "/Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp";

function startOfDay(d: Date): Date {
  const x = new Date(d);
  x.setHours(0, 0, 0, 0);
  return x;
}

function startOfWeek(d: Date): Date {
  const x = startOfDay(d);
  const dow = (x.getDay() + 6) % 7; // Monday = 0
  x.setDate(x.getDate() - dow);
  return x;
}

function inScope(summary: MeetingSummary, scope: SidebarScope, now: Date): boolean {
  if (scope === "all") return true;
  const t = new Date(summary.started_at).getTime();
  if (scope === "today") return t >= startOfDay(now).getTime();
  return t >= startOfWeek(now).getTime();
}

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function snippet(text: string, terms: string[]): string {
  const lower = text.toLowerCase();
  let first = -1;
  for (const term of terms) {
    const i = lower.indexOf(term);
    if (i >= 0 && (first < 0 || i < first)) first = i;
  }
  const start = Math.max(0, first - 40);
  const end = Math.min(text.length, first + 80);
  let out = escapeHtml(text.slice(start, end));
  for (const term of terms) {
    const re = new RegExp(`(${term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")})`, "ig");
    out = out.replace(re, "<b>$1</b>");
  }
  return `${start > 0 ? "…" : ""}${out}${end < text.length ? "…" : ""}`;
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

class IpcRejection extends Error implements IpcError {
  code: IpcError["code"];
  constructor(code: IpcError["code"], message: string) {
    super(message);
    this.code = code;
  }
}

export function createMockBackend(): Backend {
  const bus = new EventBus();
  const rng = new Rng(7);
  const now = new Date();
  let meetings: MockMeeting[] = generateDataset({ now });
  let settings: Settings = { ...defaultSettings };
  let permissions: Permissions = { microphone: true, screen: true, accessibility: false, screen_needs_relaunch: false };
  let appearance: Appearance = { ...defaultAppearance };
  let uiState: UiState = {
    sidebar_collapsed: false,
    sidebar_width: 200,
    list_width: 320,
    scope: "all",
    selected_id: meetings[0]?.detail.id ?? null,
    scroll: {},
  };
  let detected: DetectedCall | null = null;
  let detectedBlocked = false;
  let live: LiveSimulator | null = null;
  const problems = new Map<ProblemCode, boolean>();
  const processing = new Map<string, MockMeeting["detail"]["processing"]>();
  const ignoredCalls = new Set<string>();
  let externalModels: { path: string; bytes: number } | null = null;
  const engines: ModelInfo[] = [
    { engine: "orukeet", name: "Orukeet v0.1.0", version: "0.1.0", bytes: 670_000_000, installed: true, live: true, downloadable: false, downloading: null },
    { engine: "whisper", name: "Whisper large-v3-turbo", version: "large-v3-turbo", bytes: 1_600_000_000, installed: false, live: false, downloadable: false, downloading: null },
  ];
  let downloadTimer: ReturnType<typeof setInterval> | null = null;
  let copyTimer: ReturnType<typeof setInterval> | null = null;
  let testRecording: LiveSimulator | null = null;
  let claudeDesktopConnected = false;

  const mcpConfig = (): McpConfig => ({
    desktop_json: `{\n  "mcpServers": { "meetings": {\n    "command": "${MCP_BINARY}"\n  } }\n}`,
    code_command: `claude mcp add meetings -- "${MCP_BINARY}"`,
    binary_path: MCP_BINARY,
    binary_present: true,
  });

  const findMeeting = (id: string): MockMeeting | undefined => meetings.find((m) => m.detail.id === id);

  const extras = createExtras({
    bus,
    meetings: () => meetings,
    livePosition: () => (live ? { id: live.meetingId, offsetMs: Date.now() - live.startedAt.getTime() } : null),
    reject: (code, message) => new IpcRejection(code, message),
  });
  /* Groups: definitions in order, plus which meetings the "user" filed by hand (rules leave those alone). */
  let groups: MockGroup[] = [
    { id: "g-one2one", name: "1:1s", colour_index: 0, icon: "person.fill", rules: { match: "any", conditions: [title("1:1")] } },
    { id: "g-syncs", name: "Team syncs", colour_index: 1, icon: "clock", rules: { match: "any", conditions: [title("sync"), title("planning"), title("retro")] } },
    { id: "g-clients", name: "Client calls", colour_index: 2, icon: "star.fill", rules: { match: "any", conditions: [title("customer"), title("vendor")] } },
    { id: "g-hiring", name: "Hiring", colour_index: 4, icon: "person", rules: emptyRules() },
  ];
  const filedByHand = new Set<string>();
  const refile = (): number => {
    let changed = 0;
    for (const m of meetings) {
      const d = m.detail;
      if (filedByHand.has(d.id)) {
        if (d.group_id === null || groups.some((g) => g.id === d.group_id)) continue;
        filedByHand.delete(d.id);
      }
      const next = firstMatch(summaryOf(d), groups)?.id ?? null;
      if (next !== d.group_id) {
        d.group_id = next;
        changed += 1;
      }
    }
    return changed;
  };
  refile();
  const groupList = (): GroupList => {
    const out = groups.map((g) => ({ ...g, meeting_count: meetings.filter((m) => m.detail.group_id === g.id).length }));
    return { groups: out, ungrouped: meetings.length - out.reduce((a, g) => a + g.meeting_count, 0) };
  };
  const groupsChanged = (): GroupList => {
    const list = groupList();
    bus.emit("groups://changed", list);
    return list;
  };
  const groupNameTaken = (name: string, except?: string): boolean => groups.some((g) => g.id !== except && g.name.toLowerCase() === name.toLowerCase());
  const cleanGroupName = (name: string): string => {
    const n = name.trim().split(/\s+/).filter(Boolean).join(" ").slice(0, 60);
    if (!n) throw new IpcRejection("unknown", "A group needs a name");
    return n;
  };

  const streams = (): Streams => ({
    mic: permissions.microphone && !problems.get("mic_revoked"),
    system: permissions.screen && !problems.get("screen_revoked") && !problems.get("audio_tap"),
    snapshots: permissions.screen && settings.snapshots_enabled && !problems.get("screen_revoked") && !problems.get("frames_sidecar") && !problems.get("disk_low"),
    names: permissions.accessibility && settings.read_speaker_names && !problems.get("ax_adapter"),
  });

  const activeProblem = () => {
    const order: ProblemCode[] = ["screen_revoked", "disk_full", "disk_low", "audio_tap", "mic_revoked", "model_missing", "frames_sidecar", "ax_adapter", "diarization_failed"];
    for (const code of order) if (problems.get(code)) return problemCatalog[code];
    return undefined;
  };

  const storage = (): StorageInfo => {
    const snaps = meetings.reduce((a, m) => a + m.frames.length * 190_000, 0) + 27_900_000_000;
    const trans = meetings.reduce((a, m) => a + m.segments.length * 180, 0) + 400_000_000;
    const audio = 2_700_000_000;
    return {
      location: settings.storage_location,
      used_bytes: snaps + trans + audio,
      free_bytes: 494_000_000_000,
      snapshots_bytes: snaps,
      transcripts_bytes: trans,
      audio_bytes: audio,
    };
  };

  const showHud = (payload: HudShowEvent) => bus.emit("hud://show", payload);

  const recordingState = (): RecordingStateSnapshot => {
    if (live) {
      const snap = live.snapshotState();
      const p = activeProblem();
      return p ? { ...snap, problem: p } : snap;
    }
    const pending = [...processing.keys()][0];
    if (pending) return { state: "processing", meeting_id: pending, streams: streams() };
    if (detected) {
      const p = activeProblem();
      return { state: "detected", call: detected, streams: streams(), ...(p ? { problem: p } : {}) };
    }
    const p = activeProblem();
    return { state: "idle", streams: streams(), ...(p ? { problem: p } : {}) };
  };

  const startRecording = async (callId?: string): Promise<void> => {
    if (!permissions.screen) throw new IpcRejection("screen_permission", "Screen Recording is off");
    if (live) return;
    const call = callId && detected && detected.call_id === callId ? detected : detected;
    live = new LiveSimulator({
      bus,
      rng,
      call,
      streams: streams(),
      onProcessing: (id, stage) => processing.set(id, stage),
      onReady: (meeting) => {
        processing.delete(meeting.detail.id);
        meetings = [meeting, ...meetings.filter((m) => m.detail.id !== meeting.detail.id)];
        live = null;
        showHud({ variant: "saved", meeting: summaryOf(meeting.detail), auto_dismiss_ms: 8000 });
      },
    });
    detected = null;
    live.start();
    showHud({ variant: "recording", ...(call ? { call } : {}), auto_dismiss_ms: 4000 });
  };

  const stopRecording = async (): Promise<void> => {
    if (!live) return;
    const wasCall = live.app === "teams";
    live.finish();
    if (wasCall && live && rng.chance(1)) {
      // Stop pressed while the call continues: the grey Detected row reappears (UI-SPEC §3 phase 10).
      detected = { call_id: `call_${Date.now().toString(36)}`, app: "teams", title: "Q4 planning", participant_count: 3, detected_at: new Date().toISOString(), in_progress_at_launch: false };
      bus.emit("call://detected", { ...detected, while_recording: false, can_record: permissions.screen, ...(permissions.screen ? {} : { blocked_reason: "screen_permission" as const }) });
    }
  };

  /** A small stand-in for the real query language (docs/SEARCH.md): filters, "phrases", -exclusions. */
  const search = (query: string, scope: SidebarScope | "all"): CommandResult<"search"> => {
    const chips: { key: string; value: string; raw: string }[] = [];
    const notes: string[] = [];
    const terms: string[] = [];
    const excluded: string[] = [];
    const speakers: string[] = [];
    const apps: string[] = [];
    const kinds: SearchHit["kind"][] = [];
    let after = -Infinity;
    let before = Infinity;
    const day = (v: string): [number, number] | null => {
      const d = startOfDay(now);
      if (v === "today") return [d.getTime(), d.getTime() + 86_400_000];
      if (v === "yesterday") return [d.getTime() - 86_400_000, d.getTime()];
      const rel = /^(\d+)([dwm])$/.exec(v);
      if (rel) return [d.getTime() - Number(rel[1]) * { d: 1, w: 7, m: 30 }[rel[2] as "d" | "w" | "m"] * 86_400_000, d.getTime() + 86_400_000];
      const t = /^\d{4}-\d{2}-\d{2}$/.test(v) ? new Date(`${v}T00:00:00`).getTime() : NaN;
      return Number.isNaN(t) ? null : [t, t + 86_400_000];
    };
    for (const m of query.matchAll(/(-?)(?:([a-z]+):)?(?:"([^"]*)"?|(\S+))/gi)) {
      const [raw, neg, key, quoted, bare] = m;
      const value = (quoted ?? bare ?? "").trim();
      if (!value) continue;
      const k = key?.toLowerCase();
      if (k === "speaker" || k === "by") {
        speakers.push(value.toLowerCase());
        chips.push({ key: "speaker", value, raw });
      } else if (k === "app") {
        apps.push(value.toLowerCase());
        chips.push({ key: "app", value, raw });
      } else if (k === "group") {
        chips.push({ key: "group", value, raw });
        notes.push("This library has no meeting groups yet, so the group filter matches nothing.");
        after = Infinity;
      } else if (k === "in") {
        const kind = /^(slide|screen|frame|snap)/i.test(value) ? "frame" : /^title/i.test(value) ? "title" : "segment";
        kinds.push(kind);
        chips.push({ key: "in", value, raw });
      } else if (k === "after" || k === "since" || k === "before" || k === "on" || k === "date") {
        const span = day(value.toLowerCase());
        if (!span) notes.push(`Could not read “${value}” as a date; try 2026-11-03, today or 7d.`);
        else if (k === "before") before = Math.min(before, span[0]);
        else if (k === "on" || k === "date") [after, before] = [Math.max(after, span[0]), Math.min(before, span[1])];
        else after = Math.max(after, span[0]);
        if (span) chips.push({ key: k === "since" ? "after" : k === "date" ? "on" : k, value, raw });
      } else {
        const words = (key ? `${key}:${value}` : value).toLowerCase();
        if (neg) excluded.push(words);
        else terms.push(words);
      }
    }
    const info = { terms, chips, semantic: false, notes };
    const filtered = chips.length > 0;
    if (terms.length === 0 && !filtered) return { groups: [], meetings: 0, hits: 0, info };
    const wants = (kind: SearchHit["kind"]): boolean => kinds.length === 0 || kinds.includes(kind);
    const ok = (text: string): boolean => {
      const lower = text.toLowerCase();
      return terms.every((t) => lower.includes(t)) && !excluded.some((t) => lower.includes(t));
    };
    const groups: SearchGroup[] = [];
    let hitTotal = 0;
    for (const m of meetings) {
      const summary = summaryOf(m.detail);
      const started = new Date(summary.started_at).getTime();
      if (!inScope(summary, scope, now) || started < after || started >= before) continue;
      if (apps.length && !apps.some((a) => summary.app.startsWith(a))) continue;
      const nameOf = (key: string): string => {
        const sp = m.detail.speakers.find((s) => s.key === key);
        return sp?.name ?? `Speaker ${(sp?.colour_index ?? 0) + 1}`;
      };
      const bySpeaker = (key: string): boolean => speakers.length === 0 || speakers.some((s) => nameOf(key).toLowerCase().includes(s));
      if (speakers.length && !m.segments.some((seg) => bySpeaker(seg.speaker_key))) continue;
      const hits: SearchHit[] = [];
      if (terms.length === 0) {
        groups.push({ meeting: summary, hits, total: 0 });
        continue;
      }
      if (wants("title") && summary.title && ok(summary.title)) {
        hits.push({ meeting_id: summary.id, offset_ms: 0, speaker: "", snippet_html: snippet(summary.title, terms), kind: "title", matched: "keyword" });
      }
      for (const seg of wants("segment") ? m.segments : []) {
        if (ok(seg.text) && bySpeaker(seg.speaker_key)) {
          hits.push({ meeting_id: summary.id, offset_ms: seg.offset_ms, speaker: nameOf(seg.speaker_key), snippet_html: snippet(seg.text, terms), kind: "segment", matched: "keyword" });
        }
      }
      const seenTitles = new Set<string>();
      for (const f of wants("frame") ? m.frames : []) {
        const title = f.window_title ?? "";
        if (title && ok(title) && !seenTitles.has(title)) {
          seenTitles.add(title);
          hits.push({ meeting_id: summary.id, offset_ms: f.offset_ms, speaker: "", snippet_html: snippet(title, terms), kind: "frame", matched: "keyword", frame_file: f.path.split("/").pop() ?? null });
        }
      }
      if (hits.length) {
        hits.sort((a, b) => a.offset_ms - b.offset_ms);
        groups.push({ meeting: summary, hits: hits.slice(0, 8), total: hits.length });
        hitTotal += hits.length;
      }
    }
    return { groups, meetings: groups.length, hits: hitTotal, info };
  };

  const searchFacets = (): CommandResult<"search_facets"> => {
    const counts = new Map<string, number>();
    for (const m of meetings) for (const sp of m.detail.speakers) if (sp.name && sp.key !== "me") counts.set(sp.name, (counts.get(sp.name) ?? 0) + 1);
    const speakers = [...counts].map(([value, n]) => ({ value, meetings: n })).sort((a, b) => b.meetings - a.meetings || a.value.localeCompare(b.value));
    return { speakers, apps: [{ value: "teams", meetings: meetings.length }], groups: [], semantic_ready: false, semantic_pending: 0 };
  };

  async function invoke<K extends CommandName>(command: K, args: CommandArgs<K>): Promise<CommandResult<K>> {
    const a = args as never;
    const result = await dispatch(command, a);
    return result as CommandResult<K>;
  }

  async function dispatch<K extends CommandName>(command: K, args: CommandArgs<K>): Promise<unknown> {
    await sleep(command.startsWith("get_") || command === "list_meetings" ? 12 : 0);
    switch (command) {
      case "list_meetings": {
        const { scope, group_id } = args as CommandArgs<"list_meetings">;
        const rows = meetings
          .map((m) => ({ ...summaryOf(m.detail), processing: processing.get(m.detail.id) ?? null }))
          .filter((s) => inScope(s, scope, now) && (!group_id || s.group_id === group_id));
        return { rows, count: meetings.length, bytes: meetings.reduce((acc, m) => acc + bytesOf(m), 0) + 27_900_000_000 };
      }
      case "get_meeting": {
        const { id } = args as CommandArgs<"get_meeting">;
        if (live && live.meetingId === id) return live.detail();
        const m = findMeeting(id);
        if (!m) throw new IpcRejection("not_found", `No meeting ${id}`);
        return { ...m.detail, processing: processing.get(id) ?? null } satisfies MeetingDetail;
      }
      case "get_transcript": {
        const { id, from_ms, to_ms } = args as CommandArgs<"get_transcript">;
        const segs: Segment[] = live && live.meetingId === id ? live.getSegments() : findMeeting(id)?.segments ?? [];
        return segs.filter((s) => (from_ms === undefined || s.offset_ms >= from_ms) && (to_ms === undefined || s.offset_ms < to_ms));
      }
      case "get_frames": {
        const { id } = args as CommandArgs<"get_frames">;
        const frames: Frame[] = live && live.meetingId === id ? live.getFrames() : findMeeting(id)?.frames ?? [];
        return frames;
      }
      case "search": {
        const { query, scope } = args as CommandArgs<"search">;
        return search(query, scope);
      }
      case "search_facets":
        return searchFacets();
      case "get_recording_state":
        return recordingState();
      case "get_recent_segments": {
        const { id, limit } = args as CommandArgs<"get_recent_segments">;
        const segs = live && live.meetingId === id ? live.getSegments() : findMeeting(id)?.segments ?? [];
        return segs.slice(-limit);
      }
      case "get_suggestions": {
        const { meeting_id } = args as CommandArgs<"get_suggestions">;
        const m = findMeeting(meeting_id);
        const inCall = (m?.detail.speakers ?? []).filter((s) => s.name && s.key !== "mic").map((s) => s.name as string);
        const recent = new Map<string, number>();
        for (const other of meetings.slice(0, 30)) for (const p of other.detail.participants) if (p !== "Me") recent.set(p, (recent.get(p) ?? 0) + 1);
        const out: Suggestion[] = inCall.map((name) => ({ name, origin: "this_call", meetings: recent.get(name) ?? 1 }));
        for (const [name, n] of [...recent.entries()].sort((x, y) => y[1] - x[1])) if (!inCall.includes(name)) out.push({ name, origin: "recent", meetings: n });
        return out.slice(0, 8);
      }
      case "get_settings":
        return { ...settings };
      case "get_permissions":
        return { ...permissions };
      case "get_models":
        return { engines: engines.map((e) => ({ ...e })), speaker_models_installed: true, external: externalModels, active_engine: settings.engine };
      case "get_storage":
        return storage();
      case "clean_snapshots": {
        await sleep(900);
        return { meetings: 14, frames: 212, bytes: 212 * 190_000, unread: 0 };
      }
      case "get_mcp_config":
        return mcpConfig();
      case "check_mcp":
        await sleep(600);
        return { ok: true, version: "1.0", meetings: meetings.length };
      case "get_appearance":
        return { ...appearance };
      case "get_ui_state":
        return { ...uiState, scroll: { ...uiState.scroll } };

      case "start_recording": {
        const { call_id } = args as CommandArgs<"start_recording">;
        await startRecording(call_id);
        return undefined;
      }
      case "stop_recording":
        await stopRecording();
        return undefined;
      case "keep_recording":
        live?.cancelGrace();
        return undefined;
      case "ignore_call": {
        const { call_id } = args as CommandArgs<"ignore_call">;
        ignoredCalls.add(call_id);
        if (detected?.call_id === call_id) detected = null;
        bus.emit("call://ignored", { call_id });
        bus.emit("hud://hide", undefined);
        return undefined;
      }
      case "switch_recording": {
        const { call_id } = args as CommandArgs<"switch_recording">;
        if (live) live.finish();
        live = null;
        detected = { call_id, app: "teams", title: "Vendor review", participant_count: 4, detected_at: new Date().toISOString(), in_progress_at_launch: false };
        await startRecording(call_id);
        return undefined;
      }
      case "set_title": {
        const { id, title } = args as CommandArgs<"set_title">;
        const m = findMeeting(id);
        if (m) {
          m.detail.title = title && title.trim() ? title.trim() : null;
          bus.emit("meeting://updated", summaryOf(m.detail));
        }
        return undefined;
      }
      case "rename_speaker": {
        const { id, speaker_key, name, segment_id, segment_ids } = args as CommandArgs<"rename_speaker">;
        const isLive = live !== null && live.meetingId === id;
        const m = isLive ? null : findMeeting(id);
        const target = isLive && live ? live : m ? { speakers: m.detail.speakers, segments: m.segments } : null;
        if (!target) return undefined;
        const only = segment_ids ?? (segment_id ? [segment_id] : null);
        const relabels: { segment_id: string; speaker_key: string }[] = [];
        const existing = target.speakers.find((s) => s.name === name && s.key !== speaker_key);
        if (only) {
          const picked = target.segments.filter((s) => only.includes(s.id));
          if (picked.length) {
            let dest = existing;
            if (!dest) {
              const used = new Set(target.speakers.map((s) => s.colour_index));
              let colour = target.speakers.length % 8;
              for (let c = 1; c < 8; c += 1) if (!used.has(c)) { colour = c; break; }
              dest = { key: `spk_user_${Date.now().toString(36)}`, name, colour_index: colour, source: "user", segment_count: 0, speech_ms: 0 };
              target.speakers.push(dest);
            }
            for (const seg of picked) {
              seg.speaker_key = dest.key;
              relabels.push({ segment_id: seg.id, speaker_key: dest.key });
            }
          }
        } else {
          const sp = target.speakers.find((s) => s.key === speaker_key);
          if (sp) {
            if (existing) {
              for (const seg of target.segments) if (seg.speaker_key === speaker_key) { seg.speaker_key = existing.key; relabels.push({ segment_id: seg.id, speaker_key: existing.key }); }
              target.speakers.splice(target.speakers.indexOf(sp), 1);
              existing.source = "user";
            } else {
              sp.name = name;
              sp.source = "user";
            }
          }
        }
        for (const s of target.speakers) { s.segment_count = 0; s.speech_ms = 0; }
        for (const seg of target.segments) { const s = target.speakers.find((x) => x.key === seg.speaker_key); if (s) { s.segment_count += 1; s.speech_ms += seg.duration_ms; } }
        bus.emit("meeting://speakers_updated", { meeting_id: id, speakers: target.speakers.map((s) => ({ ...s })), relabels });
        if (m) {
          m.detail.participants = [...m.detail.speakers.filter((s) => s.key !== "mic" && s.name).map((s) => s.name as string), "Me"];
          bus.emit("meeting://updated", summaryOf(m.detail));
        } else if (live) bus.emit("meeting://updated", live.summary());
        return undefined;
      }
      case "rerun_diarization": {
        const { id } = args as CommandArgs<"rerun_diarization">;
        const m = findMeeting(id);
        if (!m) return undefined;
        processing.set(id, "diarizing");
        bus.emit("meeting://processing", { meeting_id: id, stage: "diarizing", progress: 0 });
        setTimeout(() => bus.emit("meeting://processing", { meeting_id: id, stage: "diarizing", progress: 0.5 }), 2500);
        setTimeout(() => {
          processing.delete(id);
          bus.emit("meeting://speakers_updated", { meeting_id: id, speakers: m.detail.speakers.map((s) => ({ ...s })), relabels: [] });
          bus.emit("meeting://ready", { meeting_id: id, ...summaryOf(m.detail) });
        }, 5000);
        return undefined;
      }
      case "set_audio_pinned": {
        const { id, pinned } = args as CommandArgs<"set_audio_pinned">;
        const m = findMeeting(id);
        if (!m) throw new IpcRejection("not_found", `No meeting ${id}`);
        if (m.detail.audio) m.detail.audio = { ...m.detail.audio, pinned };
        return { ...m.detail, processing: processing.get(id) ?? null };
      }
      case "delete_meeting_audio": {
        const { id } = args as CommandArgs<"delete_meeting_audio">;
        const m = findMeeting(id);
        if (!m) throw new IpcRejection("not_found", `No meeting ${id}`);
        const ok = typeof confirm === "function" ? confirm("Delete this meeting’s audio?\n\nThe transcript and snapshots stay.") : true;
        if (ok && m.detail.audio) {
          m.detail.audio = { files: [], pinned: false, purged_at: new Date().toISOString(), purge_reason: "user" };
          m.detail.has_audio = false;
        }
        return { ...m.detail, processing: processing.get(id) ?? null };
      }
      case "preview_audio_cleanup":
      case "confirm_audio_cleanup": {
        const { retention } = args as CommandArgs<"preview_audio_cleanup">;
        const days = retention === "7d" ? 7 : retention === "30d" ? 30 : retention === "90d" ? 90 : retention === "off" ? 0 : null;
        const hit = days === null ? [] : meetings.filter((m) => m.detail.audio && m.detail.audio.files.length > 0 && !m.detail.audio.pinned && now.getTime() - Date.parse(m.detail.started_at) > days * 86_400_000);
        const bytes = hit.reduce((acc, m) => acc + (m.detail.audio?.files.reduce((a, f) => a + f.bytes, 0) ?? 0), 0);
        if (command === "preview_audio_cleanup") return { meetings: hit.length, bytes };
        if (hit.length === 0) return true;
        const ok = typeof confirm === "function" ? confirm(`Remove the audio of ${hit.length} meeting${hit.length === 1 ? "" : "s"}?`) : true;
        if (ok) for (const m of hit) { m.detail.audio = { files: [], pinned: false, purged_at: new Date().toISOString(), purge_reason: "retention" }; m.detail.has_audio = false; }
        return ok;
      }
      case "reprocess_meeting": {
        const { id, mode } = args as CommandArgs<"reprocess_meeting">;
        const m = findMeeting(id);
        if (!m) return undefined;
        m.detail.has_backup = true;
        const stages: ProcessingStage[] = mode === "transcript" ? ["transcribing", "diarizing", "indexing"] : ["diarizing", "indexing"];
        stages.forEach((stage, i) => {
          setTimeout(() => {
            processing.set(id, stage);
            bus.emit("meeting://processing", { meeting_id: id, stage, progress: 0.3 });
          }, i * 2000);
        });
        setTimeout(() => {
          processing.delete(id);
          bus.emit("meeting://ready", { meeting_id: id, ...summaryOf(m.detail) });
        }, stages.length * 2000);
        return undefined;
      }
      case "restore_previous_transcript": {
        const { id } = args as CommandArgs<"restore_previous_transcript">;
        const m = findMeeting(id);
        if (!m || !m.detail.has_backup) return false;
        m.detail.has_backup = false;
        bus.emit("meeting://ready", { meeting_id: id, ...summaryOf(m.detail) });
        return true;
      }
      case "delete_meeting": {
        const { id } = args as CommandArgs<"delete_meeting">;
        const m = findMeeting(id);
        if (!m) return { deleted: false };
        const ok = typeof confirm === "function" ? confirm(`Delete “${m.detail.title ?? "Teams call"}”?\n\nThe transcript and ${m.frames.length} snapshots will be moved to the Trash.`) : true;
        if (!ok) return { deleted: false };
        meetings = meetings.filter((x) => x.detail.id !== id);
        bus.emit("meeting://deleted", { meeting_id: id });
        bus.emit("storage://changed", storage());
        return { deleted: true };
      }
      case "list_groups":
        return groupList();
      case "create_group": {
        const a = args as CommandArgs<"create_group">;
        const name = cleanGroupName(a.name);
        if (groupNameTaken(name)) throw new IpcRejection("unknown", `There is already a group called “${name}”`);
        const g: MockGroup = { id: `g-${Date.now().toString(36)}`, name, colour_index: a.colour_index ?? groups.length % 8, icon: a.icon || null, rules: cleanRules((a.rules as GroupRules | undefined) ?? emptyRules()) };
        groups = [...groups, g];
        refile();
        return groupsChanged().groups.find((x) => x.id === g.id);
      }
      case "update_group": {
        const a = args as CommandArgs<"update_group">;
        const g = groups.find((x) => x.id === a.id);
        if (!g) throw new IpcRejection("unknown", `No group ${a.id}`);
        const name = a.name === undefined ? g.name : cleanGroupName(a.name);
        if (groupNameTaken(name, g.id)) throw new IpcRejection("unknown", `There is already a group called “${name}”`);
        const next: MockGroup = { ...g, name, colour_index: a.colour_index ?? g.colour_index, icon: a.icon === undefined ? g.icon : a.icon || null, rules: a.rules ? cleanRules(a.rules) : g.rules };
        groups = groups.map((x) => (x.id === g.id ? next : x));
        refile();
        return groupsChanged().groups.find((x) => x.id === g.id);
      }
      case "delete_group": {
        const { id } = args as CommandArgs<"delete_group">;
        const g = groups.find((x) => x.id === id);
        if (!g) return { deleted: false };
        const n = meetings.filter((m) => m.detail.group_id === id).length;
        const ok = n === 0 || typeof confirm !== "function" || confirm(`Delete the group “${g.name}”?\n\nIts ${n === 1 ? "meeting stays" : `${n} meetings stay`} in your library. Only the group is removed.`);
        if (!ok) return { deleted: false };
        groups = groups.filter((x) => x.id !== id);
        if (live && live.groupId === id) live.groupId = null;
        refile();
        groupsChanged();
        return { deleted: true };
      }
      case "reorder_groups": {
        const { ids } = args as CommandArgs<"reorder_groups">;
        const named = ids.flatMap((id) => groups.filter((g) => g.id === id));
        groups = [...named, ...groups.filter((g) => !ids.includes(g.id))];
        refile();
        return groupsChanged();
      }
      case "set_meeting_group": {
        const { id, group_id } = args as CommandArgs<"set_meeting_group">;
        if (group_id !== null && !groups.some((g) => g.id === group_id)) throw new IpcRejection("unknown", `No group ${group_id}`);
        if (live && live.meetingId === id) {
          live.groupId = group_id;
          bus.emit("meeting://updated", live.summary());
        } else {
          const m = findMeeting(id);
          if (!m) throw new IpcRejection("not_found", `No meeting ${id}`);
          m.detail.group_id = group_id;
          filedByHand.add(id);
          bus.emit("meeting://updated", summaryOf(m.detail));
        }
        groupsChanged();
        return undefined;
      }
      case "apply_group_rules": {
        const changed = refile();
        groupsChanged();
        return { changed };
      }
      case "add_starter_groups": {
        for (const s of starterGroups) {
          if (!groupNameTaken(s.name)) groups = [...groups, { ...s, id: `g-${groups.length}${Date.now().toString(36)}`, colour_index: groups.length % 8 }];
        }
        refile();
        return groupsChanged();
      }
      case "export_markdown":
      case "reveal_in_finder":
      case "reveal_path":
      case "open_settings":
      case "open_onboarding":
      case "close_onboarding":
      case "relaunch":
      case "open_logs":
      case "report_issue":
      case "open_privacy_pane":
      case "open_calendar_privacy_pane":
      case "request_permission":
      case "show_main_window":
        if (command === "request_permission") controls.setPermission((args as CommandArgs<"request_permission">).kind, true);
        if (command === "show_main_window") {
          const { meeting_id } = args as CommandArgs<"show_main_window">;
          if (meeting_id) bus.emit("ui://open_meeting", { meeting_id });
        }
        return undefined;
      case "copy_transcript": {
        const { id, for_claude } = args as CommandArgs<"copy_transcript">;
        const m = findMeeting(id);
        if (!m) return undefined;
        const lines: string[] = [];
        let fi = 0;
        for (const seg of m.segments) {
          while (for_claude && fi < m.frames.length && (m.frames[fi] as Frame).offset_ms <= seg.offset_ms) {
            const f = m.frames[fi] as Frame;
            lines.push(`![${fmt(f.offset_ms)}](frames/${f.index.toString().padStart(6, "0")}.jpg)`);
            fi += 1;
          }
          const sp = m.detail.speakers.find((s) => s.key === seg.speaker_key);
          lines.push(`[${fmt(seg.offset_ms)}] ${sp?.name ?? "Speaker"}: ${seg.text}`);
        }
        await writeClipboard(lines.join("\n"));
        return undefined;
      }
      case "copy_text": {
        const { text } = args as CommandArgs<"copy_text">;
        await writeClipboard(text);
        return undefined;
      }
      case "save_frame": {
        const { id, index } = args as CommandArgs<"save_frame">;
        const m = findMeeting(id);
        const f = m?.frames[index];
        return `~/Downloads/${m?.detail.title ?? "Teams call"} — ${fmt(f?.offset_ms ?? 0).replace(":", "-")}.jpg`;
      }
      case "set_settings": {
        const patch = args as CommandArgs<"set_settings">;
        settings = { ...settings, ...patch };
        if (patch.audio_retention !== undefined) settings.keep_audio = patch.audio_retention !== "off";
        else if (patch.keep_audio !== undefined) settings.audio_retention = patch.keep_audio ? "forever" : "off";
        bus.emit("settings://changed", { ...settings });
        return undefined;
      }
      case "link_external_models":
      case "copy_external_models": {
        if (command === "copy_external_models") {
          if (copyTimer) return undefined;
          let bytes = 0;
          const total = externalModels?.bytes ?? 1_100_000_000;
          copyTimer = setInterval(() => {
            bytes = Math.min(total, bytes + total / 12);
            bus.emit("models://progress", { engine: "orukeet", bytes, total, eta_s: Math.round((total - bytes) / (total / 6)), done: bytes >= total });
            if (bytes >= total) {
              if (copyTimer) clearInterval(copyTimer);
              copyTimer = null;
              externalModels = null;
            }
          }, 500);
        } else externalModels = null;
        return undefined;
      }
      case "cancel_copy_external_models": {
        if (!copyTimer) return undefined;
        clearInterval(copyTimer);
        copyTimer = null;
        const total = externalModels?.bytes ?? 1_100_000_000;
        bus.emit("models://progress", { engine: "orukeet", bytes: 0, total, eta_s: null, done: true, error: "cancelled" });
        return undefined;
      }
      case "get_claude_desktop_status":
        return { installed: true, connected: claudeDesktopConnected, config_path: "~/Library/Application Support/Claude/claude_desktop_config.json" };
      case "connect_claude_desktop":
        await sleep(300);
        claudeDesktopConnected = true;
        return { installed: true, connected: true, config_path: "~/Library/Application Support/Claude/claude_desktop_config.json" };
      case "reinstall_mcp":
        await sleep(400);
        return mcpConfig();
      case "install_mcp": {
        const { target } = args as CommandArgs<"install_mcp">;
        await sleep(700);
        return target === "claude-code"
          ? { ok: true, target, message: "Claude Code can now read your meetings. Start a new Claude Code session to use it." }
          : { ok: true, target, message: "Claude Desktop is showing the extension. Press Install there.", path: "/mock/meetings-tracker.mcpb" };
      }
      case "get_app_info":
        return { name: "Meetings Tracker", version: "0.1.0", build: "mock" };
      case "calendar_status":
        return { authorized: calendarGranted, status: calendarGranted ? "authorized" : "not_determined" };
      case "request_calendar_access":
        calendarGranted = true;
        return { authorized: true, status: "authorized" };
      case "download_model": {
        const { engine } = args as CommandArgs<"download_model">;
        const model = engines.find((e) => e.engine === engine);
        if (!model || model.installed || downloadTimer) return undefined;
        let bytes = 0;
        model.downloading = { bytes: 0, total: model.bytes, eta_s: 120 };
        downloadTimer = setInterval(() => {
          bytes = Math.min(model.bytes, bytes + model.bytes / 40);
          const eta = Math.round((model.bytes - bytes) / (model.bytes / 20));
          model.downloading = { bytes, total: model.bytes, eta_s: eta };
          const done = bytes >= model.bytes;
          bus.emit("models://progress", { engine, bytes, total: model.bytes, eta_s: done ? 0 : eta, done });
          if (done) { model.installed = true; model.downloading = null; if (downloadTimer) clearInterval(downloadTimer); downloadTimer = null; }
        }, 500);
        return undefined;
      }
      case "cancel_download": {
        const { engine } = args as CommandArgs<"cancel_download">;
        const model = engines.find((e) => e.engine === engine);
        if (downloadTimer) clearInterval(downloadTimer);
        downloadTimer = null;
        if (model) model.downloading = null;
        return undefined;
      }
      case "set_active_engine": {
        const { engine } = args as CommandArgs<"set_active_engine">;
        settings = { ...settings, engine };
        bus.emit("settings://changed", { ...settings });
        return undefined;
      }
      case "choose_storage_location":
        return null;
      case "set_ui_state": {
        const patch = args as CommandArgs<"set_ui_state">;
        uiState = { ...uiState, ...patch, scroll: { ...uiState.scroll, ...patch.scroll } };
        return undefined;
      }
      case "subscribe_levels":
        live?.setLevelsSubscribed(true);
        return undefined;
      case "unsubscribe_levels":
        live?.setLevelsSubscribed(false);
        return undefined;
      case "hud_action": {
        const { variant, action } = args as CommandArgs<"hud_action">;
        if (action === "close") { bus.emit("hud://hide", undefined); return undefined; }
        if (variant === "grace") {
          if (action === "primary") live?.cancelGrace();
          bus.emit("hud://hide", undefined);
          return undefined;
        }
        if (variant === "detected" && action === "primary") await startRecording(detected?.call_id);
        else if (variant === "detected" && action === "secondary" && detected) await dispatch("ignore_call", { call_id: detected.call_id });
        else if (variant === "recording" && action === "primary") await stopRecording();
        else if (variant === "saved" && action === "primary" && meetings[0]) bus.emit("ui://open_meeting", { meeting_id: meetings[0].detail.id });
        else if (variant === "newCall" && action === "primary") await dispatch("switch_recording", { call_id: `call_${Date.now().toString(36)}` });
        bus.emit("hud://hide", undefined);
        return undefined;
      }
      case "start_test_recording": {
        if (testRecording) return undefined;
        // 10 s capture reported under meeting_id "test" (UI-SPEC 10.3): normal transcript events, then `test://done`.
        const test = new LiveSimulator({ bus, rng, call: null, streams: streams(), onProcessing: () => undefined, onReady: () => undefined, test: { meetingId: "test" } });
        testRecording = test;
        test.start();
        setTimeout(() => {
          const segs = test.endTest().map((s) => ({ ...s }));
          testRecording = null;
          bus.emit("test://done", { segments: segs.length ? segs : [{ id: "test_s0", offset_ms: 800, duration_ms: 3200, source: "mic", speaker_key: "mic", text: "Testing, one two three. This is what a transcript looks like.", final: true }] });
        }, 10_000);
        return undefined;
      }
    }
    const extra = extras.dispatch(command, args);
    if (extra !== NOT_HANDLED) return extra;
    throw new IpcRejection("unknown", `Unknown command ${String(command)}`);
  }

  const fmt = (ms: number): string => {
    const total = Math.floor(ms / 1000);
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    const mm = h > 0 ? `${h}:${m.toString().padStart(2, "0")}` : `${m.toString().padStart(2, "0")}`;
    return `${mm}:${s.toString().padStart(2, "0")}`;
  };

  async function writeClipboard(text: string): Promise<void> {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard) await navigator.clipboard.writeText(text);
    } catch {
      /* clipboard unavailable outside a user gesture; ignore in mock */
    }
  }

  const controls: MockControls = {
    detectCall(options) {
      const blocked = options?.blocked ?? !permissions.screen;
      detectedBlocked = blocked;
      detected = {
        call_id: `call_${Date.now().toString(36)}`,
        app: "teams",
        title: options?.title === undefined ? "Q4 planning" : options.title,
        participant_count: options?.participants === undefined ? 3 : options.participants,
        detected_at: new Date().toISOString(),
        in_progress_at_launch: false,
      };
      const whileRecording = live !== null;
      bus.emit("call://detected", { ...detected, while_recording: whileRecording, can_record: !blocked, ...(blocked ? { blocked_reason: "screen_permission" as const } : {}) });
      if (whileRecording) showHud({ variant: "newCall", call: detected, auto_dismiss_ms: 20_000 });
      else if (blocked) showHud({ variant: "blocked", call: detected, auto_dismiss_ms: null });
      else if (settings.on_call === "ask") showHud({ variant: "detected", call: detected, auto_dismiss_ms: 20_000 });
      else if (settings.on_call === "always") void startRecording(detected.call_id);
    },
    endCall() {
      if (live && live.phase === "recording") {
        live.beginGrace();
        if (live.graceEndsAt) showHud({ variant: "grace", meeting: live.summary(), grace_ends_at: live.graceEndsAt.toISOString(), auto_dismiss_ms: null });
      }
      else if (detected) {
        const id = detected.call_id;
        detected = null;
        bus.emit("call://ended", { call_id: id });
        bus.emit("hud://hide", undefined);
      }
    },
    startRecording: () => startRecording(),
    stopRecording,
    raiseProblem(code) {
      problems.set(code, true);
      const p = problemCatalog[code];
      if (live) {
        if (p.affects.includes("system_audio")) live.setStream("system", false);
        if (p.affects.includes("snapshots")) live.setStream("snapshots", false);
        if (p.affects.includes("mic")) live.setStream("mic", false);
        if (p.affects.includes("names")) live.setStream("names", false);
      }
      if (code === "screen_revoked") permissions = { ...permissions, screen: false };
      if (code === "mic_revoked") permissions = { ...permissions, microphone: false };
      bus.emit("problem://raised", { ...p, ...(live ? { meeting_id: live.meetingId } : {}) });
      showHud({ variant: "problem", problem: p, auto_dismiss_ms: null });
    },
    clearProblem(code) {
      if (!problems.get(code)) return;
      problems.delete(code);
      if (code === "screen_revoked") permissions = { ...permissions, screen: true };
      if (code === "mic_revoked") permissions = { ...permissions, microphone: true };
      if (live) {
        const s = streams();
        live.setStream("system", s.system);
        live.setStream("snapshots", s.snapshots);
        live.setStream("mic", s.mic);
        live.setStream("names", s.names);
      }
      bus.emit("problem://cleared", { code });
    },
    setPermission(kind, granted) {
      permissions = { ...permissions, [kind]: granted };
      bus.emit("permission://changed", { kind, granted, needs_relaunch: false });
      if (kind === "screen" && granted && detected && detectedBlocked) {
        detectedBlocked = false;
        showHud({ variant: "detected", call: detected, auto_dismiss_ms: 20_000 });
      }
    },
    setAppearance(patch) {
      appearance = { ...appearance, ...patch };
      bus.emit("system://appearance", { ...appearance });
    },
    foundExternalModels() {
      externalModels = { path: "~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0", bytes: 1_100_000_000 };
      bus.emit("models://found_external", externalModels);
    },
    showHud,
    hideHud: () => bus.emit("hud://hide", undefined),
    openMeeting(meetingId, offsetMs) {
      bus.emit("ui://open_meeting", { meeting_id: meetingId, ...(offsetMs === undefined ? {} : { offset_ms: offsetMs }) });
    },
    recoverMeeting() {
      const m = meetings[0];
      if (!m) return;
      m.detail.recovered = true;
      bus.emit("meeting://recovered", summaryOf(m.detail));
    },
    markNow() {
      if (live) void dispatch("add_mark", { id: live.meetingId });
    },
    meetings: () => meetings,
  };

  if (typeof window !== "undefined") {
    window.__mock = controls;
    if (typeof matchMedia === "function") {
      matchMedia("(prefers-color-scheme: dark)").addEventListener("change", (e) => controls.setAppearance({ dark: e.matches }));
    }
  }

  // A detected call appears a few seconds after launch so the flow is visible without the console.
  if (typeof window !== "undefined" && window.location && new URLSearchParams(window.location.search).get("autodetect") === "1") {
    setTimeout(() => controls.detectCall(), 4000);
  }

  return {
    kind: "mock",
    invoke,
    listen<E extends EventName>(event: E, handler: EventHandler<E>): Unsubscribe {
      return bus.on(event, handler);
    },
    assetUrl(path: string): string {
      const audio = mockAudioUrl(meetings, path);
      if (audio) return audio;
      if (live) {
        const img = live.getImage(path);
        if (img) return img;
      }
      for (const m of meetings) {
        const img = m.images.get(path);
        if (img) return img;
      }
      return "";
    },
  };
}
