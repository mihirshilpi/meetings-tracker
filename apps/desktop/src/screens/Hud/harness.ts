/**
 * Preview harness: `/hud.html?variant=<name>` renders one variant with mock
 * data so every panel can be screenshotted without a backend.
 *
 * Query parameters
 *   variant   one of `harnessVariants` (required to enter harness mode)
 *   theme     light | dark            → data-theme on <html> (what the Rust side sets)
 *   hover     1                       → draw the hover state (✕ visible, timer paused)
 *   dismiss   1                       → keep the payload's auto-dismiss timer (off by default so shots are stable)
 *   rt / rm   1                       → data-reduce-transparency / data-reduce-motion
 *   backdrop  0                       → no wallpaper behind the panel
 */
import type { DetectedCall, MeetingSummary } from "../../ipc";
import { problemCatalog } from "../../ipc/mock/problems";
import { graceState, nextNonce, stateFromShow, type HudState } from "./hudModel";

export const harnessVariants = [
  "detected",
  "detected-untitled",
  "detected-launch",
  "blocked",
  "recording",
  "recording-manual",
  "grace",
  "problem",
  "problem-mic",
  "problem-audio",
  "problem-disk",
  "problem-model",
  "problem-frames",
  "problem-resolved",
  "saved",
  "saved-partial",
  "saved-long",
  "newCall",
] as const;

export type HarnessVariant = (typeof harnessVariants)[number];

export interface Harness {
  variant: HarnessVariant;
  state: HudState;
  /** The running recording's start, for "The current recording is 23:41 long". */
  liveStartedAt: string | null;
  hover: boolean;
  backdrop: boolean;
  theme: "light" | "dark" | null;
}

const now = Date.now();
const iso = (msAgo: number) => new Date(now - msAgo).toISOString();

const call = (over: Partial<DetectedCall> = {}): DetectedCall => ({
  call_id: "call_preview",
  app: "teams",
  title: "Q4 planning",
  participant_count: 3,
  detected_at: iso(2_000),
  in_progress_at_launch: false,
  ...over,
});

const meeting = (over: Partial<MeetingSummary> = {}): MeetingSummary => ({
  id: "mtg_preview",
  title: "Q4 planning",
  app: "teams",
  started_at: iso(48 * 60_000 + 30_000),
  ended_at: iso(30_000),
  duration_ms: 48 * 60_000,
  participants: ["Priya", "Daniel", "Me"],
  frame_count: 6,
  recovered: false,
  unreadable: false,
  processing: null,
  group_id: null,
  ...over,
});

function stateFor(variant: HarnessVariant, keepTimer: boolean): HudState {
  const dismiss = (ms: number | null) => (keepTimer ? ms : null);
  switch (variant) {
    case "detected":
      return stateFromShow({ variant: "detected", call: call(), auto_dismiss_ms: dismiss(20_000) }, { diskFull: false });
    case "detected-untitled":
      return stateFromShow(
        { variant: "detected", call: call({ title: null, participant_count: null }), auto_dismiss_ms: dismiss(20_000) },
        { diskFull: false },
      );
    case "detected-launch":
      return stateFromShow(
        { variant: "detected", call: call({ in_progress_at_launch: true, participant_count: 7 }), auto_dismiss_ms: dismiss(20_000) },
        { diskFull: false },
      );
    case "blocked":
      return stateFromShow({ variant: "blocked", call: call(), auto_dismiss_ms: null }, { diskFull: false });
    case "recording":
      return stateFromShow({ variant: "recording", call: call(), auto_dismiss_ms: dismiss(4_000) }, { diskFull: false });
    case "recording-manual":
      return stateFromShow({ variant: "recording", auto_dismiss_ms: dismiss(4_000) }, { diskFull: false });
    case "grace":
      return graceState(new Date(now + 8_000).toISOString(), meeting({ ended_at: null }));
    case "problem":
      return stateFromShow({ variant: "problem", problem: problemCatalog.screen_revoked, auto_dismiss_ms: null }, { diskFull: false });
    case "problem-mic":
      return stateFromShow({ variant: "problem", problem: problemCatalog.mic_revoked, auto_dismiss_ms: null }, { diskFull: false });
    case "problem-audio":
      return stateFromShow({ variant: "problem", problem: problemCatalog.audio_tap, auto_dismiss_ms: null }, { diskFull: false });
    case "problem-disk":
      return stateFromShow({ variant: "problem", problem: problemCatalog.disk_low, auto_dismiss_ms: null }, { diskFull: false });
    case "problem-model":
      return stateFromShow({ variant: "problem", problem: problemCatalog.model_missing, auto_dismiss_ms: null }, { diskFull: false });
    case "problem-frames":
      return stateFromShow({ variant: "problem", problem: problemCatalog.frames_sidecar, auto_dismiss_ms: null }, { diskFull: false });
    case "problem-resolved":
      return {
        ...stateFromShow({ variant: "problem", problem: problemCatalog.screen_revoked, auto_dismiss_ms: null }, { diskFull: false }),
        resolved: true,
        autoDismissMs: dismiss(3_000),
        nonce: nextNonce(),
      };
    case "saved":
      return stateFromShow({ variant: "saved", meeting: meeting(), auto_dismiss_ms: dismiss(8_000) }, { diskFull: false });
    case "saved-partial":
      return stateFromShow(
        { variant: "saved", meeting: meeting({ duration_ms: 112 * 60_000, frame_count: 41 }), auto_dismiss_ms: dismiss(8_000) },
        { diskFull: true },
      );
    case "saved-long":
      return stateFromShow(
        {
          variant: "saved",
          meeting: meeting({
            title: null,
            duration_ms: 95 * 60_000,
            frame_count: 1,
            participants: ["Alexandra Richardson-Whitfield", "Bartholomew", "Constance", "Dmitri", "Me"],
          }),
          auto_dismiss_ms: dismiss(8_000),
        },
        { diskFull: false },
      );
    case "newCall":
      return stateFromShow(
        { variant: "newCall", call: call({ call_id: "call_preview_2", title: "Vendor review", participant_count: 4 }), auto_dismiss_ms: dismiss(20_000) },
        { diskFull: false },
      );
  }
}

function isVariant(v: string | null): v is HarnessVariant {
  return v !== null && (harnessVariants as readonly string[]).includes(v);
}

/** Null outside harness mode. Applies the `<html>` attributes the Rust side would normally set. */
export function readHarness(): Harness | null {
  if (typeof window === "undefined") return null;
  const q = new URLSearchParams(window.location.search);
  const variant = q.get("variant");
  if (!isVariant(variant)) return null;

  const html = document.documentElement;
  const theme = q.get("theme");
  const resolvedTheme = theme === "light" || theme === "dark" ? theme : null;
  if (resolvedTheme) html.dataset["theme"] = resolvedTheme;
  if (q.get("rt") === "1") html.dataset["reduceTransparency"] = "true";
  if (q.get("rm") === "1") html.dataset["reduceMotion"] = "true";
  html.dataset["harness"] = "true";
  // Screenshots are taken off-Mac: let Inter stand in where no system font matches SF Pro.
  html.style.setProperty("--font-ui", '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif');

  return {
    variant,
    state: stateFor(variant, q.get("dismiss") === "1"),
    liveStartedAt: variant === "newCall" ? iso(23 * 60_000 + 41_000) : null,
    hover: q.get("hover") === "1",
    backdrop: q.get("backdrop") !== "0",
    theme: resolvedTheme,
  };
}
