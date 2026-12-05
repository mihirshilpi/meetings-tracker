import type {
  DetectedCall,
  Frame,
  Levels,
  MeetingDetail,
  Partial,
  ProcessingStage,
  RecordingStateSnapshot,
  Segment,
  Speaker,
  Streams,
} from "../types";
import type { EventBus } from "./bus";
import { sentences, slideBullets, slideTitles } from "./content";
import type { MockMeeting } from "./dataset";
import { speakerKeyFor } from "./dataset";
import { Rng } from "./random";
import { renderSlide, slideThemes } from "./slides";

export type LivePhase = "recording" | "grace" | "processing";

export interface LiveOptions {
  bus: EventBus;
  rng: Rng;
  call: DetectedCall | null;
  streams: Streams;
  /** Called when the meeting is fully processed and should join the library. */
  onReady: (meeting: MockMeeting) => void;
  onProcessing: (meetingId: string, stage: ProcessingStage) => void;
  /**
   * Onboarding test capture (`start_test_recording`): report under this meeting id,
   * microphone only, and emit nothing but `transcript://partial` / `transcript://segment`
   * (no `recording://started`, frames or speaker changes).
   */
  test?: { meetingId: string };
}

const GRACE_MS = 10_000;

/**
 * Scripted live meeting. Emits `transcript://partial` at 10 Hz while a sentence
 * is being spoken, `transcript://segment` when it finalises, `frames://kept`
 * every 25–60 s, `speaker://active` on change and `recording://levels` at
 * 20 Hz while subscribed. Stop → grace → finished → processing → ready.
 */
export class LiveSimulator {
  readonly meetingId: string;
  readonly startedAt: Date;
  phase: LivePhase = "recording";
  /** Set by the mock's `set_meeting_group` while live. */
  groupId: string | null = null;
  graceEndsAt: Date | null = null;
  readonly streams: Streams;

  private readonly bus: EventBus;
  private readonly rng: Rng;
  private readonly call: DetectedCall | null;
  private readonly onReady: LiveOptions["onReady"];
  private readonly onProcessing: LiveOptions["onProcessing"];

  /** Mutable: the mock's `rename_speaker` edits a live meeting's clusters in place. */
  speakers: Speaker[];
  private readonly test: boolean;
  readonly segments: Segment[] = [];
  private readonly frames: Frame[] = [];
  private readonly images = new Map<string, string>();
  private partial: Partial | null = null;
  private title: string | null;
  private currentSpeaker = 1;
  private slide = 1;
  private readonly theme = slideThemes[0] as (typeof slideThemes)[number];

  private timers = new Set<ReturnType<typeof setTimeout>>();
  private levelsTimer: ReturnType<typeof setInterval> | null = null;
  private frameTimer: ReturnType<typeof setTimeout> | null = null;
  private speechTimer: ReturnType<typeof setTimeout> | null = null;
  private graceTimer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;
  private envelope = 0.2;

  constructor(options: LiveOptions) {
    this.bus = options.bus;
    this.rng = options.rng;
    this.call = options.call;
    this.streams = { ...options.streams };
    this.onReady = options.onReady;
    this.onProcessing = options.onProcessing;
    this.startedAt = new Date();
    this.test = options.test !== undefined;
    this.meetingId = options.test?.meetingId ?? `live_${this.startedAt.getTime().toString(36)}`;
    this.title = options.call?.title ?? null;
    const names = ["Priya", "Daniel", "Sam"];
    const count = options.call?.participant_count ?? 3;
    const me: Speaker = { key: "mic", name: "Me", colour_index: 0, source: "mic", segment_count: 0, speech_ms: 0 };
    if (this.test) {
      this.speakers = [me];
      this.currentSpeaker = 0;
      return;
    }
    this.speakers = [
      me,
      ...Array.from({ length: Math.max(1, Math.min(count, 6)) }, (_, i) => {
        const named = this.streams.names && i < names.length;
        return {
          key: speakerKeyFor(i + 1),
          name: named ? (names[i] as string) : null,
          colour_index: (i + 1) % 8,
          source: named ? "ax" : "diarization",
          segment_count: 0,
          speech_ms: 0,
        } satisfies Speaker;
      }),
    ];
  }

  get elapsedMs(): number {
    return Date.now() - this.startedAt.getTime();
  }

  get app(): "teams" | "manual" {
    return this.call ? "teams" : "manual";
  }

