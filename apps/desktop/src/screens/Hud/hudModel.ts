/**
 * HUD state and copy (UI-SPEC §2.7, §2.12, §3). Pure functions: the component
 * holds a `HudState` and derives everything it draws from `contentFor()`.
 */
import type { DetectedCall, HudAction, HudShowEvent, HudVariant, MeetingSummary, Problem } from "../../ipc";
import type { IconName } from "../../icons";
import { formatDuration, formatTimer, participantsLine, snapshotsLine } from "../../lib/format";

/**
 * The spec's six variants plus "grace" (the stop-grace panel, "Call ended ·
 * finishing in N s"). The HUD builds the grace state itself from
 * `recording://grace` as well, so a backend that never sends
 * `hud://show { variant: "grace" }` still gets the panel.
 */
export type HudKind = HudVariant;

export interface HudState {
  kind: HudKind;
  call: DetectedCall | null;
  meeting: MeetingSummary | null;
  problem: Problem | null;
  /** Problem cleared: title reads "Back to full recording" for 3 s, then the panel slides out. */
  resolved: boolean;
  /** Saved after the disk filled up: title reads "Saved what fit". */
  partial: boolean;
  /** ISO instant the stop grace elapses (grace only). */
  graceEndsAt: string | null;
  /** Auto-dismiss from the payload; null = stays until acted on. */
  autoDismissMs: number | null;
  /** Bumps on every show so timers restart even when the variant repeats. */
  nonce: number;
}

export interface HudButton {
  label: string;
  /** `default` = accent fill (Return activates it); `standard` = translucent push button.
   *  Ignored by the `inline` layout, which always draws an 11 px plain text button. */
  style: "default" | "standard";
  action: HudAction;
}

export interface HudPlainButton {
  label: string;
  action: HudAction;
}

export type HudIcon = { kind: "app" } | { kind: "symbol"; name: IconName; tone: "orange" | "green" };

export interface HudContent {
  icon: HudIcon;
  title: string;
  /** Body lines, 11 px secondary; at most two lines are ever drawn. */
  lines: string[];
  /**
   * `stacked`: buttons live in a right-hand column (Detected, Recording, Saved, New call, Grace).
   * `inline`: the single 11 px plain action floats at the end of the body, bottom-right
   * (Blocked, Problem), so title and body keep the full column.
   */
  layout: "stacked" | "inline";
  primary: HudButton | null;
  secondary: HudPlainButton | null;
  /** Text for the hidden role="status" node (UI-SPEC §9). */
  announce: string;
}

let nonceCounter = 0;
export function nextNonce(): number {
  nonceCounter += 1;
  return nonceCounter;
}

const empty: Omit<HudState, "kind" | "nonce"> = {
  call: null,
  meeting: null,
  problem: null,
  resolved: false,
  partial: false,
  graceEndsAt: null,
  autoDismissMs: null,
};

/** Turns a `hud://show` payload into panel state. `diskFull` marks a Saved panel as "Saved what fit". */
export function stateFromShow(payload: HudShowEvent, options: { diskFull: boolean }): HudState {
  if (payload.variant === "grace") {
    return {
      ...empty,
      kind: "grace",
      meeting: payload.meeting ?? null,
      graceEndsAt: payload.grace_ends_at ?? null,
      autoDismissMs: payload.auto_dismiss_ms,
      nonce: nextNonce(),
    };
  }
  return {
    ...empty,
    kind: payload.variant,
    call: payload.call ?? null,
    meeting: payload.meeting ?? null,
    problem: payload.problem ?? null,
    partial: payload.variant === "saved" && options.diskFull,
    autoDismissMs: payload.auto_dismiss_ms,
    nonce: nextNonce(),
  };
}

export function graceState(endsAt: string, meeting: MeetingSummary | null): HudState {
  return { ...empty, kind: "grace", meeting, graceEndsAt: endsAt, autoDismissMs: null, nonce: nextNonce() };
}

/** “Q4 planning”, or "Microsoft Teams" while no AX title is readable (UI-SPEC §2.7 A). */
export function callName(call: DetectedCall | null): string {
  const t = call?.title?.trim();
  return t ? `“${t}”` : "Microsoft Teams";
}

function peopleSuffix(call: DetectedCall | null): string {
  const n = call?.participant_count;
  if (n === null || n === undefined) return "";
  return ` · ${n} ${n === 1 ? "person" : "people"}`;
}

function savedMeta(meeting: MeetingSummary | null): string {
  if (!meeting) return "";
  const parts = [formatDuration(meeting.duration_ms), snapshotsLine(meeting.frame_count), participantsLine(meeting.participants)];
  return parts.filter((p) => p.length > 0).join(" · ");
}

