import { motion } from "framer-motion";
import { useId } from "react";
import { spring, useMotionTransition, useReducedMotion } from "../../motion";
import styles from "./SegmentedControl.module.css";

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
}

export interface SegmentedControlProps<T extends string> {
  value: T;
  options: readonly SegmentedOption<T>[];
  onChange: (value: T) => void;
  label?: string;
  size?: "regular" | "small";
  className?: string;
}

/**
 * NSSegmentedControl (Sonoma "switch" style): a knob slides under the selected
 * segment with `spring.ui`. `role="radiogroup"`; arrows move the selection.
 */
export function SegmentedControl<T extends string>({ value, options, onChange, label, size = "regular", className }: SegmentedControlProps<T>) {
  const id = useId();
  const reduced = useReducedMotion();
  const transition = useMotionTransition(spring.ui);
  const index = Math.max(0, options.findIndex((o) => o.value === value));
  const onKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const delta = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (!delta) return;
    e.preventDefault();
    const next = options[(index + delta + options.length) % options.length];
    if (next) onChange(next.value);
  };
  return (
    <div role="radiogroup" aria-label={label} className={[styles.group, size === "small" ? styles.small : "", className ?? ""].join(" ")} onKeyDown={onKey}>
      {options.map((o, i) => {
        const selected = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={selected}
            id={`${id}-${i}`}
            tabIndex={selected ? 0 : -1}
            className={[styles.segment, selected ? styles.selected : ""].join(" ")}
            onClick={() => onChange(o.value)}
          >
            {selected ? (
              <motion.span
                className={styles.knob}
                layoutId={reduced ? undefined : `${id}-knob`}
                transition={transition}
                initial={false}
                aria-hidden
              />
            ) : null}
            <span style={{ position: "relative", zIndex: 1 }}>{o.label}</span>
          </button>
        );
      })}
    </div>
  );
}