  start(): void {
    if (this.test) {
      this.scheduleSpeech(this.rng.int(600, 1200));
      return;
    }
    this.bus.emit("recording://started", {
      meeting_id: this.meetingId,
      started_at: this.startedAt.toISOString(),
      app: this.app,
      ...(this.call ? { call_id: this.call.call_id } : {}),
      streams: this.streams,
    });
    this.scheduleSpeech(this.rng.int(1200, 2500));
    this.scheduleFrame(this.rng.int(6000, 12000));
    this.after(3000, () => {
      // The AX title arrives a few seconds in (UI-SPEC §3 phase 5).
      if (this.call && !this.title) {
        this.title = "Q4 planning";
        this.bus.emit("meeting://updated", this.summary());
      }
    });
  }

  snapshotState(): RecordingStateSnapshot {
    return {
      state: this.phase,
      meeting_id: this.meetingId,
      started_at: this.startedAt.toISOString(),
      ...(this.graceEndsAt ? { grace_ends_at: this.graceEndsAt.toISOString() } : {}),
      ...(this.call ? { call: this.call } : {}),
      streams: this.streams,
    };
  }

  detail(): MeetingDetail {
    return {
      ...this.summary(),
      speakers: this.speakers.map((s) => ({ ...s })),
      folder_path: `~/Library/Application Support/MeetingsTracker/meetings/${this.startedAt.toISOString().replace(/:/g, "-").slice(0, 19)}Z-${this.meetingId.slice(-4)}`,
      has_audio: false,
    };
  }

  summary() {
    const ended = this.phase === "recording" ? null : new Date(this.startedAt.getTime() + this.elapsedMs).toISOString();
    return {
      id: this.meetingId,
      title: this.title,
      app: this.app,
      started_at: this.startedAt.toISOString(),
      ended_at: ended,
      duration_ms: this.elapsedMs,
      participants: [...this.speakers.filter((s) => s.key !== "mic" && s.name).map((s) => s.name as string), "Me"],
      frame_count: this.frames.length,
      recovered: false,
      unreadable: false,
      group_id: this.groupId,
      processing: this.phase === "processing" ? ("diarizing" as ProcessingStage) : null,
    };
  }

  getSegments(): Segment[] {
    return [...this.segments];
  }
  getFrames(): Frame[] {
    return [...this.frames];
  }
  getImage(path: string): string | undefined {
    return this.images.get(path);
  }

  setLevelsSubscribed(on: boolean): void {
    if (on && this.levelsTimer === null) {
      this.levelsTimer = setInterval(() => this.emitLevels(), 50);
    } else if (!on && this.levelsTimer !== null) {
      clearInterval(this.levelsTimer);
      this.levelsTimer = null;
    }
  }

  /** Stream loss / recovery used by the Problem flow. */
  setStream(kind: keyof Streams, on: boolean): void {
    this.streams[kind] = on;
  }

  /** Teams call ended: start the 10 s stop grace. */
  beginGrace(): void {
    if (this.phase !== "recording") return;
    this.phase = "grace";
    this.graceEndsAt = new Date(Date.now() + GRACE_MS);
    this.pauseSpeech();
    this.bus.emit("recording://grace", { meeting_id: this.meetingId, ends_at: this.graceEndsAt.toISOString() });
    this.graceTimer = setTimeout(() => this.finish(), GRACE_MS);
  }

  cancelGrace(): void {
    if (this.phase !== "grace") return;
    if (this.graceTimer) clearTimeout(this.graceTimer);
    this.graceTimer = null;
    this.graceEndsAt = null;
    this.phase = "recording";
    this.bus.emit("recording://grace_cancelled", { meeting_id: this.meetingId });
    this.scheduleSpeech(800);
  }

