import { AnimatePresence, motion } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ClipboardEvent, type MouseEvent, type ReactNode } from "react";
import { IconButton, Material } from "../../components/primitives";
import { Icon, type IconName } from "../../icons";
import { assetUrl, type Frame, type MeetingDetail, type Speaker } from "../../ipc";
import { formatOffset, speakerLabel } from "../../lib/format";
import { fade, fadeSlow, spring, useMotionTransition, useReducedMotion, variants } from "../../motion";
import { estimateRowHeight, firstRowAtOrAfter, groupLine, matchRanges, type SegmentGroup, type TranscriptRow } from "./model";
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
    return (
      <div key={row.key} className={[styles.row, styles.groupRow].join(" ")} style={{ top }} ref={virtual.measure(i)} data-group-id={group.id}>
        <div
          key={flashing ? `flash-${flash.nonce}` : "still"}
          className={[styles.groupBox, isSelected ? styles.selected : "", flashing ? styles.flash : "", group.id === playingGroupId ? styles.playing : ""].join(" ")}
          aria-current={current ? "true" : undefined}
          onClick={(e) => onGroupClick(group, e)}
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
            <SpeakerLabel speaker={sp} onClick={(el) => onSpeakerClick(sp, group, el)} />
            <p className={[styles.body, "mt-selectable"].join(" ")}>{highlight(group.text, terms)}</p>
          </div>
          <IconButton icon="doc.on.doc" label="Copy" small iconSize={12} className={styles.copy} onClick={() => onCopyGroup(group)} />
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
