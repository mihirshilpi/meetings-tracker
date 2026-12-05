/**
 * MeetingList — column 2 (UI-SPEC §2.1–2.4, §2.11). Search field (always
 * visible) with the scope control while searching; the live / detected row in
 * its own unlabelled section; sticky day sections of 64 px rows; the status
 * bar. While there is a query, search results replace the rows and Esc / ✕
 * restore the list to its previous scroll position.
 */
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { allowPermission } from "../../lib/permissions";
import { copyTranscript, revealInFinder } from "../../ipc";
import type { MeetingSummary, SearchHit } from "../../ipc";
import { useReducedMotion } from "../../motion";
import { selectLiveSubLabel, useAppActions, useAppStore } from "../../state";
import { ContextMenu, type ContextMenuItem } from "./ContextMenu";
import { DetectedMeetingRow } from "./DetectedMeetingRow";
import { LibraryList } from "./LibraryList";
import { RowMotionContext, rowMotion } from "./rowMotion";
import { ListStatusBar } from "./ListStatusBar";
import { ListToolbar } from "./ListToolbar";
import { LiveMeetingRow } from "./LiveMeetingRow";
import { SearchResults } from "./SearchResults";
import { buildSections, flattenHits, hitDomId, rowDomId } from "./model";
import styles from "./MeetingList.module.css";

/** ↑/↓ move the selection at once; the detail follows after this settle so key repeat does not thrash the transcript (UI-SPEC §6). */
const SELECT_SETTLE_MS = 80;

interface MenuState {
  x: number;
  y: number;
  meeting: MeetingSummary;
}

/** Scrolls `el` into view inside `scroller` instantly, keeping it clear of the 24 px sticky header. */
function revealRow(scroller: HTMLElement, el: HTMLElement): void {
  const headerPx = 24;
  const top = el.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop;
  const bottom = top + el.offsetHeight;
  if (top - headerPx < scroller.scrollTop) scroller.scrollTop = Math.max(0, top - headerPx);
  else if (bottom > scroller.scrollTop + scroller.clientHeight) scroller.scrollTop = bottom - scroller.clientHeight;
}

