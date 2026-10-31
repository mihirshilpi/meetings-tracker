import styles from "./Spinner.module.css";

export interface SpinnerProps {
  size?: 16 | 20 | 32;
  label?: string;
  className?: string;
}

/**
 * NSProgressIndicator (spinning): eight petals, stepped rotation. UI-SPEC
 * §2.11 forbids centred spinners for loading; use inline only (e.g. "Test"
 * button working). Kept moving under reduced motion because it is data.
 */
export function Spinner({ size = 16, label = "Working", className }: SpinnerProps) {
  const petals = Array.from({ length: 8 }, (_, i) => i);
  return (
    <svg className={[styles.spinner, "mt-keeps-motion", className ?? ""].join(" ")} width={size} height={size} viewBox="0 0 16 16" role="img" aria-label={label}>
      <g className={styles.petal}>
        {petals.map((i) => (
          <rect key={i} x="7.25" y="1.5" width="1.5" height="4" rx="0.75" fill="currentColor" opacity={(i + 1) / 8} transform={`rotate(${i * 45} 8 8)`} />
        ))}
      </g>
    </svg>
  );
}
