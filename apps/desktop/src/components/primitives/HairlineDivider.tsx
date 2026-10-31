import styles from "./HairlineDivider.module.css";

export interface HairlineDividerProps {
  vertical?: boolean;
  /** Start 16 px in, like a table-view separator. */
  inset?: boolean;
  className?: string;
}

/** 0.5 px separator (never 1 px). */
export function HairlineDivider({ vertical, inset, className }: HairlineDividerProps) {
  return <div role="separator" aria-orientation={vertical ? "vertical" : "horizontal"} className={[vertical ? styles.v : styles.h, inset ? styles.inset : "", className ?? ""].join(" ")} />;
}
