import styles from "./Radio.module.css";

export interface RadioProps {
  checked: boolean;
  onSelect: () => void;
  /** Accessible name (the visible label usually sits in the surrounding row). */
  label: string;
  disabled?: boolean;
  /** Roving tabindex inside a `role="radiogroup"`. */
  tabIndex?: number;
  id?: string;
  className?: string;
}

/** NSButton (radio): 14 px circle, accent with a white dot when selected. Use inside a `role="radiogroup"`. */
export function Radio({ checked, onSelect, label, disabled, tabIndex, id, className }: RadioProps) {
  return (
    <button
      id={id}
      type="button"
      role="radio"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      tabIndex={tabIndex}
      className={[styles.radio, checked ? styles.on : "", className ?? ""].join(" ")}
      onClick={() => {
        if (!checked) onSelect();
      }}
    />
  );
}
