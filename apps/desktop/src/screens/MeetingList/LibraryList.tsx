import { AnimatePresence, motion } from "framer-motion";
import { forwardRef, useContext, useLayoutEffect, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import type { MeetingSummary, SidebarScope } from "../../ipc";
import { variants } from "../../motion";
import { useAppStore } from "../../state";
import { EmptyState } from "./EmptyState";
import { RowMotionContext } from "./rowMotion";
import { ListSectionHeader } from "./ListSectionHeader";
import { MeetingRow } from "./MeetingRow";
import { ProcessingMeetingRow } from "./ProcessingMeetingRow";
import { SkeletonRows } from "./SkeletonRows";
import { rowDomId, type DaySection } from "./model";
import styles from "./MeetingList.module.css";

export interface LibraryListProps {
  scope: SidebarScope;
  loaded: boolean;
  sections: DaySection[];
  /** Live / detected rows, already rendered; sit in their own unlabelled section above "Today". */
  topRows: ReactNode;
  hasTopRows: boolean;
  visibleSelectedId: string | null;
  windowKey: boolean;
  menuTargetId: string | null;
  onSelect: (id: string) => void;
  onContextMenu: (e: MouseEvent<HTMLDivElement>, meeting: MeetingSummary) => void;
  onKeyDown: (e: KeyboardEvent<HTMLDivElement>) => void;
  /** Scroll offset kept by the parent across search mode so Esc restores the exact position (UI-SPEC §2.4). */
  getSavedScroll: () => number;
  onScroll: (top: number) => void;
}

const sectionDomId = (label: string): string => `mt-section-${label.replace(/\s+/g, "-").toLowerCase()}`;

/**
 * The library listbox: unlabelled top section, sticky day sections, skeletons
 * while loading, and the scope empty states. Row inserts/removes animate
 * (height + opacity) only after the initial paint and never across a scope
 * change: the section tree is keyed by scope, so a new scope is a new paint.
 */
export const LibraryList = forwardRef<HTMLDivElement, LibraryListProps>(function LibraryList(
  { scope, loaded, sections, topRows, hasTopRows, visibleSelectedId, windowKey, menuTargetId, onSelect, onContextMenu, onKeyDown, getSavedScroll, onScroll },
  ref,
) {
  const transition = useContext(RowMotionContext);

  // Restore the scroll offset saved before search mode replaced the rows.
  useLayoutEffect(() => {
    const el = typeof ref === "function" ? null : ref?.current;
    const top = getSavedScroll();
    if (el && top > 0) el.scrollTop = top;
  }, [ref, getSavedScroll]);

  const empty = loaded && sections.length === 0;
  const inGroup = useAppStore((s) => s.groupId !== null);
  const emptyText = inGroup ? "No meetings in this group yet" : scope === "today" ? "Nothing today" : scope === "week" ? "Nothing this week" : null;

  return (
    <div
      ref={ref}
      role="listbox"
      aria-label="Meetings"
      aria-activedescendant={visibleSelectedId ? rowDomId(visibleSelectedId) : undefined}
      tabIndex={0}
      className={styles.listbox}
      onKeyDown={onKeyDown}
      onScroll={(e) => onScroll(e.currentTarget.scrollTop)}
    >
      {hasTopRows ? (
        <div role="group" aria-label="Now" className={styles.topGroup}>
          <AnimatePresence initial={false}>{topRows}</AnimatePresence>
        </div>
      ) : null}

      {!loaded ? (
        <SkeletonRows />
      ) : (
        <AnimatePresence initial={false} key={scope}>
          {sections.map((section) => (
            <motion.div
              key={section.label}
              role="group"
              aria-labelledby={sectionDomId(section.label)}
              className={styles.section}
              variants={variants.rowInsert}
              initial="initial"
              animate="animate"
              exit="exit"
              transition={transition}
            >
              <ListSectionHeader id={sectionDomId(section.label)} label={section.label} />
              <AnimatePresence initial={false}>
                {section.rows.map((meeting) =>
                  meeting.processing ? (
                    <ProcessingMeetingRow
                      key={meeting.id}
                      meeting={meeting}
                      stage={meeting.processing}
                      selected={meeting.id === visibleSelectedId}
                      windowKey={windowKey}
                      menuTarget={meeting.id === menuTargetId}
                      onSelect={() => onSelect(meeting.id)}
                      onContextMenu={(e) => onContextMenu(e, meeting)}
                    />
                  ) : (
                    <MeetingRow
                      key={meeting.id}
                      meeting={meeting}
                      selected={meeting.id === visibleSelectedId}
                      windowKey={windowKey}
                      menuTarget={meeting.id === menuTargetId}
                      onSelect={() => onSelect(meeting.id)}
                      onContextMenu={(e) => onContextMenu(e, meeting)}
                    />
                  ),
                )}
              </AnimatePresence>
            </motion.div>
          ))}
        </AnimatePresence>
      )}

      {empty && emptyText ? <EmptyState text={emptyText} /> : null}
    </div>
  );
});
