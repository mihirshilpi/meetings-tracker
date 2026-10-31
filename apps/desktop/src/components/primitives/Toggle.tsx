import { motion } from "framer-motion";
import { spring, useMotionTransition } from "../../motion";
import styles from "./Toggle.module.css";

export interface ToggleProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  /** Accessible name; the row label usually supplies it via aria-labelledby. */
  label?: string;
  labelledBy?: string;
  className?: string;
}

/** NSSwitch (small): 26×15, `role="switch"`, knob slides with `spring.ui`. */
export function Toggle({ checked, onChange, disabled, label, labelledBy, className }: ToggleProps) {
  const transition = useMotionTransition(spring.ui);
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-labelledby={labelledBy}
      disabled={disabled}
      className={[styles.toggle, checked ? styles.on : "", className ?? ""].join(" ")}
      onClick={() => onChange(!checked)}
    >
      <motion.span className={styles.knob} animate={{ x: checked ? 11 : 0 }} transition={transition} initial={false} />
    </button>
  );
}
