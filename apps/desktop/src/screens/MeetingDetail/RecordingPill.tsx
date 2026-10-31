import { useSyncExternalStore } from "react";
import { Button, Material } from "../../components/primitives";
import { Icon } from "../../icons";
import { formatTimer, secondsUntil } from "../../lib/format";
import { useElapsedMs } from "../../state";
import { Waveform } from "./Waveform";
import styles from "./RecordingPill.module.css";

export interface RecordingPillProps {
  startedAt: string | null;
  graceEndsAt: string | null;
  onStop: () => void;
  onKeepRecording: () => void;
}

function useCountdown(endsAt: string | null): number {
  return useSyncExternalStore(
    (notify) => {
      if (!endsAt) return () => undefined;
      const t = setInterval(notify, 250);
      return () => clearInterval(t);
    },
    () => (endsAt ? secondsUntil(endsAt) : 0),
    () => 0,
  );
}

/**
 * FaceTime-style recording pill (UI-SPEC §2.2): 32 px, `--material-hud`, static
 * 8 px red dot, "REC", tabular timer, waveform, "■ Stop". During the stop grace
 * the waveform gives way to "Call ended · stopping in 10 s" and "Keep Recording".
 */
export function RecordingPill({ startedAt, graceEndsAt, onStop, onKeepRecording }: RecordingPillProps) {
  const elapsed = useElapsedMs(startedAt);
  const remaining = useCountdown(graceEndsAt);
  return (
    <Material kind="pill" className={styles.pill} role="group" aria-label="Recording">
      <span className={styles.dot} aria-hidden />
      <span className={styles.rec}>REC</span>
      <span className={[styles.timer, "mt-tabular"].join(" ")} aria-label={`Recording for ${formatTimer(elapsed)}`}>
        {formatTimer(elapsed)}
      </span>
      {graceEndsAt ? (
        <>
          <span className={styles.grace}>Call ended · stopping in {remaining} s</span>
          <Button kind="plain" onDark className={styles.keep} onClick={onKeepRecording}>
            Keep Recording
          </Button>
        </>
      ) : (
        <Waveform />
      )}
      <Button kind="plain" onDark className={styles.stop} onClick={onStop} title="Stop Recording" aria-label="Stop Recording">
        <Icon name="stop.fill" size={12} />
        Stop
      </Button>
    </Material>
  );
}
