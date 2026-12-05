/**
 * Pure helpers for the ⌘K palette: the flat list of things ↑↓ moves through, and filter-value autocomplete.
 */
import type { MeetingSummary, SearchFacets, SearchHit, SearchResult } from "../../ipc";

export type PaletteItem =
  | { kind: "suggestion"; label: string; detail: string; insert: string }
  | { kind: "hint"; label: string; detail: string; insert: string }
  | { kind: "meeting"; meeting: MeetingSummary; total: number }
  | { kind: "hit"; hit: SearchHit; hitIndex: number; meeting: MeetingSummary };

/** Syntax shown while the box is empty; picking one types it. */
export const hints: { label: string; detail: string; insert: string }[] = [
  { label: "speaker:", detail: "What one person said", insert: "speaker:" },
  { label: "after:", detail: "Since a date: 2026-11-01, today, 7d", insert: "after:" },
  { label: "in:slides", detail: "Only what was on shared screens", insert: "in:slides " },
  { label: "\"exact phrase\"", detail: "Words together, in this order", insert: "\"" },
];

const valueKeys: Record<string, "speakers" | "apps" | "groups" | "kinds"> = {
  speaker: "speakers",
  by: "speakers",
  app: "apps",
  group: "groups",
  in: "kinds",
};
const kinds = ["transcript", "slides", "title"];

/** The token being typed (after the last space outside quotes) and where it starts. */
export function lastToken(query: string): { token: string; start: number } {
  let start = 0;
  let quoted = false;
  for (let i = 0; i < query.length; i++) {
    const c = query[i];
    if (c === "\"") quoted = !quoted;
    else if (!quoted && /\s/.test(c as string)) start = i + 1;
  }
  return { token: query.slice(start), start };
}

/** Completions for a filter value being typed, e.g. `speaker:pr` → "Priya Natarajan". At most five. */
export function suggestions(query: string, facets: SearchFacets | null): PaletteItem[] {
  const { token, start } = lastToken(query);
  const m = /^([a-z]+):"?([^"]*)$/i.exec(token);
  if (!m) return [];
  const key = (m[1] as string).toLowerCase();
  const typed = (m[2] as string).toLowerCase();
  const source = valueKeys[key];
  if (!source) return [];
  const values: { value: string; detail: string }[] =
    source === "kinds"
      ? kinds.map((value) => ({ value, detail: "" }))
      : (facets?.[source] ?? []).map((f) => ({ value: f.value, detail: `${f.meetings} meeting${f.meetings === 1 ? "" : "s"}` }));
  return values
    .filter((v) => v.value.toLowerCase() !== typed && v.value.toLowerCase().split(/\s+/).concat(v.value.toLowerCase()).some((w) => w.startsWith(typed)))
    .slice(0, 5)
    .map((v) => {
      const quoted = /\s/.test(v.value) ? `"${v.value}"` : v.value;
      return { kind: "suggestion", label: `${key}:${v.value}`, detail: v.detail, insert: `${query.slice(0, start)}${key}:${quoted} ` };
    });
}

/** Everything ↑↓ can land on, in display order. */
export function buildItems(query: string, result: SearchResult | null, facets: SearchFacets | null, recent: readonly MeetingSummary[]): PaletteItem[] {
  const items: PaletteItem[] = suggestions(query, facets);
  if (!query.trim()) {
    for (const h of hints) items.push({ kind: "hint", ...h });
    for (const meeting of recent.slice(0, 6)) items.push({ kind: "meeting", meeting, total: 0 });
    return items;
  }
  let hitIndex = 0;
  for (const group of result?.groups ?? []) {
    // A group without hits is a meeting matched by filters alone; with hits, the header is not a stop.
    if (group.hits.length === 0) items.push({ kind: "meeting", meeting: group.meeting, total: group.total });
    for (const hit of group.hits) items.push({ kind: "hit", hit, hitIndex: hitIndex++, meeting: group.meeting });
  }
  return items;
}

/** "Search by meaning is on" / "Preparing 12 meetings…" / "" (keywords only; nothing to say). */
export function semanticStatus(facets: SearchFacets | null): string {
  if (!facets?.semantic_ready) return "";
  return facets.semantic_pending > 0 ? `Preparing ${facets.semantic_pending} meeting${facets.semantic_pending === 1 ? "" : "s"} for search by meaning` : "Search by meaning is on";
}
