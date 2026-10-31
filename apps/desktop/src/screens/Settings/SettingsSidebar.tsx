/**
 * Settings sidebar: System Settings source list, 180 px, icon tiles + labels.
 * A vertical tablist; arrows move the selection, which appears on the new row
 * without sliding (UI-SPEC §5).
 */
import type { KeyboardEvent } from "react";
import { IconTile, Material } from "../../components/primitives";
import { panes, tabId, panelId, type SettingsPane } from "./panes";
import styles from "./SettingsSidebar.module.css";

export interface SettingsSidebarProps {
  pane: SettingsPane;
  onPane: (pane: SettingsPane) => void;
  /** Key window: accent selection; otherwise grey. */
  windowKey: boolean;
}

export function SettingsSidebar({ pane, onPane, windowKey }: SettingsSidebarProps) {
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const index = panes.findIndex((p) => p.id === pane);
    let next: SettingsPane | null = null;
    if (e.key === "ArrowDown") next = panes[Math.min(panes.length - 1, index + 1)]?.id ?? null;
    else if (e.key === "ArrowUp") next = panes[Math.max(0, index - 1)]?.id ?? null;
    else if (e.key === "Home") next = panes[0]?.id ?? null;
    else if (e.key === "End") next = panes[panes.length - 1]?.id ?? null;
    if (!next || next === pane) return;
    e.preventDefault();
    onPane(next);
    document.getElementById(tabId(next))?.focus();
  };

  return (
    <Material kind="sidebar" as="nav" className={styles.sidebar} aria-label="Settings">
      <div role="tablist" aria-orientation="vertical" aria-label="Settings panes" className={styles.list} onKeyDown={onKeyDown}>
        {panes.map((p) => {
          const selected = p.id === pane;
          return (
            <button
              key={p.id}
              type="button"
              role="tab"
              id={tabId(p.id)}
              aria-selected={selected}
              aria-controls={panelId(p.id)}
              tabIndex={selected ? 0 : -1}
              className={[styles.row, selected ? styles.selected : "", selected && windowKey ? styles.key : ""].join(" ")}
              onClick={() => onPane(p.id)}
            >
              <IconTile name={p.icon} tint={p.tint} />
              <span className={[styles.label, "mt-truncate"].join(" ")}>{p.label}</span>
            </button>
          );
        })}
      </div>
    </Material>
  );
}
