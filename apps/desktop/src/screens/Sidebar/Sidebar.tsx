/**
 * Sidebar — column 1 (UI-SPEC §2.1). Sidebar material (vibrancy shows
 * through), titlebar strip with the sidebar toggle, "Library" caption, three
 * scope rows and the Settings row at the bottom. Reads `scope` from the store;
 * ⌥⌘S and ⌘1–3 are bound in App.tsx.
 */
import { useCallback, useRef, type KeyboardEvent } from "react";
import { Material } from "../../components/primitives";
import { Icon } from "../../icons";
import { openSettingsWindow } from "../../lib/window";
import { useAppActions, useAppStore } from "../../state";
import type { SidebarScope } from "../../ipc";
import styles from "./Sidebar.module.css";
import { SidebarRow } from "./SidebarRow";
import { libraryRows } from "./scopes";

export function Sidebar() {
  const scope = useAppStore((s) => s.scope);
  const view = useAppStore((s) => s.view);
  const library = view === "library";
  const windowKey = useAppStore((s) => s.windowKey);
  const actions = useAppActions();
  const listRef = useRef<HTMLDivElement>(null);

  const onKeyDown = useCallback(
    (e: KeyboardEvent<HTMLDivElement>) => {
      const index = libraryRows.findIndex((r) => r.scope === scope);
      let next: SidebarScope | null = null;
      // People is the row after the last scope.
      if (!library) {
        if (e.key === "ArrowUp") next = libraryRows[libraryRows.length - 1]?.scope ?? null;
        else if (e.key === "Home") next = libraryRows[0]?.scope ?? null;
        if (next) {
          e.preventDefault();
          actions.setScope(next);
        }
        return;
      }
      if ((e.key === "ArrowDown" && index === libraryRows.length - 1) || e.key === "End") {
        e.preventDefault();
        actions.setView("people");
        return;
      }
      if (e.key === "ArrowDown") next = libraryRows[Math.min(libraryRows.length - 1, index + 1)]?.scope ?? null;
      else if (e.key === "ArrowUp") next = libraryRows[Math.max(0, index - 1)]?.scope ?? null;
      else if (e.key === "Home") next = libraryRows[0]?.scope ?? null;
      else if (e.key === "End") next = libraryRows[libraryRows.length - 1]?.scope ?? null;
      if (!next) return;
      e.preventDefault();
      actions.setScope(next);
    },
    [scope, actions, library],
  );

  return (
    <Material kind="sidebar" as="nav" className={styles.sidebar} aria-label="Library">
      <div className={styles.titlebar} data-tauri-drag-region />

      <div className={styles.body}>
        <h2 className={styles.caption} id="mt-sidebar-library">
          Library
        </h2>
        <div
          ref={listRef}
          role="listbox"
          aria-labelledby="mt-sidebar-library"
          aria-activedescendant={library ? `mt-scope-${scope}` : "mt-view-people"}
          tabIndex={0}
          className={styles.list}
          onKeyDown={onKeyDown}
        >
          {libraryRows.map((row) => (
            <SidebarRow
              key={row.scope}
              id={`mt-scope-${row.scope}`}
              icon={row.icon}
              tint={row.tint}
              label={row.label}
              selected={library && row.scope === scope}
              windowKey={windowKey}
              onSelect={() => actions.setScope(row.scope)}
            />
          ))}
          <SidebarRow id="mt-view-people" icon="person.2" tint="purple" label="People" selected={!library} windowKey={windowKey} onSelect={() => actions.setView("people")} />
        </div>
      </div>

      <div className={styles.footer}>
        <button type="button" className={styles.settings} onClick={() => openSettingsWindow()}>
          <span className={styles.settingsIcon} aria-hidden>
            <Icon name="gearshape" size={16} />
          </span>
          <span className="mt-truncate">Settings</span>
        </button>
        <button type="button" className={styles.help} title="Keyboard Shortcuts (⌘/)" aria-label="Keyboard Shortcuts" onClick={() => window.dispatchEvent(new Event("mt:show-shortcuts"))}>
          ?
        </button>
      </div>
    </Material>
  );
}

export default Sidebar;
