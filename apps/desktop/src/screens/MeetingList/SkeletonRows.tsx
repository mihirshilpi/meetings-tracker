import { ListSectionHeader } from "./ListSectionHeader";
import styles from "./SkeletonRows.module.css";

export interface SkeletonRowsProps {
  count?: number;
}

/**
 * UI-SPEC §2.11 app launch: structurally complete list, 8 skeleton rows at the
 * exact row geometry (16 / 14 / 14 px line boxes, 2 px gaps), no shimmer.
 * Real rows replace these in one paint.
 */
export function SkeletonRows({ count = 8 }: SkeletonRowsProps) {
  return (
    <div aria-hidden>
      <ListSectionHeader label="Today" />
      {Array.from({ length: count }, (_, i) => (
        <div key={i} className={styles.row}>
          <div className={[styles.line, styles.lineTitle].join(" ")}>
            <span className={styles.block} style={{ width: `${56 + ((i * 17) % 30)}%`, height: 11 }} />
            <span className={styles.block} style={{ width: 34, height: 9 }} />
          </div>
          <div className={[styles.line, styles.lineCaption].join(" ")}>
            <span className={styles.block} style={{ width: `${44 + ((i * 11) % 24)}%`, height: 9 }} />
          </div>
          <div className={[styles.line, styles.lineCaption].join(" ")}>
            <span className={styles.block} style={{ width: 64, height: 9 }} />
          </div>
        </div>
      ))}
    </div>
  );
}
