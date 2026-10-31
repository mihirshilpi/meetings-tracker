import styles from "./Slider.module.css";

export interface SliderProps {
  value: number;
  min: number;
  max: number;
  step: number;
  minLabel?: string;
  maxLabel?: string;
  label?: string;
  onChange: (value: number) => void;
  disabled?: boolean;
  className?: string;
}

/** NSSlider with tick marks at each step; captions at either end ("Fewer" / "More"). */
export function Slider({ value, min, max, step, minLabel, maxLabel, label, onChange, disabled, className }: SliderProps) {
  const pct = ((value - min) / (max - min)) * 100;
  const ticks: number[] = [];
  for (let v = min; v <= max; v += step) ticks.push(((v - min) / (max - min)) * 100);
  return (
    <span className={[styles.wrap, className ?? ""].join(" ")}>
      {minLabel ? <span className={styles.caption}>{minLabel}</span> : null}
      <span className={styles.track}>
        <span className={styles.rail} aria-hidden />
        <span className={styles.fill} style={{ width: `${pct}%` }} aria-hidden />
        <span className={styles.ticks} aria-hidden>
          {ticks.map((t) => (
            <span key={t} className={styles.tick} style={{ left: `${t}%` }} />
          ))}
        </span>
        <input
          type="range"
          className={styles.input}
          aria-label={label}
          min={min}
          max={max}
          step={step}
          value={value}
          disabled={disabled}
          onChange={(e) => onChange(Number(e.target.value))}
        />
        <span className={styles.knob} style={{ left: `${pct}%` }} aria-hidden />
      </span>
      {maxLabel ? <span className={styles.caption}>{maxLabel}</span> : null}
    </span>
  );
}
