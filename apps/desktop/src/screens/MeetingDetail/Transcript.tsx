import { AnimatePresence, motion } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ClipboardEvent, type FocusEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { IconButton, Material, VisuallyHidden } from "../../components/primitives";
import { Icon, type IconName } from "../../icons";
import { assetUrl, type Frame, type Mark, type MeetingDetail, type Segment, type Speaker } from "../../ipc";
import { formatOffset, speakerLabel } from "../../lib/format";
import { fade, fadeSlow, spring, useMotionTransition, useReducedMotion, variants } from "../../motion";
import { estimateRowHeight, firstRowAtOrAfter, groupEdited, groupLine, groupOriginalText, matchRanges, type SegmentGroup, type TranscriptRow } from "./model";
import { useVirtualRows } from "./useVirtualRows";
import styles from "./Transcript.module.css";

export interface SeekRequest {
  nonce: number;
  ms: number;
  behavior: ScrollBehavior;
  flash: boolean;
  /** Scroll to the very end (live `End` / ↓ Latest). */
  toEnd?: boolean;
}

export interface TranscriptProps {
  meetingId: string;
  resetKey: string;
  rows: TranscriptRow[];
  groups: SegmentGroup[];
  detail: MeetingDetail | null;
  /** Current speaker key per group id (relabels change names in place without regrouping). */
  speakerKeyOf: (group: SegmentGroup) => string;
  playheadMs: number;
  /** The group being played back, when audio is playing or paused mid-way. */
  playingGroupId?: string | null;
  /** Clicking a line plays from it, so timestamps say "Play from" rather than "Go to". */
  playable?: boolean;
  seek: SeekRequest | null;
  live: boolean;
  follow: boolean;
  onFollowChange: (follow: boolean) => void;
  onAnchorChange: (ms: number) => void;
  selected: ReadonlySet<string>;
  onSelect: (group: SegmentGroup, mode: "single" | "toggle" | "range") => void;
  terms: string[];
  dragging: boolean;
  onSpeakerClick: (speaker: Speaker, group: SegmentGroup, anchorEl: HTMLElement) => void;
  onTimestampClick: (group: SegmentGroup, altKey: boolean) => void;
  onMarkerClick: (frame: Frame) => void;
  onMarkerHover: (frame: Frame | null, anchorEl: HTMLElement | null) => void;
  onCopyGroup: (group: SegmentGroup) => void;
  /** Lines for ⌘C, from the given groups (in transcript order). */
  onCopyLines: (groups: SegmentGroup[]) => void;
  emptyMessage: { title: string; sub: string | null } | null;
  /** Lines can be edited (false while the meeting is live or still processing). */
  editable: boolean;
  /** The group whose text is being edited, by group id. */
  editingId: string | null;
  onBeginEdit: (group: SegmentGroup) => void;
  /** Only the lines whose text changed. An empty list means nothing changed. */
  onCommitEdit: (group: SegmentGroup, changes: LineChange[]) => void;
  onCancelEdit: () => void;
  /** The ⋯ button of a group. */
  onGroupMenu: (group: SegmentGroup, anchorEl: HTMLElement) => void;
  onMarkClick: (mark: Mark) => void;
  onMarkNote: (mark: Mark, note: string | null) => void;
  onMarkDelete: (mark: Mark) => void;
}

export interface LineChange {
  segmentId: string;
  text: string;
}

const TOP_PAD = 8;
const BOTTOM_PAD = 32;
const FOLLOW_SLACK = 24;

function highlight(text: string, terms: string[]): ReactNode {
  const ranges = matchRanges(text, terms);
  if (ranges.length === 0) return text;
  const out: ReactNode[] = [];
  let i = 0;
  for (const [a, b] of ranges) {
    if (a > i) out.push(text.slice(i, a));
    out.push(
      <mark key={a} className={styles.mark}>
        {text.slice(a, b)}
      </mark>,
    );
    i = b;
  }
  if (i < text.length) out.push(text.slice(i));
  return out;
}

