import { forwardRef, type KeyboardEvent } from "react";
import { IconButton, SegmentedControl, TextField } from "../../components/primitives";
import styles from "./ListToolbar.module.css";

export type SearchScope = "selection" | "all";

export interface ListToolbarProps {
  query: string;
  onQuery: (q: string) => void;
  onClear: () => void;
  searchScope: SearchScope;
  onSearchScope: (s: SearchScope) => void;
  /** The sidebar selection is narrower than All Meetings, so "This selection" and "All" differ. */
  scopable: boolean;
  /** Sidebar collapsed: the shell's sidebar toggle sits over the left of this strip. */
  sidebarCollapsed: boolean;
  /** Return from the field opens the first result. */
  onSubmit?: () => void;
  /** ↓ from the field moves focus into the list. */
  onArrowDown?: () => void;
  /** Record Now button beside the field; omitted while a recording is running (the live row and pill take over). */
  record?: { label: string; disabled: boolean; onClick: () => void };
}

const scopeOptions = [
  { value: "selection", label: "This selection" },
  { value: "all", label: "All" },
] as const;

/**
 * Titlebar strip of the list column (UI-SPEC §2.1 / §2.4): the always-visible
 * 28 px search field; the scope segmented control appears under it once there
 * is text (and the sidebar selection is not already All Meetings).
 */
export const ListToolbar = forwardRef<HTMLInputElement, ListToolbarProps>(function ListToolbar(
  { query, onQuery, onClear, searchScope, onSearchScope, scopable, sidebarCollapsed, onSubmit, onArrowDown, record },
  ref,
) {
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Escape") {
      if (query) {
        e.preventDefault();
        e.stopPropagation();
        onClear();
      }
    } else if (e.key === "Enter") {
      e.preventDefault();
      onSubmit?.();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      onArrowDown?.();
    }
  };
  return (
    <div className={styles.toolbar}>
      <div className={[styles.titlebar, sidebarCollapsed ? styles.clearToggle : ""].join(" ")} data-tauri-drag-region>
        <div className={styles.fieldWrap}>
          <TextField ref={ref} variant="search" value={query} onChange={onQuery} onClear={onClear} placeholder="Search" label="Search" onKeyDown={onKeyDown} />
        </div>
        {record ? <IconButton icon="record.circle" label={record.label} className={styles.record} disabled={record.disabled} onClick={record.onClick} /> : null}
      </div>
      {query && scopable ? (
        <div className={styles.scope}>
          <SegmentedControl value={searchScope} options={scopeOptions} onChange={onSearchScope} label="Search scope" size="small" className={styles.segmented} />
        </div>
      ) : null}
    </div>
  );
});
