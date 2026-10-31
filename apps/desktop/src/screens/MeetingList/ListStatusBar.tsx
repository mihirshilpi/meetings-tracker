import { statusLine } from "../../lib/format";
import styles from "./ListStatusBar.module.css";

export interface ListStatusBarProps {
  count: number;
  bytes: number;
}

/** 24 px: "142 meetings · 31.2 GB", 11 px secondary, centred. First launch reads "0 meetings" (UI-SPEC §2.11). */
export function ListStatusBar({ count, bytes }: ListStatusBarProps) {
  return (
    <div className={styles.bar} role="status" aria-live="off">
      <span className="mt-tabular">{count === 0 ? "0 meetings" : statusLine(count, bytes)}</span>
    </div>
  );
}
