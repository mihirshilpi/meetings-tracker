import { Button } from "../../components/primitives";
import type { MeetingDetail } from "../../ipc";
import { formatTimer, participantsLine, secondsUntil } from "../../lib/format";
import { useElapsedMs } from "../../state";
import { ListRowShell } from "./ListRowShell";
import styles from "./ListRow.module.css";
import { rowDomId } from "./model";

export interface LiveMeetingRowProps {
  meetingId: string;
  startedAt: string;
  app: "teams" | "manual";
  /** Stop grace running: line 2 counts down and "Keep Recording" sits at the right. */
  graceEndsAt: string | null;
  /** "Mic only" / "No microphone" / "Snapshots paused" / "Starting transcription…" (orange, after the timer). */
  subLabel: string | null;
  detail: MeetingDetail | null;
  selected: boolean;
  windowKey: boolean;
  onSelect: () => void;
  onKeepRecording: () => void;
}

/**
 * UI-SPEC §2.2: static 8 px red dot, "Recording", timer derived from `started_at`,
 * line 2 "Microsoft Teams" (or the inferred title), line 3 participants.
 */
export function LiveMeetingRow({ meetingId, startedAt, app, graceEndsAt, subLabel, detail, selected, windowKey, onSelect, onKeepRecording }: LiveMeetingRowProps) {
  const elapsed = useElapsedMs(startedAt); // also re-renders once a second for the grace countdown
  const graceSeconds = graceEndsAt ? secondsUntil(graceEndsAt) : null;
  const title = detail?.title?.trim() ? detail.title : app === "teams" ? "Microsoft Teams" : null;
  const people = participantsLine(detail?.participants ?? ["Me"]);
  const timer = formatTimer(elapsed);
  const label = [`Recording, ${timer}`, subLabel, graceSeconds !== null ? `call ended, stopping in ${graceSeconds} seconds` : null].filter(Boolean).join(", ");
  return (
    <ListRowShell id={rowDomId(meetingId)} selected={selected} windowKey={windowKey} label={label} onSelect={onSelect}>
      <div className={[styles.line, styles.lineCenter].join(" ")}>
        <span className={styles.title}>
          <span className={styles.dot} aria-hidden />
          <span className={[styles.titleText, "mt-truncate"].join(" ")}>Recording</span>
        </span>
        <span className={styles.timer}>{timer}</span>
        {subLabel ? <span className={styles.warn}>{subLabel}</span> : null}
      </div>
      {graceSeconds !== null ? (
        <div className={[styles.line, styles.lineCenter].join(" ")}>
          <span className={[styles.meta, "mt-truncate", "mt-tabular"].join(" ")}>{`Call ended · stopping in ${graceSeconds} s`}</span>
          <Button
            kind="plain"
            className={styles.trailingButton}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              onKeepRecording();
            }}
          >
            Keep Recording
          </Button>
        </div>
      ) : title ? (
        <span className={[styles.meta, "mt-truncate"].join(" ")}>{title}</span>
      ) : null}
      <span className={[graceSeconds !== null || title ? styles.tertiary : styles.meta, "mt-truncate"].join(" ")}>{people}</span>
    </ListRowShell>
  );
}
