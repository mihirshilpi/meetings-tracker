/**
 * Formatting helpers shared by every screen. Dates/times use Intl with the
 * system locale (UI-SPEC §9); offsets are mm:ss (h:mm:ss past an hour).
 */
import type { MeetingSummary } from "../ipc";

/** 130000 → "02:10"; 3_725_000 → "1:02:05". */
export function formatOffset(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const ss = s.toString().padStart(2, "0");
  if (h > 0) return `${h}:${m.toString().padStart(2, "0")}:${ss}`;
  return `${m.toString().padStart(2, "0")}:${ss}`;
}

/** Timer digits for the pill / live row: "12:41" (no leading zero past an hour: "1:02:05"). */
export const formatTimer = formatOffset;

/** 2_880_000 → "48 min"; 5_400_000 → "1 h 30 min"; < 1 min → "under a minute". */
export function formatDuration(ms: number): string {
  const min = Math.round(ms / 60_000);
  if (min < 1) return "under a minute";
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  const rest = min % 60;
  return rest ? `${h} h ${rest} min` : `${h} h`;
}

/** "12 minutes 41 seconds" for aria-valuetext. */
export function formatOffsetSpoken(ms: number): string {
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const parts: string[] = [];
  if (h) parts.push(`${h} hour${h === 1 ? "" : "s"}`);
  if (m) parts.push(`${m} minute${m === 1 ? "" : "s"}`);
  parts.push(`${s} second${s === 1 ? "" : "s"}`);
  return parts.join(" ");
}

export function formatBytes(bytes: number): string {
  if (bytes < 1_000_000) return `${Math.round(bytes / 1000)} KB`;
  if (bytes < 1_000_000_000) return `${Math.round(bytes / 1_000_000)} MB`;
  const gb = bytes / 1_000_000_000;
  return `${gb >= 100 ? Math.round(gb) : gb.toFixed(1)} GB`;
}

const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const dateFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", day: "numeric", month: "short", year: "numeric" });
const weekdayFmt = new Intl.DateTimeFormat(undefined, { weekday: "long" });
const monthFmt = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric" });

/** "14:02" (or "2:02 PM" depending on the system). */
export function formatTime(iso: string): string {
  return timeFmt.format(new Date(iso));
}

/** "Fri 31 Oct 2026 · 14:02 · 48 min" (meta line). */
export function formatMeetingMeta(m: Pick<MeetingSummary, "started_at" | "duration_ms">): string {
  const d = new Date(m.started_at);
  return `${dateFmt.format(d)} · ${timeFmt.format(d)} · ${formatDuration(m.duration_ms)}`;
}

function startOfDay(d: Date): number {
  const x = new Date(d);
  x.setHours(0, 0, 0, 0);
  return x.getTime();
}

/** List section label: Today · Yesterday · <weekday> · Last week · <Month YYYY>. */
export function sectionLabelFor(iso: string, now: Date = new Date()): string {
  const d = new Date(iso);
  const dayDiff = Math.round((startOfDay(now) - startOfDay(d)) / 86_400_000);
  if (dayDiff <= 0) return "Today";
  if (dayDiff === 1) return "Yesterday";
  if (dayDiff < 7) return weekdayFmt.format(d);
  if (dayDiff < 14) return "Last week";
  return monthFmt.format(d);
}

/** Relative day for the menu bar "Recent" block: "14:02" today, else "Yesterday" / weekday / date. */
export function relativeDay(iso: string, now: Date = new Date()): string {
  const label = sectionLabelFor(iso, now);
  return label === "Today" ? formatTime(iso) : label === "Last week" ? dateFmt.format(new Date(iso)) : label;
}

/** When someone was last seen, for "last …": "today", "yesterday", a weekday, or a date. */
export function lastSeenDay(iso: string, now: Date = new Date()): string {
  const label = sectionLabelFor(iso, now);
  if (label === "Today") return "today";
  if (label === "Yesterday") return "yesterday";
  return label === "Last week" || /\d{4}$/.test(label) ? dateFmt.format(new Date(iso)) : label;
}

/** "Priya, Daniel, Me" truncated to `max` names with "+N"; "Me" stays last. */
export function participantsLine(participants: string[], max = 3): string {
  const others = participants.filter((p) => p !== "Me");
  const hasMe = participants.includes("Me");
  const shown = others.slice(0, hasMe ? max - 1 : max);
  const rest = others.length - shown.length;
  const parts = [...shown, ...(hasMe ? ["Me"] : [])];
  return rest > 0 ? `${parts.join(", ")}, +${rest}` : parts.join(", ");
}

