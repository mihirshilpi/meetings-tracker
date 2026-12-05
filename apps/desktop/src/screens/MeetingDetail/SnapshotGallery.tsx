import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { IconButton, TextField } from "../../components/primitives";
import { assetUrl, type Frame } from "../../ipc";
import { formatOffset } from "../../lib/format";
import { fade, useMotionTransition } from "../../motion";
import { filterFrames } from "./model";
import styles from "./SnapshotGallery.module.css";

export interface SnapshotGalleryProps {
  open: boolean;
  frames: Frame[];
  /** Position in `frames` of the snapshot at the playhead. */
  activeIndex: number | null;
  /** Jump the transcript to this snapshot and close. */
  onPick: (index: number) => void;
  onOpenLightbox: (index: number) => void;
  onClose: () => void;
}

/**
 * Every snapshot of the meeting in a grid, with its time and the first words read
 * off it. The field filters by window title and by the text on screen, so "the
 * slide with the budget table" can be found without scrubbing. Click jumps the
 * transcript there; Space or double-click opens the lightbox; Esc closes.
 */
export function SnapshotGallery({ open, frames, activeIndex, onPick, onOpenLightbox, onClose }: SnapshotGalleryProps) {
  const ref = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const transition = useMotionTransition(fade);
  const shown = useMemo(() => filterFrames(frames, query), [frames, query]);
  const withText = useMemo(() => frames.filter((f) => f.text).length, [frames]);

  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const t = setTimeout(() => inputRef.current?.focus(), 0);
    return () => {
      clearTimeout(t);
      previous?.focus?.();
    };
  }, [open]);

  // Bring the snapshot at the playhead into view when the gallery opens.
  useEffect(() => {
    if (!open || activeIndex === null) return;
    const t = setTimeout(() => ref.current?.querySelector<HTMLElement>(`[data-pos="${activeIndex}"]`)?.scrollIntoView({ block: "center" }), 0);
    return () => clearTimeout(t);
  }, [open, activeIndex]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (query) setQuery("");
      else onClose();
    }
  };

  if (typeof document === "undefined") return null;
  return createPortal(
    <AnimatePresence>
      {open ? (
        <motion.div
          ref={ref}
          className={styles.layer}
          role="dialog"
          aria-modal="true"
          aria-label="Snapshots"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={transition}
          onKeyDown={onKeyDown}
        >
          <div className={styles.top}>
            <IconButton icon="xmark" label="Close" onClick={onClose} />
            <TextField
              ref={inputRef}
              className={styles.search}
              value={query}
              onChange={setQuery}
              onClear={query ? () => setQuery("") : undefined}
              placeholder={withText > 0 ? "Search the text on screen" : "Search window titles"}
              label="Search snapshots"
            />
            <span className={[styles.count, "mt-tabular"].join(" ")}>
              {query ? `${shown.length} of ${frames.length}` : `${frames.length} snapshot${frames.length === 1 ? "" : "s"}`}
            </span>
          </div>
          {shown.length === 0 ? (
            <div className={styles.none} role="note">
              {frames.length === 0 ? "No screen was shared" : "No snapshot shows that"}
            </div>
          ) : (
            <div className={styles.grid} role="list">
              {shown.map(({ frame, pos, snippet }) => (
                <button
                  key={frame.index}
                  type="button"
                  role="listitem"
                  data-pos={pos}
                  className={[styles.card, pos === activeIndex ? styles.active : ""].join(" ")}
                  aria-label={`Snapshot at ${formatOffset(frame.offset_ms)}${frame.window_title ? `, ${frame.window_title}` : ""}`}
                  onClick={() => onPick(pos)}
                  onDoubleClick={() => onOpenLightbox(pos)}
                  onKeyDown={(e) => {
                    if (e.key === " ") {
                      e.preventDefault();
                      e.stopPropagation();
                      onOpenLightbox(pos);
                    }
                  }}
                >
                  <img className={styles.img} src={assetUrl(frame.thumb_path)} alt="" loading="lazy" decoding="async" draggable={false} />
                  <span className={styles.meta}>
                    <span className="mt-tabular">{formatOffset(frame.offset_ms)}</span>
                    {frame.window_title ? <span className={[styles.title, "mt-truncate"].join(" ")}>{frame.window_title}</span> : null}
                  </span>
                  {snippet ? <span className={styles.snippet}>{snippet}</span> : null}
                </button>
              ))}
            </div>
          )}
        </motion.div>
      ) : null}
    </AnimatePresence>,
    document.body,
  );
}