  /** Stop pressed, or grace elapsed. */
  finish(): void {
    if (this.stopped) return;
    this.stopped = true;
    if (this.graceTimer) clearTimeout(this.graceTimer);
    this.pauseSpeech();
    if (this.frameTimer) clearTimeout(this.frameTimer);
    this.setLevelsSubscribed(false);
    if (this.partial && this.partial.text) {
      this.bus.emit("transcript://partial", { meeting_id: this.meetingId, ...this.partial, text: "" });
      this.partial = null;
    }
    const endedAt = new Date();
    const duration = endedAt.getTime() - this.startedAt.getTime();
    this.phase = "processing";
    this.bus.emit("recording://finished", { meeting_id: this.meetingId, ended_at: endedAt.toISOString(), duration_ms: duration });

    const stage = (s: ProcessingStage, progress: number | null) => {
      this.onProcessing(this.meetingId, s);
      this.bus.emit("meeting://processing", { meeting_id: this.meetingId, stage: s, progress });
    };
    stage("finalising", null);
    this.after(1200, () => stage("diarizing", 0));
    this.after(3500, () => stage("diarizing", 0.4));
    this.after(6000, () => stage("diarizing", 0.8));
    this.after(8000, () => {
      // Diarization names the unnamed clusters and relabels a few segments.
      const pool = ["Alex", "Mei", "Jonas", "Fatima"];
      let p = 0;
      for (const s of this.speakers) {
        if (s.key !== "mic" && !s.name) {
          s.name = pool[p++ % pool.length] as string;
          s.source = "diarization";
        }
      }
      const relabels = this.segments
        .filter((_, i) => i % 9 === 4)
        .slice(0, 6)
        .map((seg) => {
          const others = this.speakers.filter((s) => s.key !== seg.speaker_key && s.key !== "mic");
          const target = others[0] ?? this.speakers[1];
          if (target) seg.speaker_key = target.key;
          return { segment_id: seg.id, speaker_key: seg.speaker_key };
        });
      this.recount();
      this.bus.emit("meeting://speakers_updated", { meeting_id: this.meetingId, speakers: this.speakers.map((s) => ({ ...s })), relabels });
      stage("indexing", null);
    });
    this.after(9000, () => {
      this.phase = "processing";
      const finished: MockMeeting = {
        detail: {
          ...this.detail(),
          ended_at: endedAt.toISOString(),
          duration_ms: duration,
          processing: null,
        },
        segments: this.getSegments(),
        frames: this.getFrames(),
        images: new Map(this.images),
      };
      this.onReady(finished);
      const { speakers: _s, folder_path: _f, has_audio: _a, ...summary } = finished.detail;
      this.bus.emit("meeting://ready", { meeting_id: this.meetingId, ...summary });
      this.dispose();
    });
  }

  /** Ends a test capture: clears any partial and returns the finalised segments. */
  endTest(): Segment[] {
    this.phase = "processing";
    if (this.partial && this.partial.text) {
      this.bus.emit("transcript://partial", { meeting_id: this.meetingId, ...this.partial, text: "" });
      this.partial = null;
    }
    this.dispose();
    return this.getSegments();
  }

  dispose(): void {
    for (const t of this.timers) clearTimeout(t);
    this.timers.clear();
    this.pauseSpeech();
    if (this.frameTimer) clearTimeout(this.frameTimer);
    if (this.graceTimer) clearTimeout(this.graceTimer);
    this.setLevelsSubscribed(false);
  }

  /* ───────────── internals ───────────── */

  private after(ms: number, fn: () => void): void {
    const t = setTimeout(() => {
      this.timers.delete(t);
      fn();
    }, ms);
    this.timers.add(t);
  }

  private recount(): void {
    for (const s of this.speakers) {
      s.segment_count = 0;
      s.speech_ms = 0;
    }
    for (const seg of this.segments) {
      const sp = this.speakers.find((s) => s.key === seg.speaker_key);
      if (sp) {
        sp.segment_count += 1;
        sp.speech_ms += seg.duration_ms;
      }
    }
  }

  private pauseSpeech(): void {
    if (this.speechTimer) clearTimeout(this.speechTimer);
    this.speechTimer = null;
  }

  private scheduleSpeech(delay: number): void {
    this.pauseSpeech();
    this.speechTimer = setTimeout(() => this.speakSentence(), delay);
  }

