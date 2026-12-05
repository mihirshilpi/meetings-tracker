import type { Frame, MeetingDetail, MeetingSummary, Segment, Speaker } from "../types";
import { meetingTemplates, people, sentences, slideBullets, slideTitles, windowTitles } from "./content";
import { Rng } from "./random";
import { renderSlide, renderWindow, slideThemes } from "./slides";

export interface MockMeeting {
  detail: MeetingDetail;
  segments: Segment[];
  frames: Frame[];
  /** Frame images keyed by path (full) and thumb_path (192×120). */
  images: Map<string, string>;
}

export interface DatasetOptions {
  seed?: number;
  count?: number;
  /** Reference "now"; meetings are spread over the 3 weeks before it. */
  now?: Date;
}

const MS = { s: 1000, min: 60_000, h: 3_600_000, d: 86_400_000 } as const;

function startOfToday(now: Date): number {
  const d = new Date(now);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

export function summaryOf(detail: MeetingDetail): MeetingSummary {
  const { speakers: _speakers, folder_path: _folder, has_audio: _audio, audio: _block, has_backup: _backup, ...summary } = detail;
  return summary;
}

export function speakerKeyFor(index: number): string {
  return index === 0 ? "mic" : `spk_${index}`;
}

function fill(template: string, rng: Rng, topics: readonly string[], others: readonly string[]): string {
  return template
    .replace(/\{topic\}/g, () => rng.pick(topics))
    .replace(/\{name\}/g, () => rng.pick(others.length ? others : ["everyone"]));
}

/** Rough speaking rate: ~2.6 words/s plus a pause. */
function speechDuration(text: string, rng: Rng): number {
  const words = text.split(/\s+/).length;
  return Math.round((words / 2.6) * 1000 + rng.int(200, 900));
}

export function generateDataset(options: DatasetOptions = {}): MockMeeting[] {
  const seed = options.seed ?? 20261031;
  const count = options.count ?? 12;
  const now = options.now ?? new Date();
  const rng = new Rng(seed);
  const meetings: MockMeeting[] = [];

  // Spread 12 meetings across the last 21 days: always two today (so the "Today"
  // section and the "Today" scope have content), then weekdays, 1–2 per day.
  const dayOffsets: number[] = [0, 0];
  let day = 1;
  while (dayOffsets.length < count) {
    const d = new Date(now.getTime() - day * MS.d);
    const dow = d.getDay();
    if (dow !== 0 && dow !== 6) {
      dayOffsets.push(day);
      if (dayOffsets.length < count && rng.chance(0.45)) dayOffsets.push(day);
    }
    day += 1;
    if (day > 21) break;
  }

  const templates = rng.shuffle(meetingTemplates).slice(0, count);

  dayOffsets.forEach((offsetDays, i) => {
    const template = templates[i % templates.length];
    if (!template) return;
    const isToday = offsetDays === 0;
    const durationMs = rng.int(template.durationMin[0], template.durationMin[1]) * MS.min + rng.int(0, 59) * MS.s;
    const started = new Date(now);
    if (isToday) {
      // Ended 20 min / 3 h 20 min ago, never in the future, never before 07:00.
      const endedAgo = (i === 0 ? 20 : 200) * MS.min;
      started.setTime(Math.max(startOfToday(now) + 7 * MS.h, now.getTime() - endedAgo - durationMs));
      started.setSeconds(rng.int(0, 59), 0);
    } else {
      started.setDate(now.getDate() - offsetDays);
      started.setHours(rng.pick([9, 10, 11, 13, 14, 15, 16]), rng.pick([0, 0, 30, 15, 45]), rng.int(0, 59), 0);
    }
    const ended = new Date(started.getTime() + durationMs);

    const speakerCount = rng.int(4, 8); // includes Me
    const others = rng.shuffle(people).slice(0, speakerCount - 1);
    const unnamedCount = rng.chance(0.3) ? rng.int(1, 2) : 0;
    const speakers: Speaker[] = [
      { key: "mic", name: "Me", colour_index: 0, source: "mic", segment_count: 0, speech_ms: 0 },
      ...others.map<Speaker>((name, idx) => ({
        key: speakerKeyFor(idx + 1),
        name: idx >= others.length - unnamedCount ? null : name,
        colour_index: (idx + 1) % 8,
        source: idx >= others.length - unnamedCount ? "diarization" : "ax",
        segment_count: 0,
        speech_ms: 0,
      })),
    ];

    // Segments
    const targetSegments = rng.int(40, 300);
    const segments: Segment[] = [];
    let t = rng.int(3000, 15000);
    let current = rng.int(0, speakers.length - 1);
    const id = `m_${started.toISOString().replace(/[-:.TZ]/g, "").slice(0, 14)}_${i.toString(36)}`;
    const namedOthers = others.slice(0, others.length - unnamedCount);
    for (let s = 0; s < targetSegments && t < durationMs - 5000; s++) {
      if (rng.chance(0.55)) {
        let next = rng.int(0, speakers.length - 1);
        if (next === current) next = (next + 1) % speakers.length;
        current = next;
      }
      const speaker = speakers[current];
      if (!speaker) break;
      const text = fill(rng.pick(sentences), rng, template.topics, namedOthers.filter((n) => n !== speaker.name));
      const duration = speechDuration(text, rng);
      segments.push({
        id: `${id}_s${s.toString().padStart(4, "0")}`,
        offset_ms: t,
        duration_ms: duration,
        source: speaker.key === "mic" ? "mic" : "system",
        speaker_key: speaker.key,
        text,
        final: true,
      });
      speaker.segment_count += 1;
      speaker.speech_ms += duration;
      t += duration + (rng.chance(0.2) ? rng.int(4000, 20000) : rng.int(150, 2500));
    }
    // Stretch to fill the meeting when the sentence pool ran short.
    if (t < durationMs * 0.6 && segments.length > 0) {
      const scale = (durationMs * 0.95) / t;
      for (const seg of segments) seg.offset_ms = Math.round(seg.offset_ms * scale);
    }

    // Frames: deduped slides, every 1.5–8 minutes, sometimes none shared.
    const frames: Frame[] = [];
    const images = new Map<string, string>();
    const hasScreen = template.deck !== null || rng.chance(0.5);
    if (hasScreen) {
      const theme = rng.pick(slideThemes);
      let ft = rng.int(60, 240) * MS.s;
      let slide = rng.int(1, 4);
      let index = 0;
      while (ft < durationMs - 30 * MS.s) {
        const path = `meetings/${id}/frames/${index.toString().padStart(6, "0")}.jpg`;
        const thumb = `meetings/${id}/frames/thumbs/${index.toString().padStart(6, "0")}.jpg`;
        let title: string;
        let full: string;
        let small: string;
        let text: string | null = null;
        if (template.deck && rng.chance(0.78)) {
          const spec = {
            deck: template.deck,
            slide,
            title: rng.pick(slideTitles),
            bullets: rng.shuffle(slideBullets).slice(0, rng.int(2, 4)),
            theme,
          };
          title = `${template.deck} — slide ${slide}`;
          text = [spec.title, ...spec.bullets].join("\n");
          full = renderSlide(spec, 1920, 1200);
          small = renderSlide(spec, 192, 120);
          slide += rng.chance(0.85) ? 1 : -1;
          if (slide < 1) slide = 1;
        } else {
          const w = rng.pick(windowTitles);
          title = w.title;
          const localRng = new Rng(seed + index * 7919 + i);
          full = renderWindow(w.kind, w.title, 1920, 1200, localRng);
          small = renderWindow(w.kind, w.title, 192, 120, new Rng(seed + index * 7919 + i));
        }
        images.set(path, full);
        images.set(thumb, small);
        frames.push({ index, offset_ms: ft, path, thumb_path: thumb, window_title: title, text, width: 1920, height: 1200 });
        index += 1;
        ft += rng.int(90, 480) * MS.s;
      }
    }

    const detail: MeetingDetail = {
      id,
      title: i === 7 ? null : template.title, // one untitled meeting exercises the "Teams call" fallback
      app: i === 10 ? "manual" : "teams",
      started_at: started.toISOString(),
      ended_at: ended.toISOString(),
      duration_ms: durationMs,
      participants: [...speakers.filter((s) => s.key !== "mic" && s.name).map((s) => s.name as string), "Me"],
      frame_count: frames.length,
      recovered: i === 5,
      unreadable: false,
      processing: null,
      group_id: null,
      speakers,
      folder_path: `~/Library/Application Support/MeetingsTracker/meetings/${started.toISOString().replace(/:/g, "-").slice(0, 19)}Z-${id.slice(-4)}`,
      has_audio: i % 4 !== 3,
      // Three in four meetings keep audio; the rest show the "removed after 30 days" state.
      audio:
        i % 4 !== 3
          ? {
              files: [
                { stream: "system", file: "system.m4a", duration_ms: durationMs, bytes: Math.round((durationMs / 1000) * 3000) },
                { stream: "mic", file: "mic.m4a", duration_ms: durationMs, bytes: Math.round((durationMs / 1000) * 3000) },
              ],
              codec: "aac",
              pinned: i === 0,
            }
          : { files: [], pinned: false, purged_at: new Date(ended.getTime() + 30 * 86_400_000).toISOString(), purge_reason: "retention" },
      has_backup: false,
    };
    meetings.push({ detail, segments, frames, images });
  });

  meetings.sort((a, b) => b.detail.started_at.localeCompare(a.detail.started_at));
  return meetings;
}

/** Approximate on-disk size for the status bar. */
export function bytesOf(m: MockMeeting): number {
  return Math.round(m.frames.length * 190_000 + m.segments.length * 180 + (m.detail.has_audio ? (m.detail.duration_ms / 3_600_000) * 22_000_000 : 0));
}
