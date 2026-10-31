import { useId, type HTMLAttributes, type ReactNode } from "react";
import styles from "./Row.module.css";

export interface RowProps extends Omit<HTMLAttributes<HTMLDivElement>, "children"> {
  label: ReactNode;
  /** Second line, 11 px secondary; row grows to 44 px. */
  description?: ReactNode;
  /** One-line description that truncates with an ellipsis (paths); a string description doubles as its tooltip. */
  truncateDescription?: boolean;
  /** Right-aligned control (Toggle, PopUpButton, Button…). */
  control?: ReactNode;
  /** Icon tile or glyph at the left. */
  leading?: ReactNode;
  /** Whole row is clickable (Settings sidebar rows use their own component; this is for list-style groups). */
  onClick?: () => void;
  /** Vertical layout: label line then full-width content (storage bar, code block). */
  stacked?: boolean;
  /** Extra content below the label row when stacked. */
  children?: ReactNode;
}

/** FormRow (UI-SPEC §8): 36 px, 44 px with description, 16 px horizontal padding, hairline between rows. */
export function Row({ label, description, truncateDescription, control, leading, onClick, stacked, className, children, ...rest }: RowProps) {
  const id = useId();
  const classes = [styles.row, description ? styles.withDescription : "", onClick ? styles.interactive : "", stacked ? styles.stacked : "", className ?? ""].join(" ");
  const body = (
    <>
      {leading ? <span className={styles.leading}>{leading}</span> : null}
      <div className={styles.text}>
        <span id={id} className={styles.label}>{label}</span>
        {description ? (
          <span className={[styles.description, truncateDescription ? styles.truncate : ""].join(" ")} title={truncateDescription && typeof description === "string" ? description : undefined}>
            {description}
          </span>
        ) : null}
      </div>
      {control ? <div className={styles.control} aria-labelledby={id}>{control}</div> : null}
    </>
  );
  if (stacked) {
    return (
      <div className={classes} {...rest}>
        <div style={{ display: "flex", alignItems: "center", gap: "var(--s-3)" }}>{body}</div>
        {children}
      </div>
    );
  }
  return (
    <div className={classes} onClick={onClick} {...rest}>
      {body}
    </div>
  );
}
