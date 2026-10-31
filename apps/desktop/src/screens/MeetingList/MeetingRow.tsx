import type { MouseEvent } from "react";
import { Badge } from "../../components/primitives";
import { Icon } from "../../icons";
import type { MeetingSummary } from "../../ipc";
import { formatDuration, formatTime, participantsLine, snapshotsLine, titleOf } from "../../lib/format";
import { ListRowShell } from "./ListRowShell";
import styles from "./ListRow.module.css";
import { rowDomId } from "./model";

export interface MeetingRowProps {
  meeting: MeetingSummary;
  selected: boolean;
  windowKey: boolean;
  menuTarget?: boolean;
  onSelect: () => void;
  onContextMenu: (e: MouseEvent<HTMLDivElement>) => void;
}

/**
 * Meeting row (UI-SPEC §2.1): title + start time, "48 min · Priya, Daniel, Me",
 * "6 snapshots" (omitted at zero). "Recovered" chip and the ⚠ for unreadable folders (§2.12).
 */
export function MeetingRow({ meeting, selected, windowKey, menuTarget, onSelect, onContextMenu }: MeetingRowProps) {
  const title = titleOf(meeting);
  const snapshots = snapshotsLine(meeting.frame_count);
  const people = participantsLine(meeting.participants);
  const meta = people ? `${formatDuration(meeting.duration_ms)} · ${people}` : formatDuration(meeting.duration_ms);
  return (
    <ListRowShell id={rowDomId(meeting.id)} selected={selected} windowKey={windowKey} menuTarget={menuTarget} label={title} onSelect={onSelect} onContextMenu={onContextMenu}>
      <div className={styles.line}>
        <span className={styles.title}>
          <span className={[styles.titleText, "mt-truncate"].join(" ")}>{title}</span>
          {meeting.unreadable ? (
            <span className={styles.unreadable} title="This meeting's files can't be read">
              <Icon name="exclamationmark.triangle.fill" size={16} label="Files can't be read" />
            </span>
          ) : null}
          {meeting.recovered ? <Badge className={styles.chip}>Recovered</Badge> : null}
        </span>
        <span className={styles.time}>{formatTime(meeting.started_at)}</span>
      </div>
      <span className={[styles.meta, "mt-truncate"].join(" ")}>{meta}</span>
      {snapshots ? <span className={[styles.tertiary, "mt-truncate"].join(" ")}>{snapshots}</span> : null}
    </ListRowShell>
  );
}