function AutoTextArea({ value, onChange, label, autoFocus }: { value: string; onChange: (v: string) => void; label: string; autoFocus: boolean }) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "0px";
    el.style.height = `${el.scrollHeight}px`;
  }, [value]);
  useEffect(() => {
    if (!autoFocus) return;
    const el = ref.current;
    if (!el) return;
    el.focus({ preventScroll: true });
    el.setSelectionRange(el.value.length, el.value.length);
  }, [autoFocus]);
  return <textarea ref={ref} className={styles.editField} value={value} rows={1} aria-label={label} spellCheck onChange={(e) => onChange(e.target.value.replace(/\n/g, " "))} />;
}

/**
 * Inline editor for one speaker group: one field per recognised line, so each
 * line keeps its own timing. Return saves, Esc cancels, clicking away saves.
 */
function GroupEditor({ segments, onCommit, onCancel }: { segments: Segment[]; onCommit: (changes: LineChange[]) => void; onCancel: () => void }) {
  const [drafts, setDrafts] = useState<string[]>(() => segments.map((seg) => seg.text));
  const done = useRef(false);
  const commit = () => {
    if (done.current) return;
    done.current = true;
    const changes: LineChange[] = [];
    segments.forEach((seg, i) => {
      const text = (drafts[i] ?? seg.text).replace(/\s+/g, " ").trim();
      if (text && text !== seg.text) changes.push({ segmentId: seg.id, text });
    });
    onCommit(changes);
  };
  const cancel = () => {
    if (done.current) return;
    done.current = true;
    onCancel();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      e.stopPropagation();
      commit();
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      cancel();
    }
  };
  const onBlur = (e: FocusEvent<HTMLDivElement>) => {
    if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return;
    commit();
  };
  return (
    <div className={styles.editor} onKeyDown={onKeyDown} onBlur={onBlur} onClick={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()}>
      {segments.map((seg, i) => (
        <AutoTextArea
          key={seg.id}
          value={drafts[i] ?? ""}
          autoFocus={i === 0}
          label={segments.length === 1 ? "Line text" : `Line ${i + 1} of ${segments.length}`}
          onChange={(v) => setDrafts((prev) => prev.map((d, j) => (j === i ? v : d)))}
        />
      ))}
      <span className={styles.editHint}>Return to save · Esc to cancel</span>
    </div>
  );
}

/** A marked moment: flag, time, and a note that is edited in place. */
function MarkRow({ mark, onClick, onNote, onDelete }: { mark: Mark; onClick: () => void; onNote: (note: string | null) => void; onDelete: () => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  const save = () => {
    if (draft === null) return;
    const next = draft.trim();
    setDraft(null);
    if (next !== (mark.note ?? "")) onNote(next ? next : null);
  };
  return (
    <div className={styles.markBox}>
      <button type="button" className={styles.markTime} onClick={onClick} aria-label={`Marked at ${formatOffset(mark.offset_ms)}. Go there`} title={`Go to ${formatOffset(mark.offset_ms)}`}>
        <Icon name="flag.fill" size={12} />
        <span>{formatOffset(mark.offset_ms)}</span>
      </button>
      {draft === null ? (
        <button type="button" className={[styles.markNote, mark.note ? "" : styles.markNoteEmpty].join(" ")} onClick={() => setDraft(mark.note ?? "")} title="Edit note">
          {mark.note ?? "Add a note"}
        </button>
      ) : (
        <input
          className={styles.markInput}
          value={draft}
          autoFocus
          maxLength={280}
          aria-label="Note for this mark"
          placeholder="Note"
          onChange={(e) => setDraft(e.target.value)}
          onBlur={save}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              save();
            } else if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              setDraft(null);
            }
          }}
        />
      )}
      <IconButton icon="xmark" label="Remove mark" small iconSize={12} className={styles.markDelete} onClick={onDelete} />
    </div>
  );
}

/** Speaker name in the speaker colour; crossfades in place when the name changes (UI-SPEC §5). */
function SpeakerLabel({ speaker, onClick }: { speaker: Speaker; onClick: (el: HTMLElement) => void }) {
  const label = speakerLabel(speaker.name, speaker.colour_index);
  const transition = useMotionTransition(fadeSlow);
  return (
    <span className={styles.nameStack}>
      <AnimatePresence initial={false}>
        <motion.span key={label} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
          <button
            type="button"
            className={[styles.name, speaker.name ? "" : styles.unnamed].join(" ")}
            style={speaker.name ? { color: `var(--speaker-${((speaker.colour_index % 8) + 8) % 8})` } : undefined}
            onClick={(e) => onClick(e.currentTarget)}
            title={speaker.key === "mic" ? "Me" : `Rename ${label}`}
            aria-label={speaker.key === "mic" ? "Me" : `${label}. Rename speaker`}
            disabled={speaker.key === "mic"}
          >
            {label}
          </button>
        </motion.span>
      </AnimatePresence>
    </span>
  );
}