export function secondsLeft(iso: string, now: number): number {
  return Math.max(0, Math.ceil((new Date(iso).getTime() - now) / 1000));
}

const warning: HudIcon = { kind: "symbol", name: "exclamationmark.triangle.fill", tone: "orange" };
const check: HudIcon = { kind: "symbol", name: "checkmark.circle.fill", tone: "green" };
const app: HudIcon = { kind: "app" };

/**
 * Copy and controls for a state. `now` drives the two live numbers (grace
 * countdown, "The current recording is 23:41 long"); `liveStartedAt` is the
 * running recording's start when the payload carries no meeting.
 */
export function contentFor(state: HudState, now: number, liveStartedAt: string | null): HudContent {
  switch (state.kind) {
    case "detected": {
      const title = state.call?.in_progress_at_launch ? "Teams call in progress" : "Teams call started";
      return {
        icon: app,
        title,
        lines: [`${callName(state.call)}${peopleSuffix(state.call)}`, "Mic, others' audio and snapshots"],
        layout: "stacked",
        primary: { label: "Record", style: "default", action: "primary" },
        secondary: { label: "Not now", action: "secondary" },
        announce: `${title}. ${callName(state.call)}. Record, or not now.`,
      };
    }
    case "blocked": {
      const body = "Screen Recording is off, so others' audio and the shared screen can't be captured.";
      return {
        icon: warning,
        title: "Can't record this call",
        lines: [body],
        layout: "inline",
        primary: { label: "Open System Settings", style: "standard", action: "primary" },
        secondary: null,
        announce: `Can't record this call. ${body}`,
      };
    }
    case "recording": {
      const teams = state.call !== null;
      const title = teams ? "Recording Teams call" : "Recording";
      return {
        icon: app,
        title,
        lines: [teams ? callName(state.call) : "Microphone, system audio and snapshots"],
        layout: "stacked",
        primary: { label: "Stop", style: "standard", action: "primary" },
        secondary: null,
        announce: `${title}.`,
      };
    }
    case "grace": {
      const left = state.graceEndsAt ? secondsLeft(state.graceEndsAt, now) : 0;
      const body = left > 0 ? `Finishing the recording in ${left} s` : "Finishing the recording";
      return {
        icon: app,
        title: "Teams call ended",
        lines: [body],
        layout: "stacked",
        primary: { label: "Keep Recording", style: "standard", action: "primary" },
        secondary: null,
        announce: `Teams call ended. ${body}.`,
      };
    }
    case "saved": {
      const title = state.partial ? "Saved what fit" : "Meeting saved";
      const meta = savedMeta(state.meeting);
      return {
        icon: check,
        title,
        lines: meta ? [meta] : [],
        layout: "stacked",
        primary: { label: "Open", style: "default", action: "primary" },
        secondary: null,
        announce: meta ? `${title}. ${meta}.` : `${title}.`,
      };
    }
    case "problem": {
      if (state.resolved) {
        return {
          icon: check,
          title: "Back to full recording",
          lines: [],
          layout: "inline",
          primary: null,
          secondary: null,
          announce: "Back to full recording.",
        };
      }
      const p = state.problem;
      const title = p?.title ?? "Something needs your attention";
      const body = p?.body ?? "";
      return {
        icon: warning,
        title,
        lines: body ? [body] : [],
        layout: "inline",
        primary: p?.action ? { label: p.action.label, style: "standard", action: "primary" } : null,
        secondary: null,
        announce: body ? `${title}. ${body}` : title,
      };
    }
    case "newCall": {
      const startedAt = state.meeting?.started_at ?? liveStartedAt;
      const elapsed = startedAt ? Math.max(0, now - new Date(startedAt).getTime()) : null;
      const lines = [`${callName(state.call)} started`];
      if (elapsed !== null) lines.push(`The current recording is ${formatTimer(elapsed)} long`);
      return {
        icon: app,
        title: "New Teams call",
        lines,
        layout: "stacked",
        primary: { label: "Switch", style: "default", action: "primary" },
        secondary: { label: "Keep recording", action: "secondary" },
        announce: `New Teams call. ${lines.join(". ")}. Switch, or keep recording.`,
      };
    }
  }
}

/** True while the panel shows a number that changes every second. */
export function ticks(state: HudState | null): boolean {
  return state !== null && (state.kind === "grace" || state.kind === "newCall");
}

/** What auto-dismiss means for a variant: New call expiry is "Keep recording" (UI-SPEC §2.7 E). */
export function expiryAction(kind: HudKind): HudAction {
  return kind === "newCall" ? "secondary" : "close";
}
