import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { Material } from "../../components/primitives";
import { Icon } from "../../icons";
import { fade, instant, useReducedMotion } from "../../motion";
import styles from "./ContextMenu.module.css";

export type ContextMenuItem =
  | { kind: "separator" }
  /** A small grey caption above a run of items ("Group"). */
  | { kind: "header"; label: string }
  /** `checked` reserves the leading column for every item and draws a ✓ in this one (NSMenu state column). */
  | { kind?: "item"; label: string; onSelect: () => void; disabled?: boolean; checked?: boolean; id?: string };

export interface ContextMenuProps {
  open: boolean;
  /** Pointer position in viewport pixels. */
  x: number;
  y: number;
  items: ContextMenuItem[];
  onClose: () => void;
  label?: string;
}

/**
 * NSMenu look-alike for the list row context menu (UI-SPEC §6): popover
 * material, 10 px radius, 22 px items, accent fill with white text on hover,
 * full keyboard operation. Like AppKit it appears instantly and fades out.
 * Rendered in a portal; Esc, outside click and window blur close it.
 */
export function ContextMenu({ open, x, y, items, onClose, label = "Meeting actions" }: ContextMenuProps) {
  if (typeof document === "undefined") return null;
  return createPortal(
    <AnimatePresence>{open ? <MenuPanel key="menu" x={x} y={y} items={items} onClose={onClose} label={label} /> : null}</AnimatePresence>,
    document.body,
  );
}

interface MenuPanelProps {
  x: number;
  y: number;
  items: ContextMenuItem[];
  onClose: () => void;
  label: string;
}

/** Mounted once per opening, so the highlighted item starts fresh each time. */
function MenuPanel({ x, y, items, onClose, label }: MenuPanelProps) {
  const ref = useRef<HTMLDivElement>(null);
  const [active, setActive] = useState<number>(-1);
  const reduced = useReducedMotion();
  const selectable = items.map((it, i) => (it.kind === "separator" || it.kind === "header" || it.disabled ? -1 : i)).filter((i) => i >= 0);
  const hasChecks = items.some((it) => it.kind !== "separator" && it.kind !== "header" && it.checked !== undefined);

  // Keep the menu inside the window: flip left/up when it would overflow. Applied to the DOM before paint.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const margin = 8;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const left = x + w > window.innerWidth - margin ? Math.max(margin, x - w) : x;
    const top = y + h > window.innerHeight - margin ? Math.max(margin, y - h) : y;
    el.style.left = `${left}px`;
    el.style.top = `${top}px`;
    el.style.visibility = "visible";
    el.focus({ preventScroll: true });
  }, [x, y]);

  useEffect(() => {
    const onPointer = (e: PointerEvent) => {
      if (ref.current?.contains(e.target as Node)) return;
      onClose();
    };
    const onBlur = () => onClose();
    document.addEventListener("pointerdown", onPointer, true);
    window.addEventListener("blur", onBlur);
    window.addEventListener("resize", onClose);
    return () => {
      document.removeEventListener("pointerdown", onPointer, true);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  const activate = (i: number) => {
    const item = items[i];
    if (!item || item.kind === "separator" || item.kind === "header" || item.disabled) return;
    onClose();
    item.onSelect();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (selectable.length === 0) return;
      const pos = selectable.indexOf(active);
      const nextPos = e.key === "ArrowDown" ? (pos + 1) % selectable.length : (pos - 1 + selectable.length) % selectable.length;
      setActive(selectable[nextPos] ?? -1);
      return;
    }
    if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      setActive((e.key === "Home" ? selectable[0] : selectable[selectable.length - 1]) ?? -1);
      return;
    }
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (active >= 0) activate(active);
    }
  };

  return (
    <div className={styles.layer}>
      <motion.div
        ref={ref}
        role="menu"
        aria-label={label}
        tabIndex={-1}
        className={styles.menu}
        style={{ left: x, top: y, visibility: "hidden" }}
        initial={false}
        animate={{ opacity: 1 }}
        exit={{ opacity: 0 }}
        transition={reduced ? instant : fade}
        onKeyDown={onKeyDown}
        onPointerLeave={() => setActive(-1)}
      >
        <Material kind="popover" className={styles.material} aria-hidden />
        {items.map((item, i) =>
          item.kind === "separator" ? (
            <div key={`sep-${i}`} role="separator" className={styles.separator} />
          ) : item.kind === "header" ? (
            <div key={`header-${i}`} role="presentation" className={styles.header}>
              {item.label}
            </div>
          ) : (
            <div
              key={item.id ?? item.label}
              role={item.checked === undefined ? "menuitem" : "menuitemradio"}
              aria-checked={item.checked}
              aria-disabled={item.disabled || undefined}
              className={[styles.item, i === active ? styles.active : "", item.disabled ? styles.disabled : ""].join(" ")}
              onPointerEnter={() => setActive(item.disabled ? -1 : i)}
              onPointerUp={() => activate(i)}
            >
              {hasChecks ? <span className={styles.check}>{item.checked ? <Icon name="checkmark" size={12} /> : null}</span> : null}
              <span className="mt-truncate">{item.label}</span>
            </div>
          ),
        )}
      </motion.div>
    </div>
  );
}
