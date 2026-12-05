import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { assetUrl, type Frame } from "../../ipc";
import { formatOffset } from "../../lib/format";
import { fade, scrollBehaviourFor, spring, useMotionTransition, useReducedMotion, variants } from "../../motion";
import { truncateMiddle } from "./model";
import styles from "./Filmstrip.module.css";

export interface FilmstripProps {
  frames: Frame[];
  activeIndex: number | null;
  newFrames: number[];
  live: boolean;
  /** Screen Recording was off for this recording: different empty copy. */
  screenOff: boolean;
  onPick: (index: number) => void;
  onOpenLightbox: (index: number) => void;
  onSkim: (index: number | null) => void;
}

const THUMB_STEP = 104; // 96 px thumb + 8 px gap

/**
 * Filmstrip (UI-SPEC §2.1, §4): 96×60 thumbnails, mm:ss captions, the accent ring
 * on the active frame. The ring springs between thumbs ≤ 4 apart and fades
 * across larger jumps; the strip scrolls the minimum distance to keep the
 * active thumb visible and never re-scrolls for its own click.
 */
export function Filmstrip({ frames, activeIndex, newFrames, live, screenOff, onPick, onOpenLightbox, onSkim }: FilmstripProps) {
  const stripRef = useRef<HTMLDivElement>(null);
  const ownClick = useRef(false);
  const reduced = useReducedMotion();
  const ringTransition = useMotionTransition(spring.ui);
  const appendTransition = useMotionTransition(spring.ui);

  // The ring's key changes on far jumps so it fades instead of flying across the strip.
  const [ring, setRing] = useState<{ index: number | null; nonce: number }>({ index: activeIndex, nonce: 0 });
  if (ring.index !== activeIndex) {
    const far = ring.index !== null && activeIndex !== null && Math.abs(activeIndex - ring.index) > 4;
    setRing({ index: activeIndex, nonce: far ? ring.nonce + 1 : ring.nonce });
  }

  // Follow the playhead: scroll by the minimum distance that makes the active thumb fully visible.
  useEffect(() => {
    const strip = stripRef.current;
    if (!strip || activeIndex === null) return;
    if (ownClick.current) {
      ownClick.current = false;
      return;
    }
    const el = strip.querySelector<HTMLElement>(`[data-index="${activeIndex}"]`);
    if (!el) return;
    const left = el.offsetLeft - 16;
    const right = el.offsetLeft + el.offsetWidth + 16;
    const viewLeft = strip.scrollLeft;
    const viewRight = strip.scrollLeft + strip.clientWidth;
    let target = viewLeft;
    if (left < viewLeft) target = left;
    else if (right > viewRight) target = right - strip.clientWidth;
    if (target === viewLeft) return;
    strip.scrollTo({ left: target, behavior: scrollBehaviourFor(Math.abs(target - viewLeft) <= 4 * THUMB_STEP ? 0 : 1000, reduced) });
  }, [activeIndex, reduced]);

  // A live frame appended while the strip is scrolled to the end keeps it at the end (UI-SPEC §2.2).
  const lastCount = useRef(frames.length);
  useEffect(() => {
    const strip = stripRef.current;
    const added = frames.length > lastCount.current;
    lastCount.current = frames.length;
    if (!strip || !live || !added) return;
    const atEnd = strip.scrollLeft + strip.clientWidth >= strip.scrollWidth - THUMB_STEP - 4;
    if (atEnd) strip.scrollTo({ left: strip.scrollWidth, behavior: reduced ? "instant" : "smooth" });
  }, [frames.length, live, reduced]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (frames.length === 0) return;
    const current = activeIndex ?? 0;
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      const next = Math.max(0, Math.min(frames.length - 1, current + (e.key === "ArrowRight" ? 1 : -1)));
      if (next !== activeIndex) onPick(next);
    } else if (e.key === " ") {
      e.preventDefault();
      onOpenLightbox(current);
    } else if (e.key === "Home") {
      e.preventDefault();
      onPick(0);
    } else if (e.key === "End") {
      e.preventDefault();
      onPick(frames.length - 1);
    }
  };

  if (frames.length === 0) {
    return (
      <div className={styles.none} role="note">
        {live ? "Nothing shared yet" : screenOff ? "Screen Recording was off, so nothing was captured" : "No screen was shared"}
      </div>
    );
  }

  return (
    <div
      ref={stripRef}
      className={styles.strip}
      role="listbox"
      aria-label="Snapshots"
      aria-activedescendant={activeIndex === null ? undefined : `mt-frame-${frames[activeIndex]?.index ?? 0}`}
      tabIndex={0}
      onKeyDown={onKeyDown}
      onPointerLeave={() => onSkim(null)}
    >
      <AnimatePresence initial={false}>
        {frames.map((frame, i) => {
          const active = i === activeIndex;
          const label = `Snapshot at ${formatOffset(frame.offset_ms)}${frame.window_title ? `, ${frame.window_title}` : ""}`;
          return (
            <motion.div
              key={frame.index}
              id={`mt-frame-${frame.index}`}
              data-index={i}
              role="option"
              aria-selected={active}
              aria-label={label}
              title={frame.window_title ?? undefined}
              className={styles.thumb}
              variants={variants.thumbAppend}
              initial={live ? "initial" : false}
              animate="animate"
              transition={{ ...appendTransition, opacity: fade }}
              onClick={() => {
                ownClick.current = true;
                onPick(i);
              }}
              onDoubleClick={() => onOpenLightbox(i)}
              onPointerEnter={() => onSkim(i)}
            >
              <span className={styles.imgWrap}>
                <img className={styles.img} src={assetUrl(frame.thumb_path)} alt="" loading="lazy" decoding="async" width={96} height={60} draggable={false} />
                {active ? (
                  <motion.span
                    key={`ring-${ring.nonce}`}
                    className={styles.ring}
                    layoutId={reduced ? undefined : `frame-ring-${ring.nonce}`}
                    initial={ring.nonce > 0 ? { opacity: 0 } : false}
                    animate={{ opacity: 1 }}
                    transition={ring.nonce > 0 ? fade : ringTransition}
                    aria-hidden
                  />
                ) : null}
              </span>
              <span className={styles.thumbCaption}>
                {formatOffset(frame.offset_ms)}
                {newFrames.includes(frame.index) ? <span className={styles.newDot} aria-hidden /> : null}
              </span>
            </motion.div>
          );
        })}
      </AnimatePresence>
    </div>
  );
}

