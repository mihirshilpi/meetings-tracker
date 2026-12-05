import type { ReactNode } from "react";
import { IconButton } from "../../components/primitives";
import { formatOffset } from "../../lib/format";
import { PLAYBACK_RATES, type MeetingAudio } from "./useMeetingAudio";
import styles from "./Transport.module.css";

export interface TransportProps {
  audio: MeetingAudio;
  /** What the time read-out shows: the audio position while playing, the playhead otherwise. */
  positionMs: number;
  /** Why there is nothing to play, when the audio was removed; `null` hides the note. */
  removedNote: string | null;
  pinned: boolean;
  onToggle: () => void;
  /** The scrubber. */
  children: ReactNode;
}

const rateLabel = (rate: number): string => `${rate}×`;

/**
 * The playback row around the scrubber: play / pause on the left, position and speed on the right. Without audio it
 * is the scrubber alone, with a short note when the audio was removed.
 */
export function Transport({ audio, positionMs, removedNote, pinned, onToggle, children }: TransportProps) {
  if (!audio.available) {
    return (
      <div className={styles.row}>
        <div className={styles.scrub}>{children}</div>
        {audio.failed ? <span className={styles.note}>Audio can't be played</span> : removedNote ? <span className={styles.note}>{removedNote}</span> : null}
      </div>
    );
  }
  const next = PLAYBACK_RATES[(PLAYBACK_RATES.indexOf(audio.rate as (typeof PLAYBACK_RATES)[number]) + 1) % PLAYBACK_RATES.length] ?? 1;
  return (
    <div className={[styles.row, styles.withAudio].join(" ")}>
      <IconButton icon={audio.playing ? "pause.fill" : "play.fill"} label={audio.playing ? "Pause (Space)" : "Play (Space)"} iconSize={12} onClick={onToggle} />
      <div className={styles.scrub}>{children}</div>
      <span className={[styles.time, "mt-tabular"].join(" ")} title={pinned ? "Audio is kept forever" : undefined}>
        {formatOffset(Math.min(positionMs, audio.durationMs))} / {formatOffset(audio.durationMs)}
      </span>
      <button type="button" className={[styles.rate, "mt-tabular"].join(" ")} onClick={() => audio.setRate(next)} aria-label={`Playback speed ${rateLabel(audio.rate)}. Change to ${rateLabel(next)}`} title="Playback speed">
        {rateLabel(audio.rate)}
      </button>
    </div>
  );
}
