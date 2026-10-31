import { forwardRef, type InputHTMLAttributes } from "react";
import { Icon, type IconName } from "../../icons";
import styles from "./TextField.module.css";

export interface TextFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "onChange" | "value" | "size"> {
  value: string;
  onChange: (value: string) => void;
  /** Shows an ⊗ clear button when there is text. */
  onClear?: () => void;
  /** "search": 28 px, `--fill-tertiary`, magnifying glass (list column). "bordered": 22 px form field. */
  variant?: "search" | "bordered" | "plain";
  leadingIcon?: IconName;
  label?: string;
  className?: string;
}

/** NSSearchField / NSTextField. Always provide `label` when there is no visible label. */
export const TextField = forwardRef<HTMLInputElement, TextFieldProps>(function TextField(
  { value, onChange, onClear, variant = "search", leadingIcon, label, className, placeholder, type, ...rest },
  ref,
) {
  const icon: IconName | undefined = leadingIcon ?? (variant === "search" ? "magnifyingglass" : undefined);
  const showClear = onClear !== undefined;
  return (
    <div className={[styles.field, variant === "bordered" ? styles.bordered : "", className ?? ""].join(" ")}>
      {icon ? (
        <span className={styles.leading} aria-hidden>
          <Icon name={icon} size={variant === "bordered" ? 12 : 16} />
        </span>
      ) : null}
      <input
        ref={ref}
        type={type ?? (variant === "search" ? "search" : "text")}
        className={styles.input}
        value={value}
        placeholder={placeholder}
        aria-label={label ?? placeholder}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => onChange(e.target.value)}
        {...rest}
      />
      {showClear ? (
        <button
          type="button"
          className={[styles.clear, value ? "" : styles.hiddenClear].join(" ")}
          onClick={onClear}
          aria-label="Clear"
          title="Clear"
          tabIndex={value ? 0 : -1}
        >
          <Icon name="xmark.circle.fill" size={16} />
        </button>
      ) : null}
    </div>
  );
});
