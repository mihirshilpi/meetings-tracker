import { Icon } from "../../icons";
import styles from "./ProgressBar.module.css";

export interface ProgressBarProps {
  kind: "determinate" | "indeterminate";
  /** 0..1 for determinate. */
  value?: number;
  /** "412 MB of 1.6 GB · 2 min left" */
  label?: string;
  onCancel?: () => void;
  /** 2 px bar for list rows and the detail column top (UI-SPEC §2.3, §2.11). */
  thin?: boolean;
  ariaLabel?: string;
  className?: string;
}

/** NSProgressIndicator (bar). Indeterminate: 1.2 s linear loop via CSS keyframes. */
export function ProgressBar({ kind, value = 0, label, onCancel, thin, ariaLabel, className }: ProgressBarProps) {
  const pct = Math.max(0, Math.min(1, value)) * 100;
  return (
    <div className={[styles.wrap, className ?? ""].join(" ")} style={thin ? { gap: 0, minWidth: 0 } : undefined}>
      <div
        className={[styles.track, thin ? styles.thin : "", "mt-keeps-motion"].join(" ")}
        role="progressbar"
        aria-label={ariaLabel ?? label}
        aria-valuemin={kind === "determinate" ? 0 : undefined}
        aria-valuemax={kind === "determinate" ? 100 : undefined}
        aria-valuenow={kind === "determinate" ? Math.round(pct) : undefined}
      >
        {kind === "determinate" ? <div className={styles.fill} style={{ width: `${pct}%` }} /> : <div className={styles.indeterminate} />}
      </div>
      {label || onCancel ? (
        <div className={styles.meta}>
          <span className={[styles.label, "mt-truncate", "mt-tabular"].join(" ")}>{label}</span>
          {onCancel ? (
            <button type="button" className={styles.cancel} onClick={onCancel} aria-label="Cancel" title="Cancel">
              <Icon name="xmark.circle.fill" size={16} />
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