export function MeetingList() {
  const rows = useAppStore((s) => s.library.rows);
  const count = useAppStore((s) => s.library.count);
  const bytes = useAppStore((s) => s.library.bytes);
  const loaded = useAppStore((s) => s.library.loaded);
  const scope = useAppStore((s) => s.scope);
  const groups = useAppStore((s) => s.groups);
  const groupId = useAppStore((s) => s.groupId);
  const selectedId = useAppStore((s) => s.selectedId);
  const windowKey = useAppStore((s) => s.windowKey);
  const sidebarCollapsed = useAppStore((s) => s.sidebarCollapsed);
  const search = useAppStore((s) => s.search);
  const recording = useAppStore((s) => s.recording);
  const liveDetail = useAppStore((s) => (s.recording.meetingId ? (s.meetings[s.recording.meetingId]?.detail ?? null) : null));
  const subLabel = useAppStore(selectLiveSubLabel);
  const focusSearchNonce = useAppStore((s) => s.focusSearchNonce);
  const actions = useAppActions();
  const reduced = useReducedMotion();

  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const resultsRef = useRef<HTMLDivElement>(null);
  const savedScroll = useRef(0);
  const getSavedScroll = useCallback(() => savedScroll.current, []);
  const onLibraryScroll = useCallback((top: number) => {
    savedScroll.current = top;
  }, []);
  const settleTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  /* ───────── Rows ───────── */

  const liveId = recording.phase === "recording" || recording.phase === "grace" ? recording.meetingId : null;
  const showDetected = recording.phase === "detected" && recording.call !== null;

  const displayRows = useMemo(() => {
    let list = liveId ? rows.filter((r) => r.id !== liveId) : rows;
    // The backend may not list the meeting that is still being processed; show it in Today from the live buffer (§2.3).
    if (recording.phase === "processing" && recording.meetingId && liveDetail && !rows.some((r) => r.id === recording.meetingId)) {
      const { speakers: _speakers, folder_path: _folder, has_audio: _audio, ...summary } = liveDetail;
      list = [{ ...summary, processing: recording.processingStage ?? "finalising" }, ...list];
    }
    return list;
  }, [rows, liveId, recording.phase, recording.meetingId, recording.processingStage, liveDetail]);

  const sections = useMemo(() => buildSections(displayRows), [displayRows]);
  const orderedIds = useMemo(() => {
    const ids: string[] = [];
    if (liveId) ids.push(liveId);
    for (const s of sections) for (const r of s.rows) ids.push(r.id);
    return ids;
  }, [liveId, sections]);

  /* ───────── Selection with the 80 ms settle ───────── */

  // The keyboard cursor is only meaningful against the selection it was made from; once the store catches up it dissolves.
  const [cursor, setCursorState] = useState<{ id: string; from: string | null } | null>(null);
  const setCursor = useCallback((id: string | null) => setCursorState(id === null ? null : { id, from: selectedId }), [selectedId]);
  const visibleSelectedId = cursor && cursor.from === selectedId ? cursor.id : selectedId;

  const selectNow = useCallback(
    (id: string) => {
      if (settleTimer.current) clearTimeout(settleTimer.current);
      settleTimer.current = null;
      setCursor(null);
      actions.select(id);
    },
    [actions, setCursor],
  );

  const moveSelection = useCallback(
    (to: "up" | "down" | "home" | "end") => {
      if (orderedIds.length === 0) return;
      const current = orderedIds.indexOf(visibleSelectedId ?? "");
      let next: number;
      if (to === "home") next = 0;
      else if (to === "end") next = orderedIds.length - 1;
      else if (current < 0) next = to === "down" ? 0 : orderedIds.length - 1;
      else next = Math.max(0, Math.min(orderedIds.length - 1, current + (to === "down" ? 1 : -1)));
      const id = orderedIds[next];
      if (!id || id === visibleSelectedId) return;
      setCursor(id);
      if (settleTimer.current) clearTimeout(settleTimer.current);
      settleTimer.current = setTimeout(() => {
        settleTimer.current = null;
        actions.select(id);
      }, SELECT_SETTLE_MS);
    },
    [orderedIds, visibleSelectedId, actions, setCursor],
  );

  useEffect(() => () => {
    if (settleTimer.current) clearTimeout(settleTimer.current);
  }, []);

  // Keep the selected row visible when the selection moves (keyboard, deep link, deletion). Instant, as Notes scrolls.
  useEffect(() => {
    const scroller = listRef.current;
    if (!scroller || !visibleSelectedId) return;
    const el = document.getElementById(rowDomId(visibleSelectedId));
    if (el) revealRow(scroller, el);
  }, [visibleSelectedId]);

  /* ───────── Search ───────── */

  const query = search.query;
  const resultsMode = query.trim() !== "" && search.result !== null;
  const scoped = search.scope === "selection" && (scope !== "all" || groupId !== null);

  const prevNonce = useRef(focusSearchNonce);
  useEffect(() => {
    if (prevNonce.current === focusSearchNonce) return;
    prevNonce.current = focusSearchNonce;
    const el = searchRef.current;
    if (!el) return;
    el.focus();
    el.select();
  }, [focusSearchNonce]);

  const clearSearch = useCallback(() => {
    actions.clearSearch();
    searchRef.current?.focus();
  }, [actions]);

  const flatHits = useMemo(() => (search.result ? flattenHits(search.result.groups) : []), [search.result]);
  // The active hit is -1 until the user picks or steps to one for this result (typing alone selects nothing).
  const pickHit = useCallback((_hit: SearchHit, index: number) => actions.pickHit(index), [actions]);
  const stepHit = actions.stepHit;
  // Keep the active hit visible however it moved (↑↓ here, ⌘G at app level).
  useEffect(() => {
    if (search.activeHit >= 0) document.getElementById(hitDomId(search.activeHit))?.scrollIntoView({ block: "nearest" });
  }, [search.activeHit]);

  const onResultsKeyDown = useCallback(
    (e: KeyboardEvent<HTMLDivElement>) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        stepHit(1);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        stepHit(-1);
      } else if (e.key === "Home" || e.key === "End") {
        e.preventDefault();
        stepHit(e.key === "Home" ? -flatHits.length : flatHits.length);
      } else if (e.key === "Enter") {
        e.preventDefault();
        const target = flatHits[search.activeHit];
        if (target) pickHit(target.hit, target.index);
      } else if (e.key === "Escape") {
        e.preventDefault();
        clearSearch();
      }
    },
    [stepHit, flatHits, search.activeHit, pickHit, clearSearch],
  );

  const onFieldSubmit = useCallback(() => {
    const target = flatHits[search.activeHit] ?? flatHits[0];
    if (!target) return;
    pickHit(target.hit, target.index);
    resultsRef.current?.focus();
  }, [flatHits, search.activeHit, pickHit]);

  const onFieldArrowDown = useCallback(() => {
    if (resultsMode) {
      resultsRef.current?.focus();
      return;
    }
    listRef.current?.focus();
    if (!visibleSelectedId) moveSelection("home");
  }, [resultsMode, visibleSelectedId, moveSelection]);

  /* ───────── Context menu ───────── */

  const [menu, setMenu] = useState<MenuState | null>(null);
  const closeMenu = useCallback(() => {
    setMenu(null);
    listRef.current?.focus({ preventScroll: true });
  }, []);
  const onRowContextMenu = useCallback((e: MouseEvent<HTMLDivElement>, meeting: MeetingSummary) => {
    e.preventDefault();
    setMenu({ x: e.clientX, y: e.clientY, meeting });
  }, []);
  const menuItems = useMemo<ContextMenuItem[]>(() => {
    if (!menu) return [];
    const id = menu.meeting.id;
    const unreadable = menu.meeting.unreadable;
    // The group the meeting is in is ticked; picking another moves it, "No Group" takes it out.
    const current = groups.some((g) => g.id === menu.meeting.group_id) ? menu.meeting.group_id : null;
    const groupItems: ContextMenuItem[] =
      groups.length === 0 || unreadable
        ? []
        : [
            { kind: "separator" },
            { kind: "header", label: "Group" },
            ...groups.map((g): ContextMenuItem => ({ id: `group-${g.id}`, label: g.name, checked: g.id === current, onSelect: () => void actions.setMeetingGroup(id, g.id) })),
            { id: "group-none", label: "No Group", checked: current === null, onSelect: () => void actions.setMeetingGroup(id, null) },
          ];
    return [
      { label: "Open", onSelect: () => selectNow(id) },
      { label: "Copy Transcript", disabled: unreadable, onSelect: () => void copyTranscript(id, false) },
      { label: "Copy for Claude", disabled: unreadable, onSelect: () => void copyTranscript(id, true) },
      { label: "Reveal in Finder", onSelect: () => void revealInFinder(id) },
      ...groupItems,
      { kind: "separator" },
      { label: "Delete Meeting…", onSelect: () => void actions.deleteMeeting(id) },
    ];
  }, [menu, selectNow, actions, groups]);

  /* ───────── Library keyboard ───────── */

  const onListKeyDown = useCallback(
    (e: KeyboardEvent<HTMLDivElement>) => {
      if (e.target !== e.currentTarget) return; // buttons inside rows keep their own keys
      if (e.key === "ArrowDown") {
        e.preventDefault();
        moveSelection("down");
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        moveSelection("up");
      } else if (e.key === "Home") {
        e.preventDefault();
        moveSelection("home");
      } else if (e.key === "End") {
        e.preventDefault();
        moveSelection("end");
      } else if (e.key === "Backspace" && e.metaKey && visibleSelectedId && visibleSelectedId !== liveId) {
        e.preventDefault();
        void actions.deleteMeeting(visibleSelectedId);
      } else if (e.key === "Escape" && query) {
        e.preventDefault();
        clearSearch();
      }
    },
    [moveSelection, visibleSelectedId, liveId, actions, query, clearSearch],
  );

  /* ───────── Top rows: detected / live ───────── */

  const topRows = (
    <>
      {showDetected && recording.call ? (
        <DetectedMeetingRow
          key="detected"
          call={recording.call}
          canRecord={recording.canRecord}
          windowKey={windowKey}
          onRecord={() => void actions.record(recording.call?.call_id)}
          onOpenSettings={() => void allowPermission("screen")}
        />
      ) : null}
      {liveId && recording.startedAt ? (
        <LiveMeetingRow
          key={liveId}
          meetingId={liveId}
          startedAt={recording.startedAt}
          app={recording.app ?? "teams"}
          graceEndsAt={recording.graceEndsAt}
          subLabel={subLabel}
          detail={liveDetail}
          selected={visibleSelectedId === liveId}
          windowKey={windowKey}
          onSelect={() => selectNow(liveId)}
          onKeepRecording={() => void actions.keepRecording()}
        />
      ) : null}
    </>
  );
  const hasTopRows = showDetected || liveId !== null;

  return (
    <RowMotionContext.Provider value={reduced ? rowMotion.reduced : rowMotion.normal}>
      <div className={styles.column}>
        <ListToolbar
          ref={searchRef}
          query={query}
          onQuery={actions.setQuery}
          onClear={clearSearch}
          searchScope={search.scope}
          onSearchScope={actions.setSearchScope}
          scopable={scope !== "all" || groupId !== null}
          sidebarCollapsed={sidebarCollapsed}
          onSubmit={onFieldSubmit}
          onArrowDown={onFieldArrowDown}
          record={
            recording.phase === "idle" || recording.phase === "detected"
              ? {
                  label: !recording.canRecord ? "Recording needs Screen Recording permission" : showDetected ? "Record This Call (⌘N)" : "Record Now (⌘N)",
                  disabled: !recording.canRecord,
                  onClick: () => void actions.record(showDetected ? recording.call?.call_id : undefined).catch(() => actions.announce("Couldn't start recording")),
                }
              : undefined
          }
        />

        {resultsMode && search.result ? (
          <SearchResults
            ref={resultsRef}
            query={query.trim()}
            result={search.result}
            searching={search.searching}
            activeHit={search.activeHit}
            windowKey={windowKey}
            scoped={scoped}
            onPick={pickHit}
            onSearchAll={() => actions.setSearchScope("all")}
            onKeyDown={onResultsKeyDown}
          />
        ) : (
          <LibraryList
            ref={listRef}
            scope={scope}
            loaded={loaded}
            sections={sections}
            topRows={topRows}
            hasTopRows={hasTopRows}
            visibleSelectedId={visibleSelectedId}
            windowKey={windowKey}
            menuTargetId={menu?.meeting.id ?? null}
            onSelect={selectNow}
            onContextMenu={onRowContextMenu}
            onKeyDown={onListKeyDown}
            getSavedScroll={getSavedScroll}
            onScroll={onLibraryScroll}
          />
        )}

        <ListStatusBar count={count} bytes={bytes} />

        <ContextMenu open={menu !== null} x={menu?.x ?? 0} y={menu?.y ?? 0} items={menuItems} onClose={closeMenu} />
      </div>
    </RowMotionContext.Provider>
  );
}

export default MeetingList;
