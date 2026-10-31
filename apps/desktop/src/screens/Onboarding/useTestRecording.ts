import { useCallback, useState } from "react";
import { startTestRecording, type Partial as PartialText, type Segment } from "../../ipc";
import { useBackendEvent, useElapsedMs } from "../../state";

/** The test recording reports under this meeting id (UI-SPEC §10.3). */
const TEST_MEETING_ID = "test";

export type TestPhase = "idle" | "recording" | "done";

export interface TestRecordingState {
  phase: TestPhase;
  segments: Segment[];
  partial: PartialText | null;
  elapsedMs: number;
  start(): Promise<void>;
}

/**
 * Drives the 10-second test on the Done page: `start_test_recording`, live
 * `transcript://segment` / `transcript://partial` for meeting "test", and
 * `test://done` with the final segments.
 */
export function useTestRecording(): TestRecordingState {
  const [phase, setPhase] = useState<TestPhase>("idle");
  const [segments, setSegments] = useState<Segment[]>([]);
  const [partial, setPartial] = useState<PartialText | null>(null);
  const [startedAt, setStartedAt] = useState<string | null>(null);
  const elapsedMs = useElapsedMs(phase === "recording" ? startedAt : null);

  useBackendEvent("transcript://segment", (e) => {
    if (phase !== "recording" || e.meeting_id !== TEST_MEETING_ID) return;
    const { meeting_id: _ignored, ...segment } = e;
    setSegments((prev) => (prev.some((s) => s.id === segment.id) ? prev : [...prev, segment]));
    setPartial(null);
  });

  useBackendEvent("transcript://partial", (e) => {
    if (phase !== "recording" || e.meeting_id !== TEST_MEETING_ID) return;
    setPartial(e.text ? { source: e.source, speaker_key: e.speaker_key, text: e.text } : null);
  });

  useBackendEvent("test://done", (e) => {
    if (phase !== "recording") return;
    setPartial(null);
    setSegments((prev) => (e.segments.length ? e.segments : prev));
    setPhase("done");
  });

  const start = useCallback(async () => {
    setSegments([]);
    setPartial(null);
    setStartedAt(new Date().toISOString());
    setPhase("recording");
    await startTestRecording();
  }, []);

  return { phase, segments, partial, elapsedMs, start };
}
