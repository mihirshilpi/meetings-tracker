import { useContext, useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import * as ipc from "../ipc";
import type { EventHandler, EventName } from "../ipc";
import { StoreContext } from "./context";
import {
  selectIsLiveSelected,
  selectLiveSubLabel,
  selectPlayhead,
  selectSelectedMeeting,
  selectTopProblem,
  type AppActions,
  type AppState,
  type AppStore,
  type MeetingData,
} from "./store";

export function useAppStoreInstance(): AppStore {
  const store = useContext(StoreContext);
  if (!store) throw new Error("useAppStore must be used inside <StoreProvider>");
  return store;
}

/**
 * Select a slice of the app state. The selector must return a primitive or a
 * reference that is stable while unchanged (slices of state are; do not build
 * new objects/arrays in a selector — derive them with useMemo in the component).
 */
export function useAppStore<T>(selector: (state: AppState) => T): T {
  const store = useAppStoreInstance();
  return useSyncExternalStore(store.subscribe, () => selector(store.getState()), () => selector(store.getState()));
}

export function useAppActions(): AppActions {
  return useAppStoreInstance().actions;
}

/* ───────────── Spec §8 named hooks, as thin views over the app store ───────────── */

export function useLibraryStore() {
  const rows = useAppStore((s) => s.library.rows);
  const count = useAppStore((s) => s.library.count);
  const bytes = useAppStore((s) => s.library.bytes);
  const loaded = useAppStore((s) => s.library.loaded);
  const scope = useAppStore((s) => s.scope);
  const selectedId = useAppStore((s) => s.selectedId);
  const search = useAppStore((s) => s.search);
  const windowKey = useAppStore((s) => s.windowKey);
  const actions = useAppActions();
  return { rows, count, bytes, loaded, scope, selectedId, search, windowKey, actions };
}

/** The selected meeting's data + playhead. `data` is null until something is selected. */
export function useMeetingStore(): { id: string | null; data: MeetingData | null; playheadMs: number; isLive: boolean; actions: AppActions } {
  const id = useAppStore((s) => s.selectedId);
  const data = useAppStore(selectSelectedMeeting);
  const playheadMs = useAppStore(selectPlayhead(id));
  const isLive = useAppStore(selectIsLiveSelected);
  const actions = useAppActions();
  return { id, data, playheadMs, isLive, actions };
}

export function useRecordingStore() {
  const recording = useAppStore((s) => s.recording);
  const problem = useAppStore(selectTopProblem);
  const problems = useAppStore((s) => s.problems);
  const subLabel = useAppStore(selectLiveSubLabel);
  const actions = useAppActions();
  return { ...recording, problem, problems, subLabel, actions };
}

export function useSystemAppearance() {
  return useAppStore((s) => s.appearance);
}

export function useSettings() {
  return useAppStore((s) => s.settings);
}

export function usePermissions() {
  return useAppStore((s) => s.permissions);
}

/** Typed `listen()` wrapper. The handler is kept fresh without resubscribing. */
export function useBackendEvent<E extends EventName>(event: E, handler: EventHandler<E>): void {
  const ref = useRef(handler);
  useLayoutEffect(() => {
    ref.current = handler;
  });
  useEffect(() => ipc.subscribe(event, (payload) => ref.current(payload)), [event]);
}

/** Elapsed time from an ISO start, ticking once per second (UI-SPEC 10.5: no tick event). */
export function useElapsedMs(startedAt: string | null): number {
  const start = startedAt ? new Date(startedAt).getTime() : null;
  return useSyncExternalStore(
    (notify) => {
      if (start === null) return () => undefined;
      const t = setInterval(notify, 1000);
      return () => clearInterval(t);
    },
    () => (start === null ? 0 : Math.max(0, Math.floor((Date.now() - start) / 1000) * 1000)),
    () => 0,
  );
}
