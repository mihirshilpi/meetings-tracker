/**
 * Pure helpers for the list column: day sections, flattened search hits,
 * snippet parsing and the short relative day used by result groups.
 */
import type { MeetingSummary, SearchGroup, SearchHit } from "../../ipc";
import { formatTime, sectionLabelFor } from "../../lib/format";

/** DOM id of a meeting row (also what `aria-activedescendant` points at). */
export const rowDomId = (id: string): string => `mt-row-${id}`;

/** DOM id of a search hit by its flat index. */
export const hitDomId = (index: number): string => `mt-hit-${index}`;

export interface DaySection {
  label: string;
  rows: MeetingSummary[];
}

/** Groups rows (newest first) into sticky sections: Today · Yesterday · <weekday> · Last week · <Month YYYY>. */
export function buildSections(rows: readonly MeetingSummary[], now: Date = new Date()): DaySection[] {
  const sorted = [...rows].sort((a, b) => Date.parse(b.started_at) - Date.parse(a.started_at));
  const sections: DaySection[] = [];
  for (const row of sorted) {
    const label = sectionLabelFor(row.started_at, now);
    const last = sections[sections.length - 1];
    if (last && last.label === label) last.rows.push(row);
    else sections.push({ label, rows: [row] });
  }
  return sections;
}

export interface FlatHit {
  index: number;
  groupIndex: number;
  hit: SearchHit;
}

/** Hits in display order; `index` is what `actions.setActiveHit` and ⌘G step through. */
export function flattenHits(groups: readonly SearchGroup[]): FlatHit[] {
  const out: FlatHit[] = [];
  groups.forEach((g, groupIndex) => {
    for (const hit of g.hits) out.push({ index: out.length, groupIndex, hit });
  });
  return out;
}

export interface SnippetRun {
  text: string;
  match: boolean;
}

const entities: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": "\"", "&#39;": "'", "&apos;": "'", "&nbsp;": " " };

function decodeEntities(s: string): string {
  return s.replace(/&(amp|lt|gt|quot|#39|apos|nbsp);/g, (m) => entities[m] ?? m);
}

/**
 * Turns FTS5 `snippet()` HTML (`<b>` / `<mark>` around matches) into runs, so the
 * list never injects HTML. Any other tag is dropped.
 */
export function parseSnippet(html: string): SnippetRun[] {
  const runs: SnippetRun[] = [];
  let match = false;
  for (const token of html.split(/(<\/?(?:b|mark|strong)>|<[^>]+>)/gi)) {
    if (!token) continue;
    if (/^<\/?(b|mark|strong)>$/i.test(token)) {
      match = !token.startsWith("</");
      continue;
    }
    if (token.startsWith("<")) continue;
    const text = decodeEntities(token);
    const last = runs[runs.length - 1];
    if (last && last.match === match) last.text += text;
    else runs.push({ text, match });
  }
  return runs;
}

const shortWeekday = new Intl.DateTimeFormat(undefined, { weekday: "short" });
const shortDate = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short" });

/** Result-group trailing label: "14:02" today, "Yesterday", "Fri" within the week, else "24 Oct". */
export function shortDay(iso: string, now: Date = new Date()): string {
  const label = sectionLabelFor(iso, now);
  if (label === "Today") return formatTime(iso);
  if (label === "Yesterday") return label;
  const d = new Date(iso);
  const days = Math.round((startOfDay(now) - startOfDay(d)) / 86_400_000);
  return days < 7 ? shortWeekday.format(d) : shortDate.format(d);
}

function startOfDay(d: Date): number {
  const x = new Date(d);
  x.setHours(0, 0, 0, 0);
  return x.getTime();
}

/** "3 meetings · 7 results" */
export function resultsSummary(meetings: number, hits: number): string {
  return `${meetings} meeting${meetings === 1 ? "" : "s"} · ${hits} result${hits === 1 ? "" : "s"}`;
}
