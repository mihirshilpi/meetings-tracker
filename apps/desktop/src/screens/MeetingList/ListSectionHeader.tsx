import styles from "./ListSectionHeader.module.css";

export interface ListSectionHeaderProps {
  label: string;
  /** DOM id so the enclosing `role="group"` can point at it with `aria-labelledby`. */
  id?: string;
}

/** Sticky 24 px section header: 11 px semibold `--label-secondary`, sentence case (UI-SPEC §2.1). */
export function ListSectionHeader({ label, id }: ListSectionHeaderProps) {
  return (
    <div id={id} className={styles.header} role="presentation">
      {label}
    </div>
  );
}
