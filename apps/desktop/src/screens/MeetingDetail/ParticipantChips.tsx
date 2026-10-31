import { Avatar } from "../../components/primitives";
import type { Speaker } from "../../ipc";
import { speakerLabel } from "../../lib/format";
import styles from "./DetailToolbar.module.css";

export interface ParticipantChipsProps {
  speakers: Speaker[];
  onPick: (speaker: Speaker, anchorEl: HTMLElement) => void;
  /** Collapse beyond this many chips into "+N". */
  max?: number;
}

/** 20 px avatar + 11 px name; click opens the SpeakerRename popover (UI-SPEC §2.1). "Me" last. */
export function ParticipantChips({ speakers, onPick, max = 5 }: ParticipantChipsProps) {
  const ordered = [...speakers.filter((s) => s.key !== "mic"), ...speakers.filter((s) => s.key === "mic")];
  const shown = ordered.length > max ? ordered.slice(0, max - 1) : ordered;
  const rest = ordered.length - shown.length;
  return (
    <div className={styles.chips} role="list" aria-label="Participants">
      {shown.map((s) => {
        const label = speakerLabel(s.name, s.colour_index);
        return (
          <button
            key={s.key}
            type="button"
            role="listitem"
            className={styles.chip}
            data-speaker-key={s.key}
            onClick={(e) => onPick(s, e.currentTarget)}
            title={s.key === "mic" ? "Me" : `Rename ${label}`}
            aria-label={s.key === "mic" ? "Me" : `Rename ${label}`}
            disabled={s.key === "mic"}
          >
            <Avatar name={s.name} colourIndex={s.colour_index} size={20} />
            <span className={[styles.chipName, s.name ? "" : styles.chipUnnamed].join(" ")}>{label}</span>
          </button>
        );
      })}
      {rest > 0 ? (
        <span className={styles.chipMore} role="listitem">
          +{rest}
        </span>
      ) : null}
    </div>
  );
}
