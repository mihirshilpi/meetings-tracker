import { useEffect, useRef, useState } from "react";
import { PopoverSurface } from "../../components/primitives";
import styles from "./MenuPopover.module.css";

export interface MenuItem {
  id: string;
  label: string;
  shortcut?: string;
  destructive?: boolean;
  disabled?: boolean;
  separatorBefore?: boolean;
}

export interface MenuPopoverProps {
  anchorEl: HTMLElement | null;
  open: boolean;
  onClose: () => void;
  items: MenuItem[];
  onPick: (id: string) => void;
  label: string;
}

/**
 * An NSMenu drawn in the popover material for the ⤓ and ⋯ toolbar buttons:
 * 22 px rows, 13 px text, accent highlight, hairline separators, arrow keys.
 */
export function MenuPopover({ anchorEl, open, onClose, items, onPick, label }: MenuPopoverProps) {
  return (
    <PopoverSurface anchorEl={anchorEl} open={open} onClose={onClose} width={236} placement="bottom" offset={4} bare label={label}>
      <MenuList items={items} onPick={onPick} onClose={onClose} label={label} />
    </PopoverSurface>
  );
}

/** Mounted only while the popover is open, so the active row resets on each open. */
function MenuList({ items, onPick, onClose, label }: Pick<MenuPopoverProps, "items" | "onPick" | "onClose" | "label">) {
  const [active, setActive] = useState<number>(-1);
  const listRef = useRef<HTMLDivElement>(null);
  const enabled = items.map((it, i) => (it.disabled ? -1 : i)).filter((i) => i >= 0);

  useEffect(() => {
    const t = setTimeout(() => listRef.current?.focus(), 0);
    return () => clearTimeout(t);
  }, []);

  const move = (delta: number) => {
    if (enabled.length === 0) return;
    const pos = enabled.indexOf(active);
    const next = pos < 0 ? (delta > 0 ? 0 : enabled.length - 1) : (pos + delta + enabled.length) % enabled.length;
    setActive(enabled[next] as number);
  };

  const pick = (it: MenuItem) => {
    if (it.disabled) return;
    onClose();
    onPick(it.id);
  };

  const onKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      move(1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      move(-1);
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      const it = items[active];
      if (it) pick(it);
    } else if (e.key === "Home") {
      setActive(enabled[0] ?? -1);
    } else if (e.key === "End") {
      setActive(enabled[enabled.length - 1] ?? -1);
    }
  };

  return (
    <div ref={listRef} role="menu" aria-label={label} tabIndex={-1} className={styles.menu} onKeyDown={onKey} onPointerLeave={() => setActive(-1)}>
      {items.map((it, i) => (
        <div key={it.id} className={styles.itemWrap}>
          {it.separatorBefore ? <div className={styles.separator} role="separator" /> : null}
          <button
            type="button"
            role="menuitem"
            aria-disabled={it.disabled || undefined}
            disabled={it.disabled}
            tabIndex={-1}
            className={[styles.item, i === active ? styles.active : "", it.destructive ? styles.destructive : ""].join(" ")}
            onPointerEnter={() => !it.disabled && setActive(i)}
            onClick={() => pick(it)}
          >
            <span className="mt-truncate">{it.label}</span>
            {it.shortcut ? <span className={styles.shortcut}>{it.shortcut}</span> : null}
          </button>
        </div>
      ))}
    </div>
  );
}
