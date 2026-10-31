/**
 * Non-component helpers for the Settings panes (kept apart from controls.tsx
 * so Fast Refresh can reload the components alone).
 */
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { formatBytes } from "../../lib/format";
import styles from "./controls.module.css";

export const progressClass = styles.progress;
export const keycapClass = styles.keycap;
export const listeningClass = styles.listening;
export const sliderClass = styles.slider;

/* ───────────── Async loader ───────────── */

/** Loads once on mount (and on `reload()`); `set` applies pushed updates (events). */
export function useAsync<T>(load: () => Promise<T>): { data: T | null; reload: () => void; set: (value: T) => void } {
  const [data, setData] = useState<T | null>(null);
  const [nonce, setNonce] = useState(0);
  const loadRef = useRef(load);
  useLayoutEffect(() => {
    loadRef.current = load;
  });
  useEffect(() => {
    let alive = true;
    loadRef
      .current()
      .then((value) => {
        if (alive) setData(value);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [nonce]);
  const reload = useCallback(() => setNonce((n) => n + 1), []);
  return { data, reload, set: setData };
}

/** "2 min left" / "under a minute left"; empty when unknown. */
export function etaText(etaS: number | null): string {
  if (etaS === null) return "";
  if (etaS < 60) return " · under a minute left";
  return ` · ${Math.round(etaS / 60)} min left`;
}

/** "412 MB of 1.6 GB · 2 min left" */
export function progressLabel(bytes: number, total: number, etaS: number | null): string {
  return `${formatBytes(bytes)} of ${formatBytes(total)}${etaText(etaS)}`;
}
