import type { SearchGroup, SearchHit } from "../../ipc";
import { titleOf } from "../../lib/format";
import { hitDomId, shortDay } from "./model";
import { SearchHitRow } from "./SearchHitRow";
import styles from "./SearchResults.module.css";

export interface SearchResultGroupProps {
  group: SearchGroup;
  /** Flat index of the first hit in this group (what `setActiveHit` counts). */
  firstIndex: number;
  activeIndex: number;
  windowKey: boolean;
  expanded: boolean;
  onToggle: () => void;
  onPick: (hit: SearchHit, flatIndex: number) => void;
}

const PREVIEW = 3;

/** Hits grouped by meeting; up to 3 shown, "+ N more" expands inline (UI-SPEC §2.4). Clicking the header opens the first hit. */
export function SearchResultGroup({ group, firstIndex, activeIndex, windowKey, expanded, onToggle, onPick }: SearchResultGroupProps) {
  const shown = expanded ? group.hits : group.hits.slice(0, PREVIEW);
  const hidden = Math.max(0, group.total - shown.length);
  const headerId = `mt-group-${group.meeting.id}`;
  const first = group.hits[0];
  return (
    <div className={styles.group} role="group" aria-labelledby={headerId}>
      <div
        id={headerId}
        className={styles.groupHeader}
        role="presentation"
        onPointerDown={(e) => {
          if (e.button === 0 && first) onPick(first, firstIndex);
        }}
      >
        <span className={[styles.groupTitle, "mt-truncate"].join(" ")}>{titleOf(group.meeting)}</span>
        <span className={[styles.groupDay, "mt-tabular"].join(" ")}>{shortDay(group.meeting.started_at)}</span>
      </div>
      {shown.map((hit, i) => {
        const flat = firstIndex + i;
        return <SearchHitRow key={`${hit.kind}-${hit.offset_ms}-${i}`} id={hitDomId(flat)} hit={hit} active={flat === activeIndex} windowKey={windowKey} onPick={() => onPick(hit, flat)} />;
      })}
      {hidden > 0 ? (
        <button type="button" className={styles.more} onClick={onToggle} aria-expanded={false} tabIndex={-1}>
          {`+ ${hidden} more`}
        </button>
      ) : expanded && group.hits.length > PREVIEW ? (
        <button type="button" className={styles.more} onClick={onToggle} aria-expanded tabIndex={-1}>
          Show less
        </button>
      ) : null}
    </div>
  );
}
