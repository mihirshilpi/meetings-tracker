import { useEffect, useMemo, type ReactNode } from "react";
import { watchMediaAppearance } from "../lib/appearance";
import { StoreContext } from "./context";
import { createAppStore, type AppStore } from "./store";

export interface StoreProviderProps {
  /** Inject a pre-built store (tests, the hud window). Defaults to a fresh app store. */
  store?: AppStore;
  /** Run `bootstrap()` on mount (default true). The hud window passes false. */
  bootstrap?: boolean;
  children: ReactNode;
}

export function StoreProvider({ store, bootstrap = true, children }: StoreProviderProps) {
  const value = useMemo(() => store ?? createAppStore(), [store]);
  useEffect(() => {
    if (!bootstrap) return;
    let dispose: (() => void) | null = null;
    let cancelled = false;
    void value.actions.bootstrap().then((u) => {
      if (cancelled) u();
      else dispose = u;
    });
    const onFocus = () => value.actions.setWindowKey(true);
    const onBlur = () => value.actions.setWindowKey(false);
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);
    value.actions.setWindowKey(document.hasFocus());
    // The webview's own media queries count too (the backend's system://appearance may lag or be absent).
    const stopMedia = watchMediaAppearance(value.actions.mergeAppearance);
    return () => {
      cancelled = true;
      dispose?.();
      stopMedia();
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
    };
  }, [value, bootstrap]);
  return <StoreContext.Provider value={value}>{children}</StoreContext.Provider>;
}
