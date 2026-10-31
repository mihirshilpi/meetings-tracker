import { useEffect, useLayoutEffect, useRef } from "react";

/**
 * Auto-dismiss timer that pauses while `paused` (the pointer is over the panel)
 * and keeps the remaining time, as macOS notifications do. `nonce` restarts the
 * countdown from `ms` even when `ms` is unchanged (a repeated show resets it).
 * `ms === null` never fires.
 */
export function useAutoDismiss(ms: number | null, nonce: number, paused: boolean, onExpire: () => void): void {
  const expireRef = useRef(onExpire);
  useLayoutEffect(() => {
    expireRef.current = onExpire;
  });

  const remainingRef = useRef<number | null>(null);
  const startedRef = useRef<number>(0);

  // A new show (nonce) or a new duration restarts the countdown.
  useEffect(() => {
    remainingRef.current = ms;
  }, [ms, nonce]);

  useEffect(() => {
    if (ms === null || paused) return;
    const remaining = remainingRef.current ?? ms;
    startedRef.current = Date.now();
    const timer = setTimeout(() => {
      remainingRef.current = null;
      expireRef.current();
    }, Math.max(0, remaining));
    return () => {
      clearTimeout(timer);
      if (remainingRef.current !== null) {
        remainingRef.current = Math.max(0, remaining - (Date.now() - startedRef.current));
      }
    };
  }, [ms, nonce, paused]);
}