/**
 * Virtualised transcript (UI-SPEC §2.1, §2.2, §4). One row per speaker group
 * plus one per screen-change marker; the current-group bar is a single
 * `layoutId` element; scrolling drives the playhead from the group nearest 1/3
 * of the viewport; seeks scroll the first group at or after the offset to 1/3
 * and flash it once.
 */
export function Transcript({
  meetingId,
  resetKey,
  rows,
  groups,
  detail,
  speakerKeyOf,
  playheadMs,
  playingGroupId = null,
  playable = false,
  seek,
  live,
  follow,
  onFollowChange,
  onAnchorChange,
  selected,
  onSelect,
  terms,
  dragging,
  onSpeakerClick,
  onTimestampClick,
  onMarkerClick,
  onMarkerHover,
  onCopyGroup,
  onCopyLines,
  emptyMessage,
  editable,
  editingId,
  onBeginEdit,
  onCommitEdit,
  onCancelEdit,
  onGroupMenu,
  onMarkClick,
  onMarkNote,
  onMarkDelete,
}: TranscriptProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotion();
  const barTransition = useMotionTransition(spring.ui, { dragging });
  const [charsPerLine, setCharsPerLine] = useState(60);
  // The group a flashing seek landed on (derived, so no state round-trip): it pulses once per seek nonce.
  const flash = useMemo(() => {
    if (!seek || !seek.flash || seek.toEnd || rows.length === 0) return null;
    const row = rows[firstRowAtOrAfter(rows, seek.ms, "group")];
    return row && row.kind === "group" ? { id: row.group.id, nonce: seek.nonce } : null;
  }, [seek, rows]);
  const suppressUntil = useRef(0);
  const ready = useRef(false);
  const settleTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Measure the text column to estimate wrapped line counts before rows mount.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => {
      const textWidth = Math.min(el.clientWidth - 72 - 48, 68 * 7);
      setCharsPerLine(Math.max(20, Math.floor(textWidth / 6.3)));
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const estimate = useCallback((i: number) => estimateRowHeight(rows[i] as TranscriptRow, charsPerLine), [rows, charsPerLine]);
  const virtual = useVirtualRows({ count: rows.length, estimate, scrollRef, resetKey });

  const currentGroupId = useMemo(() => {
    let found: string | null = null;
    for (const g of groups) {
      if (g.offsetMs <= playheadMs) found = g.id;
      else break;
    }
    return found;
  }, [groups, playheadMs]);

  const programmaticScroll = useCallback(
    (top: number, behavior: ScrollBehavior) => {
      const el = scrollRef.current;
      if (!el) return;
      const target = Math.max(0, Math.min(top, el.scrollHeight - el.clientHeight));
      const b: ScrollBehavior = reduced ? "instant" : behavior;
      suppressUntil.current = performance.now() + (b === "smooth" ? 700 : 300);
      el.scrollTo({ top: target, behavior: b });
    },
    [reduced],
  );

  const scrollRowTo = useCallback(
    (index: number, behavior: ScrollBehavior) => {
      const el = scrollRef.current;
      if (!el) return;
      const top = virtual.scrollTopFor(index, 1 / 3) + TOP_PAD;
      const distance = Math.abs(top - el.scrollTop);
      const b: ScrollBehavior = behavior === "smooth" && distance > el.clientHeight * 3 ? "instant" : behavior;
      programmaticScroll(top, b);
      // Estimated heights shift as rows measure: correct once the scroll has settled.
      if (settleTimer.current) clearTimeout(settleTimer.current);
      settleTimer.current = setTimeout(
        () => {
          const node = scrollRef.current;
          if (!node) return;
          const want = virtual.scrollTopFor(index, 1 / 3) + TOP_PAD;
          const clamped = Math.max(0, Math.min(want, node.scrollHeight - node.clientHeight));
          if (Math.abs(clamped - node.scrollTop) > 2) programmaticScroll(clamped, "instant");
        },
        b === "smooth" ? 520 : 60,
      );
    },
    [virtual, programmaticScroll],
  );

  const scrollToEnd = useCallback(
    (behavior: ScrollBehavior) => {
      const el = scrollRef.current;
      if (!el) return;
      programmaticScroll(el.scrollHeight, behavior);
    },
    [programmaticScroll],
  );

  // Seeks (thumbnail, scrubber, keys, search, deep link, restore).
  const lastSeek = useRef(0);
  useEffect(() => {
    if (!seek || seek.nonce === lastSeek.current || rows.length === 0) return;
    lastSeek.current = seek.nonce;
    ready.current = true;
    if (seek.toEnd) {
      scrollToEnd(seek.behavior);
      return;
    }
    const index = firstRowAtOrAfter(rows, seek.ms, "group");
    scrollRowTo(index, seek.behavior);
  }, [seek, rows, scrollRowTo, scrollToEnd]);

  // Live: keep the tail in view while following; the anchor is the last finalised group.
  const lastGroupKey = groups[groups.length - 1]?.id ?? null;
  const lastRowKey = rows[rows.length - 1]?.key ?? null;
  const lastRowText = (() => {
    const r = rows[rows.length - 1];
    return r?.kind === "partial" ? r.partial.text : "";
  })();
  useEffect(() => {
    if (!live || !follow) return;
    ready.current = true;
    scrollToEnd("instant");
    const last = groups[groups.length - 1];
    if (last) onAnchorChange(last.offsetMs);
  }, [live, follow, lastGroupKey, lastRowKey, lastRowText, virtual.totalHeight, scrollToEnd, onAnchorChange, groups]);

  // Scroll drives the playhead (anchor nearest 1/3 viewport) and, while live, the follow state.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !ready.current || rows.length === 0) return;
    if (performance.now() < suppressUntil.current) return;
    if (live) {
      const distance = el.scrollHeight - el.clientHeight - el.scrollTop;
      const nearBottom = distance <= FOLLOW_SLACK;
      if (nearBottom !== follow) onFollowChange(nearBottom);
      if (nearBottom) return;
    }
    const row = rows[virtual.anchorIndex(1 / 3)];
    if (row) onAnchorChange(row.offsetMs);
  }, [virtual.scrollTop, rows, live, follow, onFollowChange, onAnchorChange, virtual]);

  useEffect(
    () => () => {
      if (settleTimer.current) clearTimeout(settleTimer.current);
      if (hoverTimer.current) clearTimeout(hoverTimer.current);
    },
    [],
  );

  // ⌘C: `[mm:ss] Speaker: text` lines for the selected groups, or for the groups a text selection spans.
  const onCopy = (e: ClipboardEvent<HTMLDivElement>) => {
    let picked: SegmentGroup[] = [];
    if (selected.size > 0) picked = groups.filter((g) => selected.has(g.id));
    else {
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || sel.rangeCount === 0) return;
      const range = sel.getRangeAt(0);
      const idOf = (n: Node | null) => (n instanceof Element ? n : n?.parentElement)?.closest<HTMLElement>("[data-group-id]")?.dataset["groupId"] ?? null;
      const a = idOf(range.startContainer);
      const b = idOf(range.endContainer);
      if (!a && !b) return;
      const ia = groups.findIndex((g) => g.id === a);
      const ib = groups.findIndex((g) => g.id === b);
      const lo = Math.min(ia < 0 ? ib : ia, ib < 0 ? ia : ib);
      const hi = Math.max(ia, ib);
      picked = groups.slice(lo, hi + 1);
      // A selection inside one group copies just the selected text, as text.
      if (picked.length === 1 && sel.toString().trim().length < (picked[0] as SegmentGroup).text.length) return;
    }
    if (picked.length === 0) return;
    e.preventDefault();
    e.clipboardData.setData("text/plain", picked.map((g) => groupLine(g, detail)).join("\n"));
    onCopyLines(picked);
  };

  const onGroupClick = (group: SegmentGroup, e: MouseEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement;
    if (target.closest("button")) return;
    if (window.getSelection()?.toString()) return;
    onSelect(group, e.shiftKey ? "range" : e.metaKey ? "toggle" : "single");
  };

  const speakerFor = (group: SegmentGroup): Speaker => {
    const key = speakerKeyOf(group);
    const found = detail?.speakers.find((s) => s.key === key);
    if (found) return found;
    const n = key === "mic" ? 0 : Number.parseInt(key.replace(/\D/g, ""), 10);
    return { key, name: key === "mic" ? "Me" : null, colour_index: Number.isFinite(n) ? n % 8 : 1, source: "diarization", segment_count: 0, speech_ms: 0 };
  };

  const renderRow = (row: TranscriptRow, i: number): ReactNode => {
    const top = virtual.offsetOf(i) + TOP_PAD;
    if (row.kind === "marker") {
      const { frame } = row;
      return (
        <div key={row.key} className={[styles.row, styles.markerRow].join(" ")} style={{ top }} ref={virtual.measure(i)}>
          <button
            type="button"
            className={styles.marker}
            onClick={() => onMarkerClick(frame)}
            onPointerEnter={(e) => {
              const el = e.currentTarget;
              if (hoverTimer.current) clearTimeout(hoverTimer.current);
              hoverTimer.current = setTimeout(() => onMarkerHover(frame, el), 350);
            }}
            onPointerLeave={() => {
              if (hoverTimer.current) clearTimeout(hoverTimer.current);
              hoverTimer.current = null;
              onMarkerHover(null, null);
            }}
            aria-label={`Screen changed at ${formatOffset(frame.offset_ms)}${frame.window_title ? `, ${frame.window_title}` : ""}`}
          >
            <span className={styles.markerLine} aria-hidden />
            <span>{formatOffset(frame.offset_ms)} · screen changed</span>
            <span className={styles.markerLine} aria-hidden />
            <img className={styles.markerThumb} src={assetUrl(frame.thumb_path)} alt="" loading="lazy" decoding="async" width={24} height={15} draggable={false} />
          </button>
        </div>
      );
    }
    if (row.kind === "mark") {
      const { mark } = row;
      return (
        <div key={row.key} className={[styles.row, styles.markRow].join(" ")} style={{ top }} ref={virtual.measure(i)}>
          <MarkRow mark={mark} onClick={() => onMarkClick(mark)} onNote={(note) => onMarkNote(mark, note)} onDelete={() => onMarkDelete(mark)} />
        </div>
      );
    }
    if (row.kind === "partial") {
      const { partial, continues } = row;
      const sp = speakerFor({ speakerKey: partial.speaker_key } as SegmentGroup);
      const colour = sp.name ? `var(--speaker-${((sp.colour_index % 8) + 8) % 8})` : "var(--label-secondary)";
      return (
        <div key={row.key} className={[styles.row, styles.groupRow].join(" ")} style={{ top }} ref={virtual.measure(i)}>
          <div className={styles.groupBox}>
            <span className={styles.time} aria-hidden style={{ visibility: continues ? "hidden" : "visible" }}>
              {continues ? "" : formatOffset(row.offsetMs)}
            </span>
            <div className={styles.content}>
              {continues ? null : (
                <span className={styles.nameStack}>
                  <span className={[styles.name, sp.name ? "" : styles.unnamed].join(" ")} style={sp.name ? { color: colour } : undefined}>
                    {speakerLabel(sp.name, sp.colour_index)}
                  </span>
                </span>
              )}
              <p className={[styles.body, styles.partialText].join(" ")} aria-live="off">
                {partial.text}
                <span className={[styles.caret, "mt-keeps-motion"].join(" ")} style={{ background: colour }} aria-hidden />
              </p>
            </div>
            <span />
          </div>
        </div>
      );
    }
    const { group } = row;
    const sp = speakerFor(group);
    const current = group.id === currentGroupId;
    const isSelected = selected.has(group.id);
    const flashing = flash && flash.id === group.id;
    // The same person carrying on after a pause: the name is not repeated, only the time.
    const prev = i > 0 ? (rows[i - 1] as TranscriptRow) : null;
    const continues = prev !== null && prev.kind === "group" && prev.group.speakerKey === group.speakerKey;
    const editing = editable && editingId === group.id;
    const edited = groupEdited(group);
    return (
      <div key={row.key} className={[styles.row, styles.groupRow].join(" ")} style={{ top }} ref={virtual.measure(i)} data-group-id={group.id}>
        <div
          key={flashing ? `flash-${flash.nonce}` : "still"}
          className={[styles.groupBox, isSelected ? styles.selected : "", flashing ? styles.flash : "", editing ? styles.editing : "", group.id === playingGroupId ? styles.playing : ""].join(" ")}
          aria-current={current ? "true" : undefined}
          onClick={(e) => (editing ? undefined : onGroupClick(group, e))}
          onDoubleClick={(e) => {
            if (!editable || editing || (e.target as HTMLElement).closest("button")) return;
            window.getSelection()?.removeAllRanges();
            onBeginEdit(group);
          }}
        >
          {current ? <motion.div className={styles.bar} layoutId={reduced ? undefined : "current-bar"} transition={barTransition} aria-hidden /> : null}
          <button
            type="button"
            className={styles.time}
            onClick={(e) => onTimestampClick(group, e.altKey)}
            title={`${playable ? "Play from" : "Go to"} ${formatOffset(group.offsetMs)}. Option-click copies a link`}
            aria-label={`${formatOffset(group.offsetMs)}. ${playable ? "Play from here" : "Set position here"}`}
          >
            {formatOffset(group.offsetMs)}
          </button>
          <div className={styles.content}>
            <span className={styles.nameLine}>
              {continues ? <VisuallyHidden>{speakerLabel(sp.name, sp.colour_index)}</VisuallyHidden> : <SpeakerLabel speaker={sp} onClick={(el) => onSpeakerClick(sp, group, el)} />}
              {edited && !editing ? (
                <span className={styles.edited} title={`Edited. Originally: ${groupOriginalText(group)}`} aria-label="Edited">
                  <Icon name="pencil" size={12} />
                </span>
              ) : null}
            </span>
            {editing ? (
              <GroupEditor segments={group.segments} onCommit={(changes) => onCommitEdit(group, changes)} onCancel={onCancelEdit} />
            ) : (
              <p className={[styles.body, "mt-selectable"].join(" ")}>{highlight(group.text, terms)}</p>
            )}
          </div>
          <span className={styles.actions}>
            <IconButton icon="doc.on.doc" label="Copy" small iconSize={12} onClick={() => onCopyGroup(group)} />
            <IconButton icon="ellipsis" label="More" small iconSize={12} onClick={(e) => onGroupMenu(group, e.currentTarget)} />
          </span>
        </div>
      </div>
    );
  };

  const visible: ReactNode[] = [];
  for (let i = virtual.range.start; i < virtual.range.end; i += 1) visible.push(renderRow(rows[i] as TranscriptRow, i));

  return (
    <div
      ref={scrollRef}
      className={styles.region}
      role="region"
      aria-label="Transcript"
      aria-live={live && follow ? "polite" : "off"}
      aria-relevant="additions"
      tabIndex={0}
      onCopy={onCopy}
      data-meeting={meetingId}
    >
      {emptyMessage ? (
        <div className={styles.empty} style={{ height: "100%" }}>
          <span>{emptyMessage.title}</span>
          {emptyMessage.sub ? <span className={styles.emptySub}>{emptyMessage.sub}</span> : null}
        </div>
      ) : (
        <div className={styles.inner} style={{ height: virtual.totalHeight + TOP_PAD + BOTTOM_PAD }}>
          {visible}
        </div>
      )}
    </div>
  );
}

/** `↓ Latest` capsule (UI-SPEC §2.2): bottom-right, appears only while a live transcript is not being followed. */
export function LatestButton({ visible, onClick, label = "Latest", ariaLabel = "Scroll to the latest line", icon = "arrow.down" }: { visible: boolean; onClick: () => void; label?: string; ariaLabel?: string; icon?: IconName }) {
  const transition = useMotionTransition(spring.ui);
  return (
    <div className={styles.latestLayer}>
      <AnimatePresence>
        {visible ? (
          <motion.div variants={variants.capsule} initial="initial" animate="animate" exit="exit" transition={{ ...transition, opacity: fade }}>
            <button type="button" className={styles.capsuleButton} onClick={onClick} aria-label={ariaLabel}>
              <Material kind="popover" className={styles.capsule}>
                <Icon name={icon} size={12} />
                {label}
              </Material>
            </button>
          </motion.div>
        ) : null}
      </AnimatePresence>
    </div>
  );
}
