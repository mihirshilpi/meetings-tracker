import { motion } from "framer-motion";
import { useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import type { Frame } from "../../ipc";
import { formatOffset, formatOffsetSpoken } from "../../lib/format";
import { spring, useMotionTransition } from "../../motion";
import styles from "./Filmstrip.module.css";

export interface ScrubberProps {
  durationMs: number;
  playheadMs: number;
  frames: Frame[];
  findHits: number[];
  /** Offsets of marked moments (orange ticks). */
  marks?: number[];
  skimMs: number | null;
  /** Spring the playhead to its new position (click, snap) rather than placing it (drag, scroll). */
  animated: boolean;
  onSeek: (ms: number, options: { dragging: boolean }) => void;
  onSkim: (ms: number | null) => void;
  onStepFrame: (dir: -1 | 1) => void;
}

/**
 * Scrubber (UI-SPEC §2.1, §4): 2 px track, a 1×4 tick per frame, 1×6 accent
 * ticks for find hits, the accent playhead and a tertiary skim ghost. Dragging
 * is direct (no spring); release snaps to 100 ms with `spring.ui`.
 */
export function Scrubber({ durationMs, playheadMs, frames, findHits, marks, skimMs, animated, onSeek, onSkim, onStepFrame }: ScrubberProps) {
  const ref = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);
  const [tip, setTip] = useState<{ x: number; ms: number } | null>(null);
  const transition = useMotionTransition(spring.ui, { dragging: dragging || !animated });
  const duration = Math.max(1, durationMs);
  const pct = (ms: number) => `${Math.max(0, Math.min(100, (ms / duration) * 100))}%`;

  const msAt = (clientX: number): number => {
    const el = ref.current;
    if (!el) return 0;
    const r = el.getBoundingClientRect();
    const x = Math.max(0, Math.min(r.width, clientX - r.left));
    return (x / r.width) * duration;
  };

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    ref.current?.setPointerCapture(e.pointerId);
    ref.current?.focus();
    setDragging(true);
    setTip(null);
    onSkim(null);
    document.documentElement.dataset["dragging"] = "true";
    onSeek(msAt(e.clientX), { dragging: true });
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (dragging) {
      onSeek(msAt(e.clientX), { dragging: true });
      return;
    }
    const r = ref.current?.getBoundingClientRect();
    if (!r) return;
    const ms = msAt(e.clientX);
    setTip({ x: Math.max(0, Math.min(r.width, e.clientX - r.left)), ms });
    onSkim(ms);
  };
  const onPointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    setDragging(false);
    delete document.documentElement.dataset["dragging"];
    ref.current?.releasePointerCapture(e.pointerId);
    onSeek(Math.round(msAt(e.clientX) / 100) * 100, { dragging: false });
  };
  const onPointerLeave = () => {
    setTip(null);
    onSkim(null);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    switch (e.key) {
      case "ArrowLeft":
        e.preventDefault();
        onStepFrame(-1);
        break;
      case "ArrowRight":
        e.preventDefault();
        onStepFrame(1);
        break;
      case "ArrowUp":
        e.preventDefault();
        onSeek(Math.min(duration, playheadMs + 5000), { dragging: false });
        break;
      case "ArrowDown":
        e.preventDefault();
        onSeek(Math.max(0, playheadMs - 5000), { dragging: false });
        break;
      case "Home":
        e.preventDefault();
        onSeek(0, { dragging: false });
        break;
      case "End":
        e.preventDefault();
        onSeek(duration, { dragging: false });
        break;
      default:
        return;
    }
  };

  return (
    <div
      ref={ref}
      className={styles.scrubber}
      role="slider"
      tabIndex={0}
      aria-label="Position"
      aria-valuemin={0}
      aria-valuemax={Math.round(duration)}
      aria-valuenow={Math.round(playheadMs)}
      aria-valuetext={formatOffsetSpoken(playheadMs)}
      aria-orientation="horizontal"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onPointerLeave={onPointerLeave}
      onKeyDown={onKeyDown}
    >
      <div className={styles.track} aria-hidden />
      {frames.map((f) => (
        <span key={f.index} className={styles.tick} style={{ left: pct(f.offset_ms) }} aria-hidden />
      ))}
      {findHits.map((ms, i) => (
        <span key={`h${i}`} className={styles.hit} style={{ left: pct(ms) }} aria-hidden />
      ))}
      {marks?.map((ms, i) => (
        <span key={`m${i}`} className={styles.markTick} style={{ left: pct(ms) }} aria-hidden />
      ))}
      {skimMs !== null && !dragging ? <span className={styles.ghost} style={{ left: pct(skimMs) }} aria-hidden /> : null}
      <motion.span className={styles.playhead} initial={false} animate={{ left: pct(playheadMs) }} transition={transition} aria-hidden />
      {tip !== null && !dragging ? (
        <span className={styles.tip} style={{ left: tip.x }} aria-hidden>
          {formatOffset(tip.ms)}
        </span>
      ) : null}
    </div>
  );
}