  private speakSentence(): void {
    if (this.phase !== "recording") return;
    if (this.rng.chance(0.5)) {
      let next = this.rng.int(0, this.speakers.length - 1);
      if (next === this.currentSpeaker) next = (next + 1) % this.speakers.length;
      this.currentSpeaker = next;
      const sp = this.speakers[this.currentSpeaker];
      if (sp && sp.key !== "mic") {
        this.bus.emit("speaker://active", { meeting_id: this.meetingId, name: sp.name, available: this.streams.names });
      }
    }
    const speaker = this.speakers[this.currentSpeaker];
    if (!speaker) return;
    if (speaker.key === "mic" && !this.streams.mic) {
      this.scheduleSpeech(400);
      return;
    }
    if (speaker.key !== "mic" && !this.streams.system) {
      this.currentSpeaker = 0;
      this.scheduleSpeech(400);
      return;
    }
    const topics = ["the migration date", "the read path", "slide six", "the schema", "QA"];
    const others = this.speakers.filter((s) => s.key !== speaker.key && s.name).map((s) => s.name as string);
    const text = this.rng
      .pick(sentences)
      .replace(/\{topic\}/g, () => this.rng.pick(topics))
      .replace(/\{name\}/g, () => this.rng.pick(others.length ? others : ["everyone"]));
    const words = text.split(" ");
    const source: Segment["source"] = speaker.key === "mic" ? "mic" : "system";
    const offset = this.elapsedMs;
    let i = 0;
    this.envelope = 0.45;
    const tick = () => {
      if (this.phase !== "recording") return;
      i += 1;
      const shown = words.slice(0, i).join(" ");
      this.partial = { source, speaker_key: speaker.key, text: shown };
      this.bus.emit("transcript://partial", { meeting_id: this.meetingId, ...this.partial });
      if (i < words.length) {
        this.speechTimer = setTimeout(tick, this.rng.int(180, 420));
      } else {
        const duration = this.elapsedMs - offset;
        const segment: Segment = {
          id: `${this.meetingId}_s${this.segments.length.toString().padStart(4, "0")}`,
          offset_ms: offset,
          duration_ms: duration,
          source,
          speaker_key: speaker.key,
          text,
          final: true,
        };
        this.segments.push(segment);
        speaker.segment_count += 1;
        speaker.speech_ms += duration;
        this.partial = null;
        this.bus.emit("transcript://partial", { meeting_id: this.meetingId, source, speaker_key: speaker.key, text: "" });
        this.bus.emit("transcript://segment", { meeting_id: this.meetingId, ...segment });
        this.envelope = 0.12;
        this.scheduleSpeech(this.rng.int(500, 3200));
      }
    };
    this.speechTimer = setTimeout(tick, 200);
  }

  private scheduleFrame(delay: number): void {
    if (this.frameTimer) clearTimeout(this.frameTimer);
    this.frameTimer = setTimeout(() => this.keepFrame(), delay);
  }

  private keepFrame(): void {
    if (this.phase !== "recording") return;
    if (this.streams.snapshots) {
      const index = this.frames.length;
      const spec = {
        deck: "Q3 roadmap.pptx",
        slide: this.slide,
        title: this.rng.pick(slideTitles),
        bullets: this.rng.shuffle(slideBullets).slice(0, this.rng.int(2, 4)),
        theme: this.theme,
      };
      const path = `meetings/${this.meetingId}/frames/${index.toString().padStart(6, "0")}.jpg`;
      const thumb = `meetings/${this.meetingId}/frames/thumbs/${index.toString().padStart(6, "0")}.jpg`;
      this.images.set(path, renderSlide(spec, 1920, 1200));
      this.images.set(thumb, renderSlide(spec, 192, 120));
      const frame: Frame = {
        index,
        offset_ms: this.elapsedMs,
        path,
        thumb_path: thumb,
        window_title: `Q3 roadmap.pptx — slide ${this.slide}`,
        text: null,
        width: 1920,
        height: 1200,
      };
      this.frames.push(frame);
      this.slide += 1;
      this.bus.emit("frames://kept", { meeting_id: this.meetingId, ...frame });
    }
    this.scheduleFrame(this.rng.int(25_000, 60_000));
  }

  private emitLevels(): void {
    const target = this.partial ? 0.55 + Math.random() * 0.4 : 0.06 + Math.random() * 0.08;
    this.envelope += (target - this.envelope) * 0.35;
    const bars = Array.from({ length: 24 }, (_, i) => {
      const centre = 1 - Math.abs(i - 11.5) / 12;
      const v = this.envelope * (0.5 + centre * 0.7) * (0.75 + Math.random() * 0.5);
      return Math.max(0.04, Math.min(1, v));
    });
    const speakingMe = this.partial?.source === "mic";
    const levels: Levels = {
      mic: speakingMe ? this.envelope : 0.05,
      system: speakingMe ? 0.05 : this.envelope,
      bars,
    };
    this.bus.emit("recording://levels", levels);
  }
}
