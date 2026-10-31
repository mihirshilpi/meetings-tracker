import { Icon } from "../../icons";
import styles from "./Badge.module.css";

export interface BadgeProps {
  /** Plain chip ("Recovered"), or a status label with a glyph. */
  kind?: "chip" | "granted" | "off" | "warning";
  children?: React.ReactNode;
  className?: string;
}

/**
 * Chip (UI-SPEC §2.12 "Recovered": `--fill-secondary`, `--r-control`, 11 px)
 * and the "Granted ✓" / "Off" status labels from the Permissions pane.
 */
export function Badge({ kind = "chip", children, className }: BadgeProps) {
  if (kind === "chip") return <span className={[styles.badge, className ?? ""].join(" ")}>{children}</span>;
  const text = children ?? (kind === "granted" ? "Granted" : kind === "off" ? "Off" : "");
  return (
    <span className={[styles.badge, styles.status, styles[kind], className ?? ""].join(" ")}>
      {text}
      {kind === "granted" ? (
        <span className={styles.icon}>
          <Icon name="checkmark.circle.fill" size={12} />
        </span>
      ) : null}
      {kind === "warning" ? (
        <span className={styles.icon}>
          <Icon name="exclamationmark.triangle.fill" size={12} />
        </span>
      ) : null}
    </span>
  );
}
