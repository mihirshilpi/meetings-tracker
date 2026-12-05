import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setBackend, type MeetingDetail, type MeetingSummary, type Problem, type SearchHit, type SearchResult, type Segment } from "../ipc";
import { allStreams, createFakeBackend, type FakeBackend } from "../test/fakeBackend";
import {
  createAppStore,
  createStore,
  initialState,
  selectIsLiveSelected,
  selectLiveSubLabel,
  selectPlayhead,
  selectSelectedMeeting,
  selectTopProblem,
  type AppStore,
} from "./store";

const row = (id: string, over: Partial<MeetingSummary> = {}): MeetingSummary => ({
  id,
  title: `Meeting ${id}`,
  app: "teams",
  started_at: "2026-11-20T10:00:00Z",
  ended_at: "2026-11-20T10:30:00Z",
  duration_ms: 1_800_000,
  participants: ["Priya", "Me"],
  frame_count: 0,
  recovered: false,
  unreadable: false,
  processing: null,
  group_id: null,
  ...over,
});

const detailOf = (id: string): MeetingDetail =>
  ({
    ...row(id),
    speakers: [{ key: "mic", name: "Me", colour_index: 0, source: "mic", segment_count: 0, speech_ms: 0 }],
    folder_path: `/meetings/${id}`,
    has_audio: false,
  }) as MeetingDetail;

const seg = (id: string, offset_ms: number, speaker_key = "mic", text = "hello"): Segment => ({
  id,
  offset_ms,
  duration_ms: 1000,
  source: speaker_key === "mic" ? "mic" : "system",
  speaker_key,
  text,
  final: true,
});

const problem = (code: Problem["code"], affects: Problem["affects"] = []): Problem => ({ code, title: code, body: "", action: null, affects });

const flush = async (): Promise<void> => {
  for (let i = 0; i < 10; i += 1) await Promise.resolve();
};

