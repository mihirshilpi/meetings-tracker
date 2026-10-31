import { AnimatePresence, motion } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { fade, spring, useMotionTransition, useReducedMotion } from "../../motion";
import { Material } from "./Material";
import styles from "./PopoverSurface.module.css";

export type PopoverPlacement = "bottom" | "top" | "right" | "left";

export interface PopoverSurfaceProps {
  anchorEl: HTMLElement | null;
  open: boolean;
  onClose: () => void;
  width?: number;
  placement?: PopoverPlacement;
  /** 8 px gap from the anchor by default. */
  offset?: number;
  /** Frame-preview popovers use a 120 ms fade only, no scale. */
  fadeOnly?: boolean;
  /** Hover popovers don't take focus or trap pointer events behind them. */
  passive?: boolean;
  label?: string;
  /** Remove the 12 px inner padding (image previews). */
  bare?: boolean;
  children: ReactNode;
}

interface Position {
  left: number;
  top: number;
  origin: string;
}

function computePosition(anchor: DOMRect, size: { width: number; height: number }, placement: PopoverPlacement, offset: number): Position {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const margin = 8;
  let left = 0;
  let top = 0;
  let origin = "top center";
  switch (placement) {
    case "bottom":
      left = anchor.left + anchor.width / 2 - size.width / 2;
      top = anchor.bottom + offset;
      origin = "top center";
      break;
    case "top":
      left = anchor.left + anchor.width / 2 - size.width / 2;
      top = anchor.top - offset - size.height;
      origin = "bottom center";
      break;
    case "right":
      left = anchor.right + offset;
      top = anchor.top + anchor.height / 2 - size.height / 2;
      origin = "left center";
      break;
    case "left":
      left = anchor.left - offset - size.width;
      top = anchor.top + anchor.height / 2 - size.height / 2;
      origin = "right center";
      break;
  }
  if (placement === "bottom" && top + size.height > vh - margin) {
    top = anchor.top - offset - size.height;
    origin = "bottom center";
  }
  left = Math.max(margin, Math.min(left, vw - margin - size.width));
  top = Math.max(margin, Math.min(top, vh - margin - size.height));
  return { left, top, origin };
}

/**
 * Arrow-less Sonoma popover (UI-SPEC §2.5, §5): `--material-popover`,
 * `--r-group`, `--shadow-popover`, scale 0.96 → 1 from the anchor with
 * `spring.ui`, exit `fade`. Esc and outside click close; focus returns to the
 * anchor. Rendered in a portal so it can escape column overflow.
 */
export function PopoverSurface({
  anchorEl,
  open,
  onClose,
  width = 280,
  placement = "bottom",
  offset = 8,
  fadeOnly = false,
  passive = false,
  label,
  bare = false,
  children,
}: PopoverSurfaceProps) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<Position | null>(null);
  const reduced = useReducedMotion();
  const transition = useMotionTransition(fadeOnly ? { duration: 0.12 } : spring.ui);

  const reposition = useCallback(() => {
    if (!anchorEl || !ref.current) return;
    const size = { width: ref.current.offsetWidth || width, height: ref.current.offsetHeight };
    setPos(computePosition(anchorEl.getBoundingClientRect(), size, placement, offset));
  }, [anchorEl, placement, offset, width]);

  useLayoutEffect(() => {
    if (!open) return;
    reposition();
    const ro = new ResizeObserver(reposition);
    if (ref.current) ro.observe(ref.current);
    window.addEventListener("resize", reposition);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", reposition);
    };
  }, [open, reposition]);

  useEffect(() => {
    if (!open || passive) return;
    const previouslyFocused = document.activeElement as HTMLElement | null;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    const onPointer = (e: PointerEvent) => {
      const t = e.target as Node;
      if (ref.current?.contains(t) || anchorEl?.contains(t)) return;
      onClose();
    };
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("pointerdown", onPointer, true);
    const focusTimer = setTimeout(() => {
      const first = ref.current?.querySelector<HTMLElement>("input, button, [tabindex]:not([tabindex='-1'])");
      (first ?? ref.current)?.focus();
    }, 0);
    return () => {
      clearTimeout(focusTimer);
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("pointerdown", onPointer, true);
      (anchorEl ?? previouslyFocused)?.focus?.();
    };
  }, [open, passive, onClose, anchorEl]);

  if (typeof document === "undefined") return null;
  return createPortal(
    <AnimatePresence>
      {open && anchorEl ? (
        <div className={styles.layer}>
          <motion.div
            ref={ref}
            role={passive ? "tooltip" : "dialog"}
            aria-label={label}
            tabIndex={-1}
            className={[styles.surface, bare ? styles.frame : ""].join(" ")}
            style={{ width, left: pos?.left ?? 0, top: pos?.top ?? 0, transformOrigin: pos?.origin ?? "top center", visibility: pos ? "visible" : "hidden" }}
            initial={fadeOnly || reduced ? { opacity: 0 } : { opacity: 0, scale: 0.96 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, transition: fade }}
            transition={transition}
          >
            <Material kind="popover" style={{ position: "absolute", inset: 0, zIndex: -1 }} aria-hidden />
            {children}
          </motion.div>
        </div>
      ) : null}
    </AnimatePresence>,
    document.body,
  );
}
