import { CommandPalette } from "./screens/CommandPalette/CommandPalette";
import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import styles from "./App.module.css";
import { IconButton, MotionProvider, VisuallyHidden } from "./components/primitives";
import { isTauri } from "./ipc";
import { openSettingsWindow, windowKindFromLocation } from "./lib/window";
import { MeetingDetail } from "./screens/MeetingDetail/MeetingDetail";
import { MeetingList } from "./screens/MeetingList/MeetingList";
import { Onboarding } from "./screens/Onboarding/Onboarding";
import { PeopleList } from "./screens/People/PeopleList";
import { PersonPage } from "./screens/People/PersonPage";
import { SettingsWindow } from "./screens/Settings/SettingsWindow";
import { ShortcutsSheet } from "./screens/Shortcuts/ShortcutsSheet";
import { Sidebar } from "./screens/Sidebar/Sidebar";
import { StoreProvider, useAppActions, useAppStore, useAppStoreInstance } from "./state";
import type { SidebarScope } from "./ipc";

/** Asks the main window to show the Keyboard Shortcuts sheet. */
export const SHORTCUTS_EVENT = "mt:show-shortcuts";
/** Below this window width the sidebar folds away by itself so the transcript keeps a readable measure. */
const NARROW_WINDOW_PX = 1000;

function ColumnHandle({ left, onResize, onReset, label }: { left: number; onResize: (px: number) => void; onReset: () => void; label: string }) {
  const start = useRef<{ x: number; width: number } | null>(null);
  const onDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    start.current = { x: e.clientX, width: left };
    (e.currentTarget as HTMLDivElement).setPointerCapture(e.pointerId);
    document.documentElement.dataset["dragging"] = "true";
  };
  const onMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!start.current) return;
    onResize(start.current.width + (e.clientX - start.current.x));
  };
  const onUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    start.current = null;
    (e.currentTarget as HTMLDivElement).releasePointerCapture(e.pointerId);
    delete document.documentElement.dataset["dragging"];
  };
  return (
    <>
      <div className={styles.divider} style={{ left }} aria-hidden />
      <div
        className={styles.handle}
        style={{ left }}
        role="separator"
        aria-orientation="vertical"
        aria-label={label}
        onPointerDown={onDown}
        onPointerMove={onMove}
        onPointerUp={onUp}
        onPointerCancel={onUp}
        onDoubleClick={onReset}
      />
    </>
  );
}

/**
 * Main-window chords (UI-SPEC §6) that are not tied to one column. Column-local keys
 * (↑↓ in the list, ⌘L / ⌘E / ⇧⌘C / ⇧⌘R / ⌘⌫ / ⌥←→ / [ ] in the detail) stay with their screens.
 * In Tauri the native menu sends the same chords as key events to the webview, so one handler serves both.
 */
