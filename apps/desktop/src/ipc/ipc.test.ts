import { beforeEach, describe, expect, it } from "vitest";
import * as ipc from "./index";
import { createMockBackend } from "./mock";
import { createFakeBackend, type FakeBackend } from "../test/fakeBackend";

describe("typed wrappers", () => {
  let backend: FakeBackend;
  beforeEach(() => {
    backend = createFakeBackend();
    ipc.setBackend(backend);
  });

  it("scopes rename_speaker to the cluster, one segment or several", async () => {
    await ipc.renameSpeaker("m1", "spk_1", "Priya");
    await ipc.renameSpeaker("m1", "spk_1", "Priya", "seg_4");
    await ipc.renameSpeaker("m1", "spk_1", "Priya", ["seg_4"]);
    await ipc.renameSpeaker("m1", "spk_1", "Priya", ["seg_4", "seg_5"]);
    expect(backend.callsTo("rename_speaker")).toEqual([
      { id: "m1", speaker_key: "spk_1", name: "Priya" },
      { id: "m1", speaker_key: "spk_1", name: "Priya", segment_id: "seg_4" },
      { id: "m1", speaker_key: "spk_1", name: "Priya", segment_id: "seg_4" },
      { id: "m1", speaker_key: "spk_1", name: "Priya", segment_ids: ["seg_4", "seg_5"] },
    ]);
  });

  it("omits call_id for a manual recording", async () => {
    await ipc.startRecording();
    await ipc.startRecording("call_9");
    expect(backend.callsTo("start_recording")).toEqual([{}, { call_id: "call_9" }]);
  });

  it("passes search defaults and transcript ranges through", async () => {
    await ipc.search("budget", "all");
    await ipc.getTranscript("m1", { from_ms: 1000 });
    expect(backend.callsTo("search")).toEqual([{ query: "budget", scope: "all", limit: 50 }]);
    expect(backend.callsTo("get_transcript")).toEqual([{ id: "m1", from_ms: 1000 }]);
  });

  it("subscribes and unsubscribes through the backend", () => {
    const seen: string[] = [];
    const off = ipc.subscribe("call://ended", (e) => seen.push(e.call_id));
    backend.emit("call://ended", { call_id: "c1" });
    off();
    backend.emit("call://ended", { call_id: "c2" });
    expect(seen).toEqual(["c1"]);
  });
});

describe("mock backend", () => {
  it("serves a consistent library: rows, detail, transcript and frames agree", async () => {
    const mock = createMockBackend();
    const list = await mock.invoke("list_meetings", { scope: "all" });
    expect(list.rows.length).toBeGreaterThan(0);
    expect(list.count).toBe(list.rows.length);
    const ids = new Set(list.rows.map((r) => r.id));
    expect(ids.size).toBe(list.rows.length);
    const sorted = [...list.rows].sort((a, b) => b.started_at.localeCompare(a.started_at));
    expect(list.rows.map((r) => r.id)).toEqual(sorted.map((r) => r.id));

    const first = list.rows[0]!;
    const detail = await mock.invoke("get_meeting", { id: first.id });
    const segments = await mock.invoke("get_transcript", { id: first.id });
    const frames = await mock.invoke("get_frames", { id: first.id });
    expect(detail.id).toBe(first.id);
    expect(frames.length).toBe(detail.frame_count);
    const keys = new Set(detail.speakers.map((s) => s.key));
    for (const seg of segments) expect(keys.has(seg.speaker_key)).toBe(true);
    for (let i = 1; i < segments.length; i += 1) expect(segments[i]!.offset_ms).toBeGreaterThanOrEqual(segments[i - 1]!.offset_ms);
  });

  it("finds a word that is in a transcript and returns nothing for nonsense", async () => {
    const mock = createMockBackend();
    const list = await mock.invoke("list_meetings", { scope: "all" });
    const segments = await mock.invoke("get_transcript", { id: list.rows[0]!.id });
    const word = segments.flatMap((s) => s.text.split(/\W+/)).find((w) => w.length >= 6)!;
    const hit = await mock.invoke("search", { query: word, scope: "all", limit: 50 });
    expect(hit.groups.flatMap((g) => g.hits).length).toBeGreaterThan(0);
    const miss = await mock.invoke("search", { query: "zzqxjv-nothing", scope: "all", limit: 50 });
    expect(miss.groups.flatMap((g) => g.hits)).toEqual([]);
  });
});