/** What a call of this app is called: "Teams call", "Zoom meeting", "Google Meet call", "Slack huddle". */
export function callWord(app: MeetingSummary["app"] | null | undefined): string {
  switch (app) {
    case "zoom":
      return "Zoom meeting";
    case "meet":
      return "Google Meet call";
    case "slack":
      return "Slack huddle";
    case "manual":
      return "Recording";
    default:
      return "Teams call";
  }
}

/** The app's own name, for a call without a title. */
export function appName(app: MeetingSummary["app"] | null | undefined): string {
  switch (app) {
    case "zoom":
      return "Zoom";
    case "meet":
      return "Google Meet";
    case "slack":
      return "Slack";
    default:
      return "Microsoft Teams";
  }
}

/** Title fallback (UI-SPEC §2.1): the app's word for a call, or "Recording" for manual recordings. */
export function titleOf(m: Pick<MeetingSummary, "title" | "app">): string {
  return m.title && m.title.trim() ? m.title : callWord(m.app);
}

/** "6 snapshots" / "1 snapshot"; empty string when zero (line 3 is omitted). */
export function snapshotsLine(count: number): string {
  if (count <= 0) return "";
  return `${count} snapshot${count === 1 ? "" : "s"}`;
}

/** "142 meetings · 31.2 GB" */
export function statusLine(count: number, bytes: number): string {
  return `${count} meeting${count === 1 ? "" : "s"} · ${formatBytes(bytes)}`;
}

/** Seconds remaining until an ISO instant, clamped at 0. */
export function secondsUntil(iso: string, now = Date.now()): number {
  return Math.max(0, Math.ceil((new Date(iso).getTime() - now) / 1000));
}

/** Speaker display name: the name, or "Speaker N" (N = colour_index + 1) for unnamed clusters. */
/**
 * Colour index for a speaker key the backend has not described yet (a live
 * cluster seen first in a segment). Deterministic from the key's number
 * (`spk_3` → 3, the backend's own mapping) so the transcript, the chip row and a
 * later `get_meeting` agree; 0 stays reserved for "Me". Falls back to the first
 * free index 1…7 when the preferred one is taken.
 */
export function colourIndexForKey(key: string, taken: readonly number[] = []): number {
  if (key === "mic") return 0;
  const n = Number.parseInt(key.replace(/\D/g, ""), 10);
  const preferred = Number.isFinite(n) ? n % 8 : -1;
  if (preferred > 0 && !taken.includes(preferred)) return preferred;
  for (let i = 1; i < 8; i += 1) if (!taken.includes(i)) return i;
  return preferred > 0 ? preferred : 1 + (taken.length % 7);
}

export function speakerLabel(name: string | null, colourIndex: number): string {
  return name ?? `Speaker ${colourIndex + 1}`;
}

/** Initials for avatars: "Priya" → "Pr", "Daniel Ortiz" → "DO". */
export function initialsOf(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  if (parts.length === 0) return "";
  if (parts.length === 1) return (parts[0] as string).slice(0, 2);
  return `${(parts[0] as string)[0] ?? ""}${(parts[parts.length - 1] as string)[0] ?? ""}`;
}

const shortcutGlyphs: Record<string, string> = {
  control: "⌃", ctrl: "⌃", alt: "⌥", option: "⌥", shift: "⇧", super: "⌘", cmd: "⌘", command: "⌘", meta: "⌘",
  enter: "↩", return: "↩", escape: "⎋", esc: "⎋", backspace: "⌫", delete: "⌦", space: "␣", tab: "⇥",
  arrowleft: "←", arrowright: "→", arrowup: "↑", arrowdown: "↓", left: "←", right: "→", up: "↑", down: "↓",
};

/** Converts a Tauri accelerator "Control+Alt+Super+R" to "⌃⌥⌘R". Already-glyph strings pass through. */
export function formatShortcut(keys: string): string {
  if (!keys.includes("+")) return keys;
  return keys
    .split("+")
    .map((part) => shortcutGlyphs[part.toLowerCase()] ?? part.toUpperCase())
    .join("");
}
