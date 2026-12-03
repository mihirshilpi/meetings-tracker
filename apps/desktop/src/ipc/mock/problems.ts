import type { Problem, ProblemCode } from "../types";

/** Problem copy from UI-SPEC §2.12. The real backend sends these; the mock reuses them. */
export const problemCatalog: Record<ProblemCode, Problem> = {
  screen_revoked: {
    code: "screen_revoked",
    title: "Screen Recording was turned off",
    body: "Recording your microphone only.",
    action: { label: "Open System Settings", command: "open_privacy_pane:screen" },
    affects: ["system_audio", "snapshots"],
  },
  mic_revoked: {
    code: "mic_revoked",
    title: "Microphone access is off",
    body: "Your voice won't be transcribed.",
    action: { label: "Open System Settings", command: "open_privacy_pane:microphone" },
    affects: ["mic"],
  },
  audio_tap: {
    code: "audio_tap",
    title: "Can't capture Teams audio",
    body: "Try leaving and rejoining the call. Your microphone is still recording.",
    action: { label: "Open Log", command: "open_logs" },
    affects: ["system_audio"],
  },
  frames_sidecar: {
    code: "frames_sidecar",
    title: "Snapshots paused",
    body: "Snapshots unavailable for the rest of this meeting.",
    action: null,
    affects: ["snapshots"],
  },
  disk_low: {
    code: "disk_low",
    title: "Less than 2 GB free",
    body: "Snapshots are paused; the transcript continues.",
    action: { label: "Open Storage Settings", command: "open_settings:storage" },
    affects: ["snapshots"],
  },
  disk_full: {
    code: "disk_full",
    title: "Saved what fit",
    body: "Less than 200 MB free. Recording stopped.",
    action: { label: "Open", command: "show_main_window" },
    affects: ["system_audio", "mic", "snapshots"],
  },
  model_missing: {
    code: "model_missing",
    title: "Transcription is off",
    body: "No speech model is installed. Snapshots are still recorded.",
    action: { label: "Open Transcription Settings", command: "open_settings:transcription" },
    affects: ["system_audio", "mic"],
  },
  diarization_failed: {
    code: "diarization_failed",
    title: "Couldn't separate speakers this time",
    body: "Names from Teams were kept.",
    action: { label: "Try Again", command: "rerun_diarization" },
    affects: ["names"],
  },
  ax_adapter: {
    code: "ax_adapter",
    title: "Speaker names from Teams aren't available right now",
    body: "Speakers are labelled Speaker 1, 2, … and you can name them later. What Teams exposed was saved for a fix.",
    action: { label: "Report", command: "report_issue:ax_adapter" },
    affects: ["names"],
  },
};
