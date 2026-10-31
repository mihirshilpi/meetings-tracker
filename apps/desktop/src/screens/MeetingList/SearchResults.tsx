import { motion } from "framer-motion";
import { forwardRef, useState, type KeyboardEvent } from "react";
import type { SearchHit, SearchResult } from "../../ipc";
import { fade, useMotionTransition } from "../../motion";
import { EmptyState } from "./EmptyState";
import { hitDomId, resultsSummary } from "./model";
import { SearchResultGroup } from "./SearchResultGroup";
import styles from "./SearchResults.module.css";

export interface SearchResultsProps {
  query: string;
  result: SearchResult;
  searching: boolean;
  /** Flat index of the highlighted hit, or -1 for none. */
  activeHit: number;
  windowKey: boolean;
  /** Search is limited to the sidebar selection: the empty state offers "Search in All Meetings". */
  scoped: boolean;
  onPick: (hit: SearchHit, flatIndex: number) => void;
  onSearchAll: () => void;
  onKeyDown?: (e: KeyboardEvent<HTMLDivElement>) => void;
}

/**
 * Results mode (UI-SPEC §2.4): "3 meetings · 7 results", then groups by meeting.
 * Fades in once when it replaces the list rows; later keystrokes update in place.
 */
export const SearchResults = forwardRef<HTMLDivElement, SearchResultsProps>(function SearchResults(
  { query, result, searching, activeHit, windowKey, scoped, onPick, onSearchAll, onKeyDown },
  ref,
) {
  const transition = useMotionTransition(fade);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});

  if (result.groups.length === 0) {
    return (
      <motion.div className={styles.results} initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={transition} aria-busy={searching}>
        <EmptyState text={`No results for “${query}”`} action={scoped ? { label: "Search in All Meetings", onClick: onSearchAll } : undefined} />
      </motion.div>
    );
  }

  const groups = result.groups.reduce<{ group: SearchResult["groups"][number]; first: number }[]>((acc, g) => {
    const prev = acc[acc.length - 1];
    acc.push({ group: g, first: prev ? prev.first + prev.group.hits.length : 0 });
    return acc;
  }, []);

  return (
    <motion.div className={styles.results} initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={transition} aria-busy={searching}>
      <div className={styles.summary} role="status" aria-live="polite">
        {resultsSummary(result.meetings, result.hits)}
      </div>
      <div ref={ref} role="listbox" aria-label="Search results" aria-activedescendant={activeHit >= 0 ? hitDomId(activeHit) : undefined} tabIndex={0} className={styles.listbox} onKeyDown={onKeyDown}>
        {groups.map(({ group, first }) => (
          <SearchResultGroup
            key={group.meeting.id}
            group={group}
            firstIndex={first}
            activeIndex={activeHit}
            windowKey={windowKey}
            expanded={expanded[group.meeting.id] ?? false}
            onToggle={() => setExpanded((e) => ({ ...e, [group.meeting.id]: !(e[group.meeting.id] ?? false) }))}
            onPick={onPick}
          />
        ))}
      </div>
    </motion.div>
  );
});
