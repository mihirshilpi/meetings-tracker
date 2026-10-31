import { Icon } from "../../icons";
import styles from "./PopUpButton.module.css";

export interface PopUpOption<T extends string | number> {
  value: T;
  label: string;
}

export interface PopUpButtonProps<T extends string | number> {
  value: T;
  options: readonly PopUpOption<T>[];
  onChange: (value: T) => void;
  label?: string;
  disabled?: boolean;
  className?: string;
}

/**
 * NSPopUpButton. Uses a native <select> for the menu (WKWebView draws a real
 * NSMenu) and paints the Sonoma chrome: white body, accent chevron tile.
 */
export function PopUpButton<T extends string | number>({ value, options, onChange, label, disabled, className }: PopUpButtonProps<T>) {
  return (
    <span className={[styles.wrap, className ?? ""].join(" ")}>
      <select
        className={styles.select}
        aria-label={label}
        disabled={disabled}
        value={String(value)}
        onChange={(e) => {
          const found = options.find((o) => String(o.value) === e.target.value);
          if (found) onChange(found.value);
        }}
      >
        {options.map((o) => (
          <option key={String(o.value)} value={String(o.value)}>
            {o.label}
          </option>
        ))}
      </select>
      <span className={styles.chevron} aria-hidden>
        <Icon name="chevron.up.chevron.down" size={12} />
      </span>
    </span>
  );
}
