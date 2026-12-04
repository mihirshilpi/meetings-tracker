/**
 * Meeting groups: presentation helpers shared by the sidebar, the editor, the
 * list rows and the mock backend. The matching rules mirror `mt_core::groups`
 * (the Rust side is the authority; the copy here only drives the browser mock).
 */
import type { TileTint } from "../components/primitives";
import type { IconName } from "../icons";
import { glyphs } from "../icons/glyphs";
import type { GroupCondition, GroupInfo, GroupRules, MeetingSummary } from "../ipc/types";

/** `GroupInfo.colour_index` → tile tint. Order matches the editor's swatches. */
export const groupTints: readonly TileTint[] = ["blue", "green", "orange", "red", "purple", "teal", "pink", "indigo"];

export const groupTint = (colourIndex: number): TileTint => groupTints[((colourIndex % groupTints.length) + groupTints.length) % groupTints.length] as TileTint;

/** Icons the editor offers. */
export const groupIcons: readonly IconName[] = ["folder", "person.fill", "clock", "star.fill", "doc", "calendar", "mic", "link"];

/** A stored icon name, or the folder when it is missing or not one this build draws. */
export const groupIcon = (icon: string | null | undefined): IconName => (icon && icon in glyphs ? (icon as IconName) : "folder");

export const emptyRules = (): GroupRules => ({ match: "any", conditions: [] });

export const weekdayNames = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] as const;

const fold = (s: string): string => s.trim().split(/\s+/).filter(Boolean).join(" ").toLowerCase();

/** One condition in words, for the editor's summary and tooltips. */
export function describeCondition(c: GroupCondition): string {
  switch (c.kind) {
    case "title_contains":
      return `title contains “${c.text}”`;
    case "participant":
      return `${c.text} is in the meeting`;
    case "people_count":
      if (c.min !== null && c.min === c.max) return c.min === 2 ? "it is a 1:1" : `${c.min} people`;
      if (c.min !== null && c.max !== null) return `${c.min}–${c.max} people`;
      if (c.min !== null) return `${c.min} or more people`;
      return `up to ${c.max ?? 0} people`;
    case "weekday":
      return `on ${c.days.map((d) => weekdayNames[d] ?? "?").join(", ")}`;
    case "app":
      return c.app === "teams" ? "a Teams call" : "recorded by hand";
  }
}

/** "Title contains “standup” or it is a 1:1"; empty string when the group is filled by hand only. */
export function describeRules(rules: GroupRules): string {
  if (rules.conditions.length === 0) return "";
  const text = rules.conditions.map(describeCondition).join(rules.match === "all" ? " and " : " or ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Drops conditions that cannot match (empty text, no bounds, no days), as the backend does on save. */
export function cleanRules(rules: GroupRules): GroupRules {
  const conditions = rules.conditions.flatMap((c): GroupCondition[] => {
    switch (c.kind) {
      case "title_contains":
      case "participant": {
        const text = c.text.trim().split(/\s+/).filter(Boolean).join(" ");
        return text ? [{ ...c, text }] : [];
      }
      case "people_count": {
        if (c.min === null && c.max === null) return [];
        if (c.min !== null && c.max !== null && c.min > c.max) return [{ ...c, min: c.max, max: c.min }];
        return [c];
      }
      case "weekday": {
        const days = [...new Set(c.days.filter((d) => d >= 0 && d < 7))].sort((a, b) => a - b);
        return days.length ? [{ ...c, days }] : [];
      }
      case "app":
        return [c];
    }
  });
  return { match: rules.match, conditions };
}

function matchesCondition(m: MeetingSummary, c: GroupCondition): boolean {
  switch (c.kind) {
    case "title_contains": {
      const t = fold(c.text);
      return t !== "" && fold(m.title ?? "").includes(t);
    }
    case "participant": {
      const t = fold(c.text);
      return t !== "" && m.participants.some((p) => fold(p).includes(t));
    }
    case "people_count": {
      const n = m.participants.length;
      return n >= 2 && (c.min === null || n >= c.min) && (c.max === null || n <= c.max);
    }
    case "weekday":
      return c.days.includes((new Date(m.started_at).getDay() + 6) % 7);
    case "app":
      return m.app === c.app;
  }
}

export function matchesRules(m: MeetingSummary, rules: GroupRules): boolean {
  if (rules.conditions.length === 0) return false;
  return rules.match === "all" ? rules.conditions.every((c) => matchesCondition(m, c)) : rules.conditions.some((c) => matchesCondition(m, c));
}

/** The first group, in order, whose rules match. */
export function firstMatch<G extends Pick<GroupInfo, "id" | "rules">>(m: MeetingSummary, groups: readonly G[]): G | null {
  return groups.find((g) => matchesRules(m, g.rules)) ?? null;
}
