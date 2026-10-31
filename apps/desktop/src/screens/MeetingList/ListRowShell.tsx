import { motion } from "framer-motion";
import { useContext, type MouseEvent, type PointerEvent, type ReactNode } from "react";
import { variants } from "../../motion";
import styles from "./ListRow.module.css";
import { RowMotionContext } from "./rowMotion";

export interface ListRowShellProps {
  id: string;
  selected: boolean;
  windowKey: boolean;
  /** Row is the target of an open context menu (Finder-style ring). */
  menuTarget?: boolean;
  label: string;
  onSelect?: () => void;
  onContextMenu?: (e: MouseEvent<HTMLDivElement>) => void;
  className?: string;
  children: ReactNode;
}

/**
 * 64 px `role="option"` frame shared by every list row. The outer `motion.div`
 * carries the insert/remove animation (height 0 → 64, opacity) and the inset
 * hairline; the inner row paints selection and hover. Selection happens on
 * mouse down, as NSTableView does.
 */
export function ListRowShell({ id, selected, windowKey, menuTarget = false, label, onSelect, onContextMenu, className, children }: ListRowShellProps) {
  const transition = useContext(RowMotionContext);
  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !onSelect) return;
    onSelect();
  };
  return (
    <motion.div className={styles.item} variants={variants.rowInsert} initial="initial" animate="animate" exit="exit" transition={transition}>
      <div
        id={id}
        role="option"
        aria-selected={selected}
        aria-label={label}
        className={[styles.row, selected ? styles.selected : "", selected && windowKey ? styles.key : "", menuTarget ? styles.menuTarget : "", className ?? ""].join(" ")}
        onPointerDown={onPointerDown}
        onContextMenu={onContextMenu}
      >
        {children}
      </div>
    </motion.div>
  );
}
