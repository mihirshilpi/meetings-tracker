/**
 * Pure helpers for the detail column: speaker grouping (UI-SPEC §2.1), the
 * playhead mapping (§4), copy formats (§2.1) and the transcript row model the
 * virtualiser renders (groups interleaved with screen-change markers).
 */
import type { Frame, Mark, MeetingDetail, Partial as PartialText, SearchHit, Segment, Speaker } from "../../ipc";
import { colourIndexForKey, formatOffset, speakerLabel } from "../../lib/format";

/** Consecutive segments with the same speaker and < 4 s gap (UI-SPEC §2.1). */
export const GROUP_GAP_MS = 4000;

export interface SegmentGroup {
  id: string;
  speakerKey: string;
  offsetMs: number;
  /** End of the last segment in the group. */
  endMs: number;
  segments: Segment[];
  text: string;
}

export function groupSegments(segments: Segment[]): SegmentGroup[] {
  const groups: SegmentGroup[] = [];
  let current: SegmentGroup | null = null;
  for (const seg of segments) {
    if (current && current.speakerKey === seg.speaker_key && seg.offset_ms - current.endMs < GROUP_GAP_MS) {
      current.segments.push(seg);
      current.endMs = Math.max(current.endMs, seg.offset_ms + seg.duration_ms);
      current.text = `${current.text} ${seg.text}`.trim();
    } else {
      current = {
        id: seg.id,
        speakerKey: seg.speaker_key,
        offsetMs: seg.offset_ms,
        endMs: seg.offset_ms + seg.duration_ms,
        segments: [seg],
        text: seg.text,
      };
      groups.push(current);
    }
  }
  return groups;
}

/** Transcript rows: one per group plus one marker per frame, in time order. */
export type TranscriptRow =
  | { kind: "group"; key: string; group: SegmentGroup; offsetMs: number }
  | { kind: "marker"; key: string; frame: Frame; offsetMs: number }
  | { kind: "mark"; key: string; mark: Mark; offsetMs: number }
  | { kind: "partial"; key: string; partial: PartialText; offsetMs: number; continues: boolean };

const noMarks: readonly Mark[] = [];

export function buildRows(groups: SegmentGroup[], frames: Frame[], partial: PartialText | null, marks: readonly Mark[] = noMarks): TranscriptRow[] {
  const rows: TranscriptRow[] = [];
  let f = 0;
  let k = 0;
  const markRow = (mark: Mark): TranscriptRow => ({ kind: "mark", key: `m${mark.id}`, mark, offsetMs: mark.offset_ms });
  // Markers sit where `![mm:ss](frames/…)` lines sit in transcript.md: before the first group at or after the frame.
  // A mark sits after the group that was being said when it was made: before the first group that starts later.
  for (const group of groups) {
    while (k < marks.length && (marks[k] as Mark).offset_ms < group.offsetMs) {
      rows.push(markRow(marks[k] as Mark));
      k += 1;
    }
    while (f < frames.length && (frames[f] as Frame).offset_ms <= group.offsetMs) {
      const frame = frames[f] as Frame;
      rows.push({ kind: "marker", key: `f${frame.index}`, frame, offsetMs: frame.offset_ms });
      f += 1;
    }
    rows.push({ kind: "group", key: group.id, group, offsetMs: group.offsetMs });
  }
  while (f < frames.length || k < marks.length) {
    const frame = frames[f];
    const mark = marks[k];
    if (mark && (!frame || mark.offset_ms < frame.offset_ms)) {
      rows.push(markRow(mark));
      k += 1;
    } else if (frame) {
      rows.push({ kind: "marker", key: `f${frame.index}`, frame, offsetMs: frame.offset_ms });
      f += 1;
    }
  }
  if (partial && partial.text) {
    const last = groups[groups.length - 1];
    const continues = last !== undefined && last.speakerKey === partial.speaker_key;
    rows.push({ kind: "partial", key: "partial", partial, offsetMs: last ? last.endMs : 0, continues });
  }
  return rows;
}

/** True when any line of the group was corrected (by hand or by the vocabulary). */
export function groupEdited(group: SegmentGroup): boolean {
  return group.segments.some((seg) => seg.asr_text !== undefined);
}

