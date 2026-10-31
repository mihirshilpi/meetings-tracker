import { useId } from "react";
import { Icon } from "../../icons";
import styles from "./Checkbox.module.css";

export interface CheckboxProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
  className?: string;
}

/** NSButton checkbox: 14 px box, accent when on, label 13 px. */
export function Checkbox({ checked, onChange, label, disabled, className }: CheckboxProps) {
  const id = useId();
  return (
    <label htmlFor={id} className={[styles.label, className ?? ""].join(" ")}>
      <input id={id} type="checkbox" className={styles.input} checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span className={[styles.box, checked ? styles.checked : ""].join(" ")} aria-hidden>
        {checked ? <Icon name="checkmark" size={12} /> : null}
      </span>
      {label}
    </label>
  );
}
