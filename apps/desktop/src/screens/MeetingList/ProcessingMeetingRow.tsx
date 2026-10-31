import type { MouseEvent } from "react";
import type { MeetingSummary, ProcessingStage } from "../../ipc";
import { formatTime, participantsLine, titleOf } from "../../lib/format";
import { ListRowShell } from "./ListRowShell";
import styles from "./ListRow.module.css";
import { rowDomId } from "./model";

export interface ProcessingMeetingRowProps {
  meeting: MeetingSummary;
  stage: ProcessingStage;
  selected: boolean;
  windowKey: boolean;
  menuTarget?: boolean;
  onSelect: () => void;
  onContextMenu?: (e: MouseEvent<HTMLDivElement>) => void;
}

/**
 * UI-SPEC §2.3: after the call ends the row sits in "Today" as a normal row;
 * line 2 reads "Processing…" and a 2 px indeterminate accent bar runs along the bottom edge.
 */
export function ProcessingMeetingRow({ meeting, selected, windowKey, menuTarget, onSelect, onContextMenu }: ProcessingMeetingRowProps) {
  const title = titleOf(meeting);
  const people = participantsLine(meeting.participants);
  return (
    <ListRowShell id={rowDomId(meeting.id)} selected={selected} windowKey={windowKey} menuTarget={menuTarget} label={`${title}, processing`} onSelect={onSelect} onContextMenu={onContextMenu}>
      <div className={styles.line}>
        <span className={styles.title}>
          <span className={[styles.titleText, "mt-truncate"].join(" ")}>{title}</span>
        </span>
        <span className={styles.time}>{formatTime(meeting.started_at)}</span>
      </div>
      <span className={styles.meta}>Processing…</span>
      {people ? <span className={[styles.tertiary, "mt-truncate"].join(" ")}>{people}</span> : null}
      <div className={[styles.progress, "mt-keeps-motion"].join(" ")} role="progressbar" aria-label="Processing">
        <div className={styles.progressFill} />
      </div>
    </ListRowShell>
  );
}
