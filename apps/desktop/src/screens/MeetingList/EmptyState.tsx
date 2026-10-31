import type { ReactNode } from "react";
import styles from "./EmptyState.module.css";

export interface EmptyStateProps {
  text: string;
  /** Link-style button below the text ("Search in All Meetings"). */
  action?: { label: string; onClick: () => void };
  children?: ReactNode;
}

/** Centred 13 px `--label-secondary` message (UI-SPEC §2.4, §2.11). */
export function EmptyState({ text, action, children }: EmptyStateProps) {
  return (
    <div className={styles.empty}>
      <p className={styles.text}>{text}</p>
      {action ? (
        <button type="button" className={styles.link} onClick={action.onClick}>
          {action.label}
        </button>
      ) : null}
      {children}
    </div>
  );
}