describe("createStore", () => {
  it("notifies only when a patched key really changed", () => {
    const store = createStore();
    const listener = vi.fn();
    const off = store.subscribe(listener);
    store.setState({ windowKey: true });
    store.setState(() => ({}));
    expect(listener).not.toHaveBeenCalled();
    store.setState({ windowKey: false });
    store.setState((s) => ({ announcement: s.announcement + "x" }));
    expect(listener).toHaveBeenCalledTimes(2);
    expect(store.getState()).toMatchObject({ windowKey: false, announcement: "x" });
    off();
    store.setState({ windowKey: true });
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it("never mutates the previous state object", () => {
    const store = createStore();
    const before = store.getState();
    store.setState({ scope: "today" });
    expect(before.scope).toBe("all");
    expect(store.getState()).not.toBe(before);
  });
});

describe("selectors", () => {
  it("picks the banner by priority, not by arrival order", () => {
    const s = { ...initialState, problems: [problem("diarization_failed"), problem("mic_revoked"), problem("disk_low")] };
    expect(selectTopProblem(s)?.code).toBe("disk_low");
    expect(selectTopProblem({ ...s, problems: [...s.problems, problem("screen_revoked")] })?.code).toBe("screen_revoked");
    expect(selectTopProblem(initialState)).toBeNull();
  });

  it("describes a degraded live recording, most serious first", () => {
    const rec = (streams: Partial<typeof allStreams>, hasFirstSegment = true) => ({
      ...initialState,
      recording: { ...initialState.recording, phase: "recording" as const, streams: { ...allStreams, ...streams }, hasFirstSegment },
    });
    expect(selectLiveSubLabel(initialState)).toBeNull();
    expect(selectLiveSubLabel(rec({ system: false, mic: false }))).toBe("Mic only");
    expect(selectLiveSubLabel(rec({ mic: false }))).toBe("No microphone");
    expect(selectLiveSubLabel(rec({ snapshots: false }))).toBe("Snapshots paused");
    expect(selectLiveSubLabel(rec({}, false))).toBe("Starting transcription…");
    expect(selectLiveSubLabel(rec({}))).toBeNull();
  });

  it("knows when the selected meeting is the live one", () => {
    const live = { ...initialState, selectedId: "m1", recording: { ...initialState.recording, meetingId: "m1", phase: "grace" as const } };
    expect(selectIsLiveSelected(live)).toBe(true);
    expect(selectIsLiveSelected({ ...live, selectedId: "m2" })).toBe(false);
    expect(selectIsLiveSelected({ ...live, recording: { ...live.recording, phase: "processing" } })).toBe(false);
    expect(selectSelectedMeeting(live)).toBeNull();
    expect(selectPlayhead("m1")({ ...live, playhead: { m1: 4200 } })).toBe(4200);
    expect(selectPlayhead(null)(live)).toBe(0);
  });
});

describe("app store", () => {
  let backend: FakeBackend;
  let store: AppStore;
  let rows: MeetingSummary[];

  beforeEach(() => {
    vi.useFakeTimers();
    rows = [row("a"), row("b"), row("c")];
    backend = createFakeBackend();
    backend.on("list_meetings", () => ({ rows, count: rows.length, bytes: 1000 }));
    backend.on("get_meeting", ({ id }: { id: string }) => detailOf(id));
    backend.on("get_transcript", () => [seg("s1", 0), seg("s2", 2000)]);
    backend.on("get_frames", () => []);
    setBackend(backend);
    store = createAppStore();
  });
  afterEach(async () => {
    await vi.advanceTimersByTimeAsync(1000); // flush the debounced UI-state write so it cannot leak into the next test
    vi.useRealTimers();
  });

  const startLive = (id = "live"): void => {
    backend.emit("recording://started", { meeting_id: id, started_at: "2026-11-20T11:00:00Z", app: "teams", streams: allStreams });
  };

  it("boots: loads the library, selects and loads the first meeting", async () => {
    await store.actions.bootstrap();
    await flush();
    const s = store.getState();
    expect(s.booted).toBe(true);
    expect(s.library).toMatchObject({ loaded: true, count: 3 });
    expect(s.selectedId).toBe("a");
    expect(s.meetings["a"]).toMatchObject({ loaded: true, loading: false, generation: 1 });
    expect(s.meetings["a"]?.segments.map((x) => x.id)).toEqual(["s1", "s2"]);
  });

  it("restores the saved selection and falls back when that meeting is gone", async () => {
    backend.on("get_ui_state", () => ({ sidebar_collapsed: true, sidebar_width: 240, list_width: 300, scope: "all", selected_id: "b", scroll: { b: 9000 } }));
    await store.actions.bootstrap();
    expect(store.getState()).toMatchObject({ selectedId: "b", sidebarCollapsed: true, sidebarWidth: 240, playhead: { b: 9000 } });

    backend.on("get_ui_state", () => ({ sidebar_collapsed: false, sidebar_width: 200, list_width: 320, scope: "all", selected_id: "deleted", scroll: {} }));
    const second = createAppStore();
    await second.actions.bootstrap();
    expect(second.getState().selectedId).toBe("a");
  });

  it("blocks recording when Screen Recording is off at launch", async () => {
    backend.on("get_permissions", () => ({ microphone: true, screen: false, accessibility: true, screen_needs_relaunch: false }));
    await store.actions.bootstrap();
    expect(store.getState().recording).toMatchObject({ canRecord: false, blockedReason: "screen_permission" });
    backend.emit("permission://changed", { kind: "screen", granted: true, needs_relaunch: true });
    expect(store.getState().recording).toMatchObject({ canRecord: true, blockedReason: null });
    expect(store.getState().permissions).toMatchObject({ screen: true, screen_needs_relaunch: true, microphone: true });
  });

  it("keeps subscriptions through a StrictMode double mount", async () => {
    const first = await store.actions.bootstrap();
    const second = await store.actions.bootstrap();
    expect(backend.listenerCount("recording://started")).toBe(1);
    first();
    first();
    await flush();
    expect(backend.listenerCount("recording://started")).toBe(1);
    second();
    await flush();
    expect(backend.listenerCount("recording://started")).toBe(0);
  });

  it("walks a call from detected to saved", async () => {
    await store.actions.bootstrap();
    backend.emit("call://detected", { call_id: "c1", app: "teams", title: "Weekly sync", participant_count: 3, detected_at: "2026-11-20T11:00:00Z", in_progress_at_launch: false, while_recording: false, can_record: true });
    expect(store.getState().recording).toMatchObject({ phase: "detected", call: { call_id: "c1" } });

    backend.emit("recording://started", { meeting_id: "live", started_at: "2026-11-20T11:00:05Z", app: "teams", call_id: "c1", streams: allStreams });
    let s = store.getState();
    expect(s.recording).toMatchObject({ phase: "recording", meetingId: "live", call: null, hasFirstSegment: false });
    expect(s.meetings["live"]?.detail).toMatchObject({ title: "Weekly sync", participants: ["Me"] });
    expect(s.announcement).toBe("Recording started");

    backend.emit("transcript://partial", { meeting_id: "live", source: "mic", speaker_key: "mic", text: "good mor" });
    backend.emit("transcript://segment", { meeting_id: "live", ...seg("l1", 500, "mic", "good morning") });
    backend.emit("transcript://segment", { meeting_id: "live", ...seg("l1", 500, "mic", "good morning") });
    backend.emit("transcript://segment", { meeting_id: "live", ...seg("l2", 2500, "spk_3", "hi") });
    s = store.getState();
    expect(s.recording.hasFirstSegment).toBe(true);
    expect(s.meetings["live"]?.segments.map((x) => x.id)).toEqual(["l1", "l2"]);
    expect(s.meetings["live"]?.detail?.speakers.map((sp) => [sp.key, sp.colour_index])).toEqual([["mic", 0], ["spk_3", 3]]);

    backend.emit("recording://grace", { meeting_id: "live", ends_at: "2026-11-20T11:30:10Z" });
    expect(store.getState().recording).toMatchObject({ phase: "grace", graceEndsAt: "2026-11-20T11:30:10Z" });
    backend.emit("recording://grace_cancelled", { meeting_id: "live" });
    expect(store.getState().recording).toMatchObject({ phase: "recording", graceEndsAt: null });

    backend.emit("recording://finished", { meeting_id: "live", ended_at: "2026-11-20T11:30:00Z", duration_ms: 1_795_000 });
    s = store.getState();
    expect(s.recording.phase).toBe("processing");
    expect(s.meetings["live"]).toMatchObject({ partial: null, detail: { duration_ms: 1_795_000, processing: "finalising" } });

    backend.emit("meeting://ready", { meeting_id: "live", ...row("live", { title: "Weekly sync", duration_ms: 1_795_000 }) });
    s = store.getState();
    expect(s.recording).toMatchObject({ phase: "idle", meetingId: null });
    expect(s.meetings["live"]?.detail?.processing).toBeNull();
    expect(s.announcement).toBe("Meeting saved");
  });

  it("ignores transcript and frame events for meetings it does not hold", async () => {
    await store.actions.bootstrap();
    const before = store.getState().meetings;
    backend.emit("transcript://segment", { meeting_id: "stranger", ...seg("x1", 0) });
    backend.emit("frames://kept", { meeting_id: "stranger", index: 0, offset_ms: 0, path: "p", thumb_path: "t", window_title: null, text: null, width: 10, height: 10 });
    expect(store.getState().meetings).toBe(before);
  });

  it("keeps live frames ordered, de-duplicated and flagged as new until seen", async () => {
    await store.actions.bootstrap();
    startLive();
    const frame = (index: number) => ({ meeting_id: "live", index, offset_ms: index * 1000, path: `f${index}`, thumb_path: `t${index}`, window_title: null, text: null, width: 10, height: 10 });
    backend.emit("frames://kept", frame(2));
    backend.emit("frames://kept", frame(1));
    backend.emit("frames://kept", frame(2));
    let m = store.getState().meetings["live"];
    expect(m?.frames.map((f) => f.index)).toEqual([1, 2]);
    expect(m?.detail?.frame_count).toBe(2);
    expect(m?.newFrames).toEqual([2, 1]);
    store.actions.markFrameSeen("live", 2);
    m = store.getState().meetings["live"];
    expect(m?.newFrames).toEqual([1]);
  });

  it("a second call while recording becomes a banner, not a new state", async () => {
    await store.actions.bootstrap();
    startLive();
    backend.emit("call://detected", { call_id: "c2", app: "teams", title: null, participant_count: null, detected_at: "2026-11-20T11:10:00Z", in_progress_at_launch: false, while_recording: true, can_record: true });
    expect(store.getState().recording).toMatchObject({ phase: "recording", newCall: { call_id: "c2" } });
    backend.emit("call://ended", { call_id: "c2" });
    expect(store.getState().recording).toMatchObject({ phase: "recording", newCall: null });
  });

  it("a problem turns its streams off and clearing turns them back on", async () => {
    await store.actions.bootstrap();
    startLive();
    backend.emit("problem://raised", { ...problem("audio_tap", ["system_audio"]), meeting_id: "live" });
    backend.emit("problem://raised", { ...problem("audio_tap", ["system_audio"]), meeting_id: "live" });
    expect(store.getState().problems).toHaveLength(1);
    expect(store.getState().recording.streams).toEqual({ ...allStreams, system: false });
    expect(selectLiveSubLabel(store.getState())).toBe("Mic only");
    backend.emit("problem://cleared", { code: "audio_tap" });
    expect(store.getState().problems).toEqual([]);
    expect(store.getState().recording.streams).toEqual(allStreams);
  });

  it("applies diarization relabels in place", async () => {
    await store.actions.bootstrap();
    startLive();
    backend.emit("transcript://segment", { meeting_id: "live", ...seg("l1", 0, "spk_1") });
    backend.emit("transcript://segment", { meeting_id: "live", ...seg("l2", 1000, "spk_1") });
    const speakers = [
      { key: "mic", name: "Me", colour_index: 0, source: "mic" as const, segment_count: 0, speech_ms: 0 },
      { key: "spk_1", name: "Priya", colour_index: 1, source: "ax" as const, segment_count: 1, speech_ms: 1000 },
      { key: "spk_2", name: null, colour_index: 2, source: "diarization" as const, segment_count: 1, speech_ms: 1000 },
    ];
    backend.emit("meeting://speakers_updated", { meeting_id: "live", speakers, relabels: [{ segment_id: "l2", speaker_key: "spk_2" }] } as never);
    const m = store.getState().meetings["live"];
    expect(m?.segments.map((x) => x.speaker_key)).toEqual(["spk_1", "spk_2"]);
    expect(m?.detail?.participants).toEqual(["Priya", "Me"]);
    expect(store.getState().relabelNonce).toBe(1);
  });

  it("deleting the selected meeting moves the selection to its neighbour", async () => {
    await store.actions.bootstrap();
    store.actions.select("c");
    await flush();
    store.actions.setPlayhead("c", 5000);
    backend.emit("meeting://deleted", { meeting_id: "c" });
    let s = store.getState();
    expect(s.selectedId).toBe("b");
    expect(s.library.rows.map((r) => r.id)).toEqual(["a", "b"]);
    expect(s.library.count).toBe(2);
    expect(s.meetings["c"]).toBeUndefined();
    expect(s.playhead["c"]).toBeUndefined();
    backend.emit("meeting://deleted", { meeting_id: "a" });
    backend.emit("meeting://deleted", { meeting_id: "b" });
    s = store.getState();
    expect(s.selectedId).toBeNull();
    expect(s.library.count).toBe(0);
  });

  it("select saves the previous playhead and loads the new meeting once", async () => {
    await store.actions.bootstrap();
    await flush();
    store.actions.setPlayhead("a", 7000);
    store.actions.select("b");
    store.actions.select("b");
    await flush();
    await vi.advanceTimersByTimeAsync(500);
    expect(backend.callsTo("set_ui_state")).toEqual([{ scroll: { a: 7000 }, selected_id: "b" }]);
    expect(backend.callsTo("get_meeting")).toEqual([{ id: "a" }, { id: "b" }]);
    expect(store.getState().meetings["b"]?.loaded).toBe(true);
  });

  it("reports a load failure on the meeting and can retry", async () => {
    await store.actions.bootstrap();
    await flush();
    backend.on("get_meeting", () => {
      throw new Error("unreadable meeting.json");
    });
    await store.actions.loadMeeting("b");
    expect(store.getState().meetings["b"]).toMatchObject({ loaded: false, loading: false, error: "unreadable meeting.json" });
    backend.on("get_meeting", ({ id }: { id: string }) => detailOf(id));
    await store.actions.loadMeeting("b");
    expect(store.getState().meetings["b"]).toMatchObject({ loaded: true, error: null });
  });

  it("merges segments that streamed in while a meeting was loading", async () => {
    await store.actions.bootstrap();
    await flush();
    let release: (v: Segment[]) => void = () => undefined;
    backend.on("get_transcript", () => new Promise<Segment[]>((r) => (release = r)));
    const loading = store.actions.loadMeeting("b");
    backend.emit("transcript://segment", { meeting_id: "b", ...seg("s9", 9000) });
    backend.emit("transcript://segment", { meeting_id: "b", ...seg("s1", 0) });
    release([seg("s1", 0), seg("s2", 2000)]);
    await loading;
    expect(store.getState().meetings["b"]?.segments.map((x) => x.id)).toEqual(["s1", "s2", "s9"]);
  });

  it("clamps the column widths", async () => {
    store.actions.setSidebarWidth(20);
    store.actions.setListWidth(9999);
    expect(store.getState()).toMatchObject({ sidebarWidth: 180, listWidth: 420 });
    store.actions.toggleSidebar();
    expect(store.getState().sidebarCollapsed).toBe(true);
    await vi.advanceTimersByTimeAsync(499);
    expect(backend.callsTo("set_ui_state")).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(backend.callsTo("set_ui_state")).toEqual([{ sidebar_width: 180, list_width: 420, sidebar_collapsed: true }]);
  });

  it("updates settings optimistically", async () => {
    backend.on("get_settings", () => ({ snapshots_enabled: true, launch_at_login: false }));
    await store.actions.bootstrap();
    await store.actions.updateSettings({ snapshots_enabled: false } as never);
    expect(store.getState().settings).toMatchObject({ snapshots_enabled: false, launch_at_login: false });
    expect(backend.callsTo("set_settings")).toEqual([{ snapshots_enabled: false }]);
  });

  describe("search", () => {
    const hit = (meeting_id: string, offset_ms: number): SearchHit => ({ meeting_id, offset_ms }) as SearchHit;
    const result = (hits: SearchHit[]): SearchResult => ({ groups: [{ hits: hits.slice(0, 1) }, { hits: hits.slice(1) }] as never, meetings: 2, hits: hits.length });

    it("debounces typing into one request and drops a stale answer", async () => {
      await store.actions.bootstrap();
      const pending: ((r: SearchResult) => void)[] = [];
      backend.on("search", () => new Promise<SearchResult>((r) => pending.push(r)));
      store.actions.setQuery("b");
      store.actions.setQuery("bu");
      store.actions.setQuery("budget");
      await vi.advanceTimersByTimeAsync(120);
      expect(backend.callsTo("search")).toEqual([{ query: "budget", scope: "all", limit: 50 }]);
      expect(store.getState().search.searching).toBe(true);

      store.actions.setQuery("budget 2027");
      await vi.advanceTimersByTimeAsync(120);
      pending[1]?.(result([hit("a", 100)]));
      await flush();
      pending[0]?.(result([hit("b", 1), hit("c", 2)]));
      await flush();
      expect(store.getState().search).toMatchObject({ searching: false, activeHit: -1, result: { hits: 1 } });
    });

    it("an empty query clears the result without calling the backend", async () => {
      await store.actions.bootstrap();
      store.actions.setQuery("   ");
      await vi.advanceTimersByTimeAsync(120);
      expect(backend.callsTo("search")).toEqual([]);
      expect(store.getState().search.result).toBeNull();
    });

    it("searches the sidebar selection unless the scope is all", async () => {
      await store.actions.bootstrap();
      backend.on("search", () => result([]));
      store.actions.setScope("today");
      store.actions.setQuery("plan");
      await vi.advanceTimersByTimeAsync(120);
      store.actions.setSearchScope("all");
      await flush();
      expect(backend.callsTo("search").map((a) => (a as { scope: string }).scope)).toEqual(["today", "all"]);
    });

    it("steps through hits, clamps at the ends and opens after the settle delay", async () => {
      await store.actions.bootstrap();
      await flush();
      backend.on("search", () => result([hit("a", 100), hit("b", 200), hit("c", 300)]));
      store.actions.setQuery("plan");
      await vi.advanceTimersByTimeAsync(120);

      store.actions.stepHit(-1);
      expect(store.getState().search.activeHit).toBe(2);
      store.actions.stepHit(1);
      expect(store.getState().search.activeHit).toBe(2);
      store.actions.stepHit(-1);
      store.actions.stepHit(-1);
      expect(store.getState().search.activeHit).toBe(0);
      expect(store.getState().selectedId).toBe("a");
      await vi.advanceTimersByTimeAsync(80);
      expect(store.getState().playhead["a"]).toBe(100);

      store.actions.pickHit(1);
      expect(store.getState()).toMatchObject({ selectedId: "b", playhead: { b: 200 }, search: { activeHit: 1 } });
      store.actions.pickHit(99);
      expect(store.getState().search.activeHit).toBe(1);

      store.actions.stepHit(1);
      store.actions.clearSearch();
      await vi.advanceTimersByTimeAsync(200);
      expect(store.getState().selectedId).toBe("b");
      expect(store.getState().search).toMatchObject({ query: "", result: null, activeHit: -1 });
    });
  });

  it("opens a meeting at an offset from a deep link", async () => {
    await store.actions.bootstrap();
    backend.emit("ui://open_meeting", { meeting_id: "c", offset_ms: 61_000 });
    expect(store.getState()).toMatchObject({ selectedId: "c", playhead: { c: 61_000 }, pendingOpen: { meeting_id: "c" } });
    store.actions.consumePendingOpen();
    expect(store.getState().pendingOpen).toBeNull();
    backend.emit("ui://focus_search", undefined as never);
    expect(store.getState().focusSearchNonce).toBe(1);
  });
});
