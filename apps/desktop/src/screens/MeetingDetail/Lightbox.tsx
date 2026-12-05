import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { IconButton } from "../../components/primitives";
import { assetUrl, type Frame, type Segment } from "../../ipc";
import { formatOffset } from "../../lib/format";
import { fade, useMotionTransition } from "../../motion";
import { segmentAtOrAfter } from "./model";
import styles from "./Lightbox.module.css";

export interface LightboxProps {
  open: boolean;
  frames: Frame[];
  index: number;
  segments: Segment[];
  speakerName: (key: string) => string;
  onStep: (delta: -1 | 1) => void;
  onClose: () => void;
  onSave: () => Promise<string>;
  /** Copies the text read off the snapshot. */
  onCopyText: (text: string) => Promise<void>;
}

/**
 * Lightbox (UI-SPEC §2.6): letterboxed frame with 48 px margins, caption and the
 * first line spoken at or after the frame. ←/→ step frames (and set the playhead
 * behind), ⤓ saves to ~/Downloads, Esc or ✕ closes, 150 ms fades, focus trapped
 * while open and restored on close. Click toggles fit / actual size. T shows the
 * text read off the snapshot in a side panel, where it can be selected or copied.
 */
export function Lightbox({ open, frames, index, segments, speakerName, onStep, onClose, onSave, onCopyText }: LightboxProps) {
  const ref = useRef<HTMLDivElement>(null);
  const [zoomed, setZoomed] = useState(false);
  const [saved, setSaved] = useState<string | null>(null);
  const [showText, setShowText] = useState(false);
  const transition = useMotionTransition(fade);
  const frame = frames[index] ?? null;

  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const t = setTimeout(() => ref.current?.focus(), 0);
    return () => {
      clearTimeout(t);
      previous?.focus?.();
    };
  }, [open]);

  useEffect(() => {
    if (!saved) return;
    const t = setTimeout(() => setSaved(null), 1500);
    return () => clearTimeout(t);
  }, [saved]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      if (index > 0) onStep(-1);
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      if (index < frames.length - 1) onStep(1);
    } else if (e.key === "Tab") {
      const nodes = ref.current?.querySelectorAll<HTMLElement>("button:not(:disabled)");
      if (!nodes || nodes.length === 0) return;
      const list = Array.from(nodes);
      const i = list.indexOf(document.activeElement as HTMLElement);
      e.preventDefault();
      const next = e.shiftKey ? (i <= 0 ? list.length - 1 : i - 1) : i < 0 || i === list.length - 1 ? 0 : i + 1;
      list[next]?.focus();
    } else if (e.key === "t" || e.key === "T") {
      e.preventDefault();
      setShowText((v) => !v);
    } else if (e.key === "0") {
      setZoomed(false);
    } else if (e.key === "1") {
      setZoomed(true);
    }
  };

  const save = async () => {
    await onSave();
    setSaved("Saved to Downloads");
  };
  const copy = async (text: string) => {
    await onCopyText(text);
    setSaved("Text copied");
  };
  const text = frame?.text ?? null;
  const panel = showText && text !== null;

  const quote = frame ? segmentAtOrAfter(segments, frame.offset_ms) : null;
  if (typeof document === "undefined") return null;

  return createPortal(
    <AnimatePresence>
      {open && frame ? (
        <motion.div
          ref={ref}
          className={styles.layer}
          role="dialog"
          aria-modal="true"
          aria-label={`Snapshot at ${formatOffset(frame.offset_ms)}`}
          tabIndex={-1}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={transition}
          onKeyDown={onKeyDown}
        >
          <div className={styles.top}>
            <IconButton icon="xmark" label="Close" onClick={onClose} />
            <div className={styles.topRight}>
              <span className={styles.saved} aria-live="polite">
                <AnimatePresence initial={false}>
                  {saved ? (
                    <motion.span key="saved" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
                      {saved}
                    </motion.span>
                  ) : null}
                </AnimatePresence>
              </span>
              <span className={[styles.count, "mt-tabular"].join(" ")}>
                {index + 1} of {frames.length}
              </span>
              <IconButton icon="text.alignleft" label={showText ? "Hide text" : "Show text on this snapshot"} disabled={text === null} aria-pressed={panel} onClick={() => setShowText((v) => !v)} />
              <IconButton icon="square.and.arrow.down" label="Save to Downloads" onClick={() => void save()} />
            </div>
          </div>

          <div className={[styles.stage, zoomed ? styles.zoomed : "", panel ? styles.withText : ""].join(" ")}>
            <div className={styles.imgWrap}>
              <AnimatePresence initial={false}>
                <motion.img
                  key={frame.index}
                  className={styles.img}
                  src={assetUrl(frame.path)}
                  alt={frame.window_title ?? `Snapshot at ${formatOffset(frame.offset_ms)}`}
                  width={zoomed ? Math.round(frame.width / 2) : undefined}
                  height={zoomed ? Math.round(frame.height / 2) : undefined}
                  decoding="async"
                  draggable={false}
                  initial={{ opacity: 0 }}
                  animate={{ opacity: 1 }}
                  exit={{ opacity: 0 }}
                  transition={transition}
                  onClick={() => setZoomed((z) => !z)}
                  title={zoomed ? "Zoom to fit" : "Actual size"}
                />
              </AnimatePresence>
            </div>
          </div>

          {panel ? (
            <aside className={styles.text} aria-label="Text on this snapshot">
              <div className={styles.textHead}>
                <span>Text on screen</span>
                <IconButton icon="doc.on.doc" label="Copy text" iconSize={12} onClick={() => void copy(text)} />
              </div>
              <pre className={styles.textBody}>{text}</pre>
            </aside>
          ) : null}

          <div className={styles.captions}>
            <span className={styles.title}>
              {frame.window_title ? `${frame.window_title} · ` : ""}
              <span className="mt-tabular">{formatOffset(frame.offset_ms)}</span>
            </span>
            {quote ? (
              <span className={styles.quote}>
                {speakerName(quote.speaker_key)}: “{quote.text}”
              </span>
            ) : null}
          </div>

          <div className={[styles.arrow, styles.arrowLeft].join(" ")}>
            <IconButton icon="chevron.left" label="Previous frame" disabled={index <= 0} onClick={() => onStep(-1)} />
          </div>
          <div className={[styles.arrow, styles.arrowRight].join(" ")}>
            <IconButton icon="chevron.right" label="Next frame" disabled={index >= frames.length - 1} onClick={() => onStep(1)} />
          </div>
        </motion.div>
      ) : null}
    </AnimatePresence>,
    document.body,
  );
}
