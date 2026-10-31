import { AnimatePresence, motion } from "framer-motion";
import { cloneElement, useEffect, useState, type ReactElement, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { fade } from "../../motion";
import styles from "./Tooltip.module.css";

export interface TooltipProps {
  content: ReactNode;
  /** The single child receives pointer handlers. It should also carry `aria-label` when icon-only. */
  children: ReactElement<Record<string, unknown>>;
  delayMs?: number;
}

type PointerHandler = (e: React.PointerEvent) => void;

/**
 * NSToolTip: appears after a short delay below the hovered element, 11 px,
 * window background with a hairline. Does not replace `title`/`aria-label`
 * (UI-SPEC §9 wants both on icon-only buttons); use it for custom hover info
 * such as the scrubber's mm:ss.
 */
export function Tooltip({ content, children, delayMs = 500 }: TooltipProps) {
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  // The rect the tooltip was shown for; visible only while it is the current anchor.
  const [shownFor, setShownFor] = useState<DOMRect | null>(null);

  // The delay lives in an effect keyed on the hovered rect: leaving cancels it, no refs needed.
  useEffect(() => {
    if (!anchor) return;
    const id = setTimeout(() => setShownFor(anchor), delayMs);
    return () => clearTimeout(id);
  }, [anchor, delayMs]);

  const forward = (name: string): PointerHandler | undefined => children.props[name] as PointerHandler | undefined;
  const child = cloneElement(children, {
    onPointerEnter: (e: React.PointerEvent) => {
      setAnchor((e.currentTarget as HTMLElement).getBoundingClientRect());
      forward("onPointerEnter")?.(e);
    },
    onPointerLeave: (e: React.PointerEvent) => {
      setAnchor(null);
      forward("onPointerLeave")?.(e);
    },
    onPointerDown: (e: React.PointerEvent) => {
      setAnchor(null);
      forward("onPointerDown")?.(e);
    },
  });

  const pos = anchor && shownFor === anchor ? { x: anchor.left + anchor.width / 2, y: anchor.bottom + 6 } : null;
  return (
    <>
      {child}
      {typeof document !== "undefined"
        ? createPortal(
            <AnimatePresence>
              {pos ? (
                <motion.div
                  role="tooltip"
                  className={styles.tip}
                  style={{ left: pos.x, top: pos.y, transform: "translateX(-50%)" }}
                  initial={{ opacity: 0 }}
                  animate={{ opacity: 1 }}
                  exit={{ opacity: 0 }}
                  transition={fade}
                >
                  {content}
                </motion.div>
              ) : null}
            </AnimatePresence>,
            document.body,
          )
        : null}
    </>
  );
}
