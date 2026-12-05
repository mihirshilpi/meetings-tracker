/**
 * ⌘K palette: one box over every meeting. Type words, "phrases" or filters (speaker:, after:, in:slides …);
 * ↑↓ move, ↵ opens the meeting at that moment with the words highlighted, esc closes.
 */
import { motion } from "framer-motion";
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Spinner } from "../../components/primitives";
import { Icon } from "../../icons";
import { formatOffset } from "../../lib/format";
import { fade, useMotionTransition } from "../../motion";
import { useAppActions, useAppStore } from "../../state";
import { parseSnippet, resultsSummary, shortDay } from "../MeetingList/model";
import styles from "./CommandPalette.module.css";
import { buildItems, semanticStatus, type PaletteItem } from "./model";

const itemId = (i: number): string => `mt-palette-${i}`;

export function CommandPalette() {
  const open = useAppStore((s) => s.palette.open);
  return open ? <PalettePanel /> : null;
}

function PalettePanel() {
  const palette = useAppStore((s) => s.palette);
  const recent = useAppStore((s) => s.library.rows);
  const actions = useAppActions();
  const transition = useMotionTransition(fade);
  const inputRef = useRef<HTMLInputElement>(null);
  const [active, setActive] = useState(0);

  const sortedRecent = useMemo(() => [...recent].sort((a, b) => Date.parse(b.started_at) - Date.parse(a.started_at)), [recent]);
  const items = useMemo(() => buildItems(palette.query, palette.result, palette.facets, sortedRecent), [palette.query, palette.result, palette.facets, sortedRecent]);
  // The first thing ↵ opens: a completion while a filter value is being typed, else the best hit (never a syntax hint).
  const first = useMemo(() => Math.max(0, items.findIndex((it) => it.kind !== "hint")), [items]);
  const [seen, setSeen] = useState(items);
  if (seen !== items) {
    setSeen(items);
    setActive(first);
  }

  // Focus the field on open and give focus back to where it was on close.
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    inputRef.current?.focus();
    inputRef.current?.select();
    return () => previous?.focus?.();
  }, []);
  useEffect(() => {
    document.getElementById(itemId(active))?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const pick = (item: PaletteItem | undefined): void => {
    if (!item) return;
    if (item.kind === "hit") actions.pickPaletteHit(item.hitIndex);
    else if (item.kind === "meeting") actions.pickPaletteMeeting(item.meeting.id);
    else {
      const next = item.kind === "hint" ? `${palette.query}${palette.query && !/\s$/.test(palette.query) ? " " : ""}${item.insert}` : item.insert;
      actions.setPaletteQuery(next);
      inputRef.current?.focus();
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      actions.closePalette();
    } else if (e.key === "ArrowDown" || (e.ctrlKey && e.key === "n")) {
      e.preventDefault();
      setActive((i) => Math.min(items.length - 1, i + 1));
    } else if (e.key === "ArrowUp" || (e.ctrlKey && e.key === "p")) {
      e.preventDefault();
      setActive((i) => Math.max(0, i - 1));
    } else if (e.key === "Enter") {
      e.preventDefault();
      pick(items[active]);
    } else if (e.key === "Tab") {
      // Tab completes a filter value; it never leaves the palette.
      e.preventDefault();
      const completion = items.find((it) => it.kind === "suggestion");
      if (completion) pick(completion);
    }
  };

  const query = palette.query.trim();
  const result = palette.result;
  const notes = result?.info?.notes ?? [];
  const nothing = query !== "" && !palette.searching && result !== null && result.groups.length === 0 && items.length === 0;
  const status = semanticStatus(palette.facets);

  const sectionKey = (item: PaletteItem): string => (item.kind === "hit" ? `g-${item.meeting.id}` : item.kind === "meeting" ? "meetings" : item.kind);
  /** The header above item `i`, shown where the section changes. */
  const section = (i: number, title: string, meta = "", strong = false) => {
    const prev = items[i - 1];
    if (prev && sectionKey(prev) === sectionKey(items[i] as PaletteItem)) return null;
    return (
      <div className={styles.section} role="presentation">
        <span className={strong ? styles.sectionTitle : undefined} style={strong ? undefined : { flex: 1 }}>
          {title}
        </span>
        {meta ? <span className={styles.sectionMeta}>{meta}</span> : null}
      </div>
    );
  };

  return (
    <motion.div
      className={styles.layer}
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      transition={transition}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) actions.closePalette();
      }}
    >
      <motion.div
        className={styles.panel}
        role="dialog"
        aria-modal="true"
        aria-label="Search all meetings"
        initial={{ opacity: 0, scale: 0.98, y: -6 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        transition={transition}
        onKeyDown={onKeyDown}
      >
        <div className={styles.field}>
          <Icon name="magnifyingglass" size={20} />
          <input
            ref={inputRef}
            className={styles.input}
            value={palette.query}
            onChange={(e) => actions.setPaletteQuery(e.target.value)}
            placeholder="Search all meetings"
            aria-label="Search all meetings"
            role="combobox"
            aria-expanded="true"
            aria-controls="mt-palette-list"
            aria-activedescendant={items.length ? itemId(active) : undefined}
            autoComplete="off"
            autoCorrect="off"
            spellCheck={false}
          />
          {palette.searching ? <Spinner size={16} label="Searching" /> : null}
        </div>
        <div id="mt-palette-list" className={styles.body} role="listbox" aria-label="Results">
          {notes.map((n) => (
            <div key={n} className={styles.note} role="status">
              {n}
            </div>
          ))}
          {nothing ? <div className={styles.empty}>No results for “{query}”</div> : null}
          {items.map((item, i) => {
            const cls = [styles.row, i === active ? styles.active : ""].join(" ");
            const common = {
              id: itemId(i),
              role: "option" as const,
              "aria-selected": i === active,
              className: cls,
              onPointerMove: () => setActive(i),
              onPointerDown: (e: React.PointerEvent) => {
                if (e.button !== 0) return;
                e.preventDefault();
                pick(item);
              },
            };
            if (item.kind === "suggestion" || item.kind === "hint") {
              return (
                <div key={`s-${item.label}`}>
                  {section(i, item.kind === "hint" ? "Narrow it down" : "Filters")}
                  <div {...common}>
                    <span className={styles.lead} aria-hidden />
                    <span className={styles.text}>
                      <span className={styles.mono}>{item.label}</span>
                    </span>
                    <span className={styles.trail}>{item.detail}</span>
                  </div>
                </div>
              );
            }
            if (item.kind === "meeting") {
              const m = item.meeting;
              return (
                <div key={`m-${m.id}`}>
                  {section(i, query ? resultsSummary(result?.meetings ?? 0, result?.hits ?? 0) : "Recent meetings")}
                  <div {...common}>
                    <span className={styles.lead}>{shortDay(m.started_at)}</span>
                    <span className={styles.text}>
                      <span className={styles.strong}>{m.title ?? "Untitled meeting"}</span>
                    </span>
                    <span className={styles.trail}>{item.total > 0 ? `${item.total} passages` : m.participants.slice(0, 3).join(", ")}</span>
                  </div>
                </div>
              );
            }
            const { hit, meeting } = item;
            const runs = parseSnippet(hit.snippet_html);
            const total = result?.groups.find((g) => g.meeting.id === meeting.id)?.total ?? 0;
            const shown = result?.groups.find((g) => g.meeting.id === meeting.id)?.hits.length ?? 0;
            return (
              <div key={`h-${item.hitIndex}`}>
                {section(i, meeting.title ?? "Untitled meeting", `${shortDay(meeting.started_at)}${total > shown ? ` · ${total} matches` : ""}`, true)}
                <div {...common}>
                  <span className={[styles.lead, "mt-tabular"].join(" ")}>{hit.kind === "title" ? "Title" : formatOffset(hit.offset_ms)}</span>
                  <span className={styles.text}>
                    {hit.kind === "frame" ? (
                      <>
                        <span className={styles.glyph} aria-label="On screen" role="img" />{" "}
                      </>
                    ) : null}
                    {hit.kind === "segment" && hit.speaker ? <span className={styles.speaker}>{hit.speaker}</span> : null}
                    {runs.map((run, k) => (
                      <span key={k} className={run.match ? styles.match : undefined}>
                        {run.text}
                      </span>
                    ))}
                  </span>
                  <span className={styles.trail}>{hit.matched === "semantic" ? <span className={styles.badge}>similar meaning</span> : null}</span>
                </div>
              </div>
            );
          })}
        </div>
        <div className={styles.footer}>
          <span>
            <kbd>↑↓</kbd>Move
          </span>
          <span>
            <kbd>↵</kbd>Open at that moment
          </span>
          <span>
            <kbd>esc</kbd>Close
          </span>
          <span className={styles.spacer} />
          {status ? <span>{status}</span> : null}
        </div>
      </motion.div>
    </motion.div>
  );
}
