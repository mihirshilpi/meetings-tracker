import { Button } from "../../components/primitives";
import type { DetectedCall } from "../../ipc";
import { appName, callWord } from "../../lib/format";
import { ListRowShell } from "./ListRowShell";
import styles from "./ListRow.module.css";

export interface DetectedMeetingRowProps {
  call: DetectedCall;
  /** Screen Recording on: offer "Record". Off: "Can't record · Screen Recording is off" + "Open System Settings". */
  canRecord: boolean;
  windowKey: boolean;
  onRecord: () => void;
  onOpenSettings: () => void;
}

export const detectedRowId = "mt-row-detected";

/** UI-SPEC §3 phase 2 / 2‴: grey row above Today. No timer; never selectable. */
export function DetectedMeetingRow({ call, canRecord, windowKey, onRecord, onOpenSettings }: DetectedMeetingRowProps) {
  const name = call.title?.trim() ? `“${call.title}”` : appName(call.app);
  const people = call.participant_count !== null ? ` · ${call.participant_count} people` : "";
  const heading = call.in_progress_at_launch ? `${callWord(call.app)} in progress` : `${callWord(call.app)} detected`;
  const stop = (e: { stopPropagation(): void }) => e.stopPropagation();
  return (
    <ListRowShell id={detectedRowId} selected={false} windowKey={windowKey} label={canRecord ? `${heading}, ${name}${people}` : `Can't record this call, Screen Recording is off`}>
      <div className={[styles.line, styles.lineCenter].join(" ")}>
        <span className={styles.title}>
          <span className={[styles.dot, styles.dotGrey].join(" ")} aria-hidden />
          <span className={[styles.titleText, "mt-truncate"].join(" ")}>{heading}</span>
        </span>
        {canRecord ? (
          <Button
            kind="standard"
            className={styles.trailingButton}
            onPointerDown={stop}
            onClick={(e) => {
              stop(e);
              onRecord();
            }}
          >
            Record
          </Button>
        ) : (
          <Button
            kind="standard"
            className={styles.trailingButton}
            onPointerDown={stop}
            onClick={(e) => {
              stop(e);
              onOpenSettings();
            }}
          >
            Open System Settings
          </Button>
        )}
      </div>
      <span className={[styles.meta, "mt-truncate"].join(" ")}>{canRecord ? `${name}${people}` : "Can't record · Screen Recording is off"}</span>
      {!canRecord ? <span className={[styles.tertiary, "mt-truncate"].join(" ")}>{`${name}${people}`}</span> : null}
    </ListRowShell>
  );
}