function useMainShortcuts() {
  const actions = useAppActions();
  const store = useAppStoreInstance();
  useEffect(() => {
    const scopes: Record<string, SidebarScope> = { Digit1: "all", Digit2: "today", Digit3: "week" };
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || !e.metaKey) return;
      const s = store.getState();
      const plain = !e.altKey && !e.shiftKey && !e.ctrlKey;
      const rec = s.recording;
      // ⌃⌥⌘M: show the main window with focus in the search field (the global form is registered in Rust).
      if (e.ctrlKey && e.altKey && !e.shiftKey && e.code === "KeyM") {
        e.preventDefault();
        actions.requestFocusSearch();
        return;
      }
      if (e.ctrlKey) return;
      if (e.altKey && !e.shiftKey && e.code === "KeyS") {
        e.preventDefault();
        actions.toggleSidebar();
      } else if (plain && e.code === "Digit4") {
        e.preventDefault();
        actions.setView("people");
      } else if (plain && scopes[e.code]) {
        e.preventDefault();
        actions.setScope(scopes[e.code] as SidebarScope);
      } else if (plain && e.code === "KeyK") {
        // ⌘K: search every meeting from anywhere in the window.
        e.preventDefault();
        if (s.palette.open) actions.closePalette();
        else actions.openPalette();
      } else if (plain && e.code === "KeyF") {
        e.preventDefault();
        actions.requestFocusSearch();
      } else if (!e.altKey && e.code === "KeyG") {
        // ⌘G / ⇧⌘G: next / previous search hit across the results.
        if (!s.search.result) return;
        e.preventDefault();
        actions.stepHit(e.shiftKey ? -1 : 1);
      } else if (plain && e.code === "KeyN") {
        // ⌘N: Record now (records the detected call when there is one).
        e.preventDefault();
        if (e.repeat || !rec.canRecord || (rec.phase !== "idle" && rec.phase !== "detected")) return;
        void actions.record(rec.phase === "detected" ? rec.call?.call_id : undefined).catch(() => actions.announce("Couldn't start recording"));
      } else if (plain && e.key === ".") {
        // ⌘.: Stop recording.
        if (rec.phase !== "recording" && rec.phase !== "grace") return;
        e.preventDefault();
        void actions.stop();
      } else if (plain && e.key === "/") {
        // ⌘/: the Keyboard Shortcuts sheet (the sidebar's ? button sends the same event).
        e.preventDefault();
        window.dispatchEvent(new Event(SHORTCUTS_EVENT));
      } else if (!e.altKey && e.key === ",") {
        e.preventDefault();
        openSettingsWindow();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [actions, store]);
}

function MainWindow() {
  const collapsed = useAppStore((s) => s.sidebarCollapsed);
  const sidebarWidth = useAppStore((s) => s.sidebarWidth);
  const listWidth = useAppStore((s) => s.listWidth);
  const announcement = useAppStore((s) => s.announcement);
  const people = useAppStore((s) => s.view === "people");
  const actions = useAppActions();
  const store = useAppStoreInstance();
  useMainShortcuts();

  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const closeShortcuts = useCallback(() => setShortcutsOpen(false), []);
  useEffect(() => {
    const show = () => setShortcutsOpen(true);
    window.addEventListener(SHORTCUTS_EVENT, show);
    return () => window.removeEventListener(SHORTCUTS_EVENT, show);
  }, []);

  // A narrow window hides the sidebar; widening it brings the sidebar back unless it was hidden by hand.
  const autoCollapsed = useRef(false);
  useEffect(() => {
    const onResize = () => {
      const narrow = window.innerWidth < NARROW_WINDOW_PX;
      const isCollapsed = store.getState().sidebarCollapsed;
      if (narrow && !autoCollapsed.current) {
        autoCollapsed.current = !isCollapsed;
        if (!isCollapsed) actions.setSidebarCollapsed(true);
      } else if (!narrow && autoCollapsed.current) {
        autoCollapsed.current = false;
        if (isCollapsed) actions.setSidebarCollapsed(false);
      }
    };
    const t = window.setTimeout(onResize, 400); // after the saved window state has loaded
    window.addEventListener("resize", onResize);
    return () => {
      window.clearTimeout(t);
      window.removeEventListener("resize", onResize);
    };
  }, [actions, store]);

  const resetSidebar = useCallback(() => actions.setSidebarWidth(200), [actions]);
  const resetList = useCallback(() => actions.setListWidth(320), [actions]);
  const sidebarPx = collapsed ? 0 : sidebarWidth;

  // Animate the columns only while the sidebar is being shown or hidden, never while a divider is dragged.
  const [animating, setAnimating] = useState(false);
  const firstRender = useRef(true);
  useEffect(() => {
    if (firstRender.current) {
      firstRender.current = false;
      return;
    }
    setAnimating(true);
    const t = window.setTimeout(() => setAnimating(false), 320);
    return () => window.clearTimeout(t);
  }, [collapsed]);

  return (
    <div
      className={[styles.window, collapsed ? styles.collapsed : "", animating ? styles.animating : ""].join(" ")}
      style={{ ["--w-sidebar" as string]: `${sidebarWidth}px`, ["--w-list" as string]: `${listWidth}px` }}
    >
      <aside className={[styles.column, styles.sidebar, collapsed ? styles.hidden : ""].join(" ")} aria-label="Library" aria-hidden={collapsed}>
        <Sidebar />
      </aside>
      {!collapsed ? <ColumnHandle left={sidebarPx} onResize={actions.setSidebarWidth} onReset={resetSidebar} label="Resize sidebar" /> : null}
      <section className={[styles.column, styles.list].join(" ")} aria-label={people ? "People" : "Meetings"}>
        {people ? <PeopleList /> : <MeetingList />}
      </section>
      <ColumnHandle left={sidebarPx + listWidth} onResize={(px) => actions.setListWidth(px - sidebarPx)} onReset={resetList} label="Resize list" />
      <main className={[styles.column, styles.detail].join(" ")} aria-label={people ? "Person" : "Meeting"}>
        {people ? <PersonPage /> : <MeetingDetail />}
      </main>
      <IconButton
        icon="sidebar.left"
        label={collapsed ? "Show Sidebar" : "Hide Sidebar"}
        aria-expanded={!collapsed}
        className={styles.sidebarToggle}
        onClick={actions.toggleSidebar}
      />
      <ShortcutsSheet open={shortcutsOpen} onClose={closeShortcuts} />
      <CommandPalette />
      <VisuallyHidden role="status" aria-live="polite">
        {announcement}
      </VisuallyHidden>
    </div>
  );
}

export default function App() {
  const kind = windowKindFromLocation();
  useEffect(() => {
    if (isTauri()) document.documentElement.dataset["host"] = "tauri";
    document.title = kind === "settings" ? "Settings" : kind === "onboarding" ? "Welcome" : "Meetings Tracker";
  }, [kind]);
  return (
    <MotionProvider>
      <StoreProvider>
        {kind === "settings" ? <SettingsWindow /> : kind === "onboarding" ? <Onboarding /> : <MainWindow />}
      </StoreProvider>
    </MotionProvider>
  );
}