/** What the recogniser originally wrote for the group, for the "Edited" tooltip. */
export function groupOriginalText(group: SegmentGroup): string {
  return group.segments.map((seg) => seg.asr_text ?? seg.text).join(" ");
}

/** Active frame for `t`: the frame with the greatest offset ≤ t; null before the first frame. */
export function activeFrameIndex(frames: Frame[], t: number): number | null {
  let lo = 0;
  let hi = frames.length - 1;
  let found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if ((frames[mid] as Frame).offset_ms <= t) {
      found = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return found < 0 ? null : found;
}

/** Current group for `t`: contains t, or the previous group when t falls in a gap. */
export function currentGroupIndex(groups: SegmentGroup[], t: number): number | null {
  let lo = 0;
  let hi = groups.length - 1;
  let found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if ((groups[mid] as SegmentGroup).offsetMs <= t) {
      found = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return found < 0 ? null : found;
}

/** First row index whose offset is ≥ t (the row to place at 1/3 viewport after a seek). */
export function firstRowAtOrAfter(rows: TranscriptRow[], t: number, kind: "group" | "any" = "group"): number {
  let best = -1;
  for (let i = 0; i < rows.length; i += 1) {
    const r = rows[i] as TranscriptRow;
    if (kind === "group" && r.kind !== "group") continue;
    if (r.offsetMs >= t) return i;
    best = i;
  }
  return Math.max(0, best);
}

export function speakerOf(detail: MeetingDetail | null, key: string): Speaker {
  const found = detail?.speakers.find((s) => s.key === key);
  if (found) return found;
  const colour = colourIndexForKey(key, detail?.speakers.map((s) => s.colour_index));
  return { key, name: key === "mic" ? "Me" : null, colour_index: colour, source: key === "mic" ? "mic" : "diarization", segment_count: 0, speech_ms: 0 };
}

export function speakerName(detail: MeetingDetail | null, key: string): string {
  const sp = speakerOf(detail, key);
  return speakerLabel(sp.name, sp.colour_index);
}

/** `[02:10] Priya: text` (UI-SPEC §2.1 copy format). */
export function groupLine(group: SegmentGroup, detail: MeetingDetail | null): string {
  return `[${formatOffset(group.offsetMs)}] ${speakerName(detail, group.speakerKey)}: ${group.text}`;
}

/** `[02:10](meeting://<id>?t=130000)` */
export function deepLink(meetingId: string, ms: number): string {
  return `[${formatOffset(ms)}](meeting://${meetingId}?t=${Math.round(ms)})`;
}

/** Hits for one meeting, sorted by offset (find ticks, "3 of 7"). */
export function hitsForMeeting(groups: { meeting: { id: string }; hits: SearchHit[] }[] | undefined, meetingId: string | null): SearchHit[] {
  if (!groups || !meetingId) return [];
  const g = groups.find((x) => x.meeting.id === meetingId);
  return g ? [...g.hits].sort((a, b) => a.offset_ms - b.offset_ms) : [];
}

/** Search terms worth highlighting: words of two or more characters. */
export function searchTerms(query: string): string[] {
  return query
    .split(/\s+/)
    .map((w) => w.trim())
    .filter((w) => w.length >= 2);
}

/** Middle truncation for window titles: "Q3 roadmap.pptx — slide 4" stays whole; long paths lose their middle. */
export function truncateMiddle(text: string, max = 72): string {
  if (text.length <= max) return text;
  const keep = Math.max(8, Math.floor((max - 1) / 2));
  return `${text.slice(0, keep)}…${text.slice(text.length - keep)}`;
}

/** "6 min 12 s" of speech for the rename popover. */
export function formatSpeech(ms: number): string {
  const total = Math.round(ms / 1000);
  const m = Math.floor(total / 60);
  const s = total % 60;
  if (m === 0) return `${s} s`;
  return s ? `${m} min ${s} s` : `${m} min`;
}

/** Rough row height before measurement: header + wrapped body lines + 16 px group gap. */
export function estimateRowHeight(row: TranscriptRow, charsPerLine: number): number {
  if (row.kind === "marker") return 32;
  if (row.kind === "mark") return 30;
  const text = row.kind === "group" ? row.group.text : row.partial.text;
  const lines = Math.max(1, Math.ceil(text.length / Math.max(20, charsPerLine)));
  const header = row.kind === "partial" && row.continues ? 0 : 18;
  return header + lines * 20 + 16;
}

/** Previous (-1) / next (+1) frame index relative to the playhead; null when there is none. */
export function stepFrameIndex(frames: Frame[], t: number, dir: -1 | 1): number | null {
  if (frames.length === 0) return null;
  const active = activeFrameIndex(frames, t);
  if (dir > 0) {
    const next = active === null ? 0 : active + 1;
    return next < frames.length ? next : null;
  }
  if (active === null) return null;
  // Behind the active frame's own offset, "previous" is the frame before it; on top of it, re-seek to it.
  const activeFrame = frames[active] as Frame;
  if (t > activeFrame.offset_ms + 500) return active;
  return active > 0 ? active - 1 : null;
}

/** Index of the next group (dir +1) / previous group (dir -1) spoken by a different speaker than the current one. */
export function stepSpeakerIndex(groups: SegmentGroup[], t: number, dir: -1 | 1): number | null {
  if (groups.length === 0) return null;
  const current = currentGroupIndex(groups, t) ?? 0;
  const key = (groups[current] as SegmentGroup).speakerKey;
  for (let i = current + dir; i >= 0 && i < groups.length; i += dir) {
    if ((groups[i] as SegmentGroup).speakerKey !== key) return i;
  }
  return null;
}

/** The first segment at or after `t` (lightbox quote); null when none. */
export function segmentAtOrAfter(segments: Segment[], t: number): Segment | null {
  for (const seg of segments) if (seg.offset_ms >= t) return seg;
  return null;
}

/** Row index of the group row that contains index `groupIndex` in the row model. */
export function rowIndexOfGroup(rows: TranscriptRow[], groupId: string): number {
  return rows.findIndex((r) => r.kind === "group" && r.group.id === groupId);
}

/** Row index of the marker for a frame. */
export function rowIndexOfFrame(rows: TranscriptRow[], frameIndex: number): number {
  return rows.findIndex((r) => r.kind === "marker" && r.frame.index === frameIndex);
}

/** `<title> — mm-ss.jpg` as `save_frame` names it. */
export function frameFileName(title: string, ms: number): string {
  return `${title} — ${formatOffset(ms).replace(/:/g, "-")}.jpg`;
}

/** Highlight ranges of `terms` in `text` (case-insensitive), merged and sorted. */
export function matchRanges(text: string, terms: string[]): [number, number][] {
  if (terms.length === 0 || !text) return [];
  const lower = text.toLowerCase();
  const ranges: [number, number][] = [];
  for (const term of terms) {
    const t = term.toLowerCase();
    let from = 0;
    while (from < lower.length) {
      const i = lower.indexOf(t, from);
      if (i < 0) break;
      ranges.push([i, i + t.length]);
      from = i + t.length;
    }
  }
  ranges.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const r of ranges) {
    const last = merged[merged.length - 1];
    if (last && r[0] <= last[1]) last[1] = Math.max(last[1], r[1]);
    else merged.push([r[0], r[1]]);
  }
  return merged;
}

export interface GalleryItem {
  frame: Frame;
  /** Position in the unfiltered list. */
  pos: number;
  /** What to show under the thumbnail: the text around the first match, or the start of the text. */
  snippet: string | null;
}

const SNIPPET_CHARS = 90;

/**
 * Snapshots whose window title or on-screen text contains every word of `query`
 * (case-insensitive). An empty query keeps them all.
 */
export function filterFrames(frames: Frame[], query: string): GalleryItem[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const out: GalleryItem[] = [];
  frames.forEach((frame, pos) => {
    const flat = (frame.text ?? "").replace(/\s+/g, " ").trim();
    const hay = `${frame.window_title ?? ""}\n${flat}`.toLowerCase();
    if (!words.every((w) => hay.includes(w))) return;
    let snippet: string | null = null;
    if (flat) {
      const first = words.length ? flat.toLowerCase().indexOf(words[0] as string) : -1;
      const start = first > SNIPPET_CHARS / 2 ? first - 30 : 0;
      snippet = `${start > 0 ? "…" : ""}${flat.slice(start, start + SNIPPET_CHARS)}${flat.length > start + SNIPPET_CHARS ? "…" : ""}`;
    }
    out.push({ frame, pos, snippet });
  });
  return out;
}
