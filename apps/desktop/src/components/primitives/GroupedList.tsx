import type { HTMLAttributes, ReactNode } from "react";
import styles from "./GroupedList.module.css";

export interface GroupedListProps extends Omit<HTMLAttributes<HTMLElement>, "children"> {
  /** 11 px secondary caption, sentence case, 6 px above the group. */
  caption?: string;
  /** 11 px secondary note under the group. */
  footnote?: ReactNode;
  /** Orange ring (Storage pane when disk is low). */
  highlighted?: boolean;
  children: ReactNode;
}

/**
 * System Settings inset group (GroupedForm in UI-SPEC §8): `--bg-group-cell`,
 * `--r-group`, hairline, rows separated by hairlines. Children are <Row>s.
 */
export function GroupedList({ caption, footnote, highlighted, className, children, ...rest }: GroupedListProps) {
  return (
    <section className={[styles.section, className ?? ""].join(" ")} {...rest}>
      {caption ? <h3 className={styles.caption}>{caption}</h3> : null}
      <div className={[styles.group, highlighted ? styles.highlight : ""].join(" ")} role="group" aria-label={caption}>
        {children}
      </div>
      {footnote ? <p className={styles.footnote}>{footnote}</p> : null}
    </section>
  );
}