export interface FrameCaptionProps {
  frame: Frame | null;
  playheadMs: number;
  skimFrame: Frame | null;
  snapshotsPaused: boolean;
  /** Still recording: nothing may have been shared yet. A finished meeting names its first snapshot instead. */
  live: boolean;
  firstFrame: Frame | null;
}

/** The active frame's window title, " · shown since mm:ss" when older than 60 s at the playhead (UI-SPEC §2.1, §4). */
export function FrameCaption({ frame, playheadMs, skimFrame, snapshotsPaused, live, firstFrame }: FrameCaptionProps) {
  let text: string;
  let skim = false;
  if (snapshotsPaused) text = "Snapshots paused";
  else if (skimFrame) {
    text = skimFrame.window_title ?? formatOffset(skimFrame.offset_ms);
    skim = true;
  } else if (!frame) text = live || !firstFrame ? "Nothing shared yet" : `First snapshot at ${formatOffset(firstFrame.offset_ms)}`;
  else {
    const title = frame.window_title ?? `Snapshot at ${formatOffset(frame.offset_ms)}`;
    const stale = playheadMs - frame.offset_ms > 60_000;
    text = `${truncateMiddle(title)}${stale ? ` · shown since ${formatOffset(frame.offset_ms)}` : ""}`;
  }
  return (
    <div className={[styles.caption, skim ? styles.captionSkim : ""].join(" ")} aria-live="off">
      {text}
    </div>
  );
}
