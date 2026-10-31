import { useEffect, useRef } from "react";
import { subscribeLevels, unsubscribeLevels } from "../../ipc";
import { useBackendEvent } from "../../state";
import styles from "./RecordingPill.module.css";

const BARS = 24;

/**
 * 120×20 waveform, 24 bars driven by the RMS envelope at 20 fps through
 * `transform: scaleY` with no transition (UI-SPEC §2.2, §5: data, not
 * decoration). Levels bypass the store: this component subscribes directly and
 * tells the backend to emit them only while mounted.
 */
export function Waveform() {
  const bars = useRef<(HTMLSpanElement | null)[]>([]);

  useEffect(() => {
    void subscribeLevels();
    return () => {
      void unsubscribeLevels();
    };
  }, []);

  useBackendEvent("recording://levels", (levels) => {
    for (let i = 0; i < BARS; i += 1) {
      const el = bars.current[i];
      if (!el) continue;
      const v = Math.max(0.08, Math.min(1, levels.bars[i] ?? 0));
      el.style.transform = `scaleY(${v.toFixed(3)})`;
    }
  });

  return (
    <span className={[styles.waveform, "mt-keeps-motion"].join(" ")} aria-hidden>
      {Array.from({ length: BARS }, (_, i) => (
        <span
          key={i}
          className={styles.bar}
          ref={(el) => {
            bars.current[i] = el;
          }}
        />
      ))}
    </span>
  );
}
