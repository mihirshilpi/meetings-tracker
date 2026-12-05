import type { MouseEvent } from "react";
import { IconTile } from "../../components/primitives";
import type { TileTint } from "../../components/primitives";
import type { IconName } from "../../icons";
import styles from "./SidebarRow.module.css";

export interface SidebarRowProps {
  id: string;
  icon: IconName;
  tint: TileTint | string;
  label: string;
  selected: boolean;
  /** Key window: accent fill + accent text; otherwise grey fill + primary label. */
  windowKey: boolean;
  onSelect: () => void;
  /** Trailing number (meetings in a group); hidden at zero. */
  count?: number;
  onDoubleClick?: () => void;
  onContextMenu?: (e: MouseEvent<HTMLDivElement>) => void;
  /** The row a context menu is open for gets the accent outline, like the meeting list. */
  menuTarget?: boolean;
}

/** 28 px source-list row: 20 px icon tile, 13 px label, 6 px selection radius. Selection appears without sliding. */
export function SidebarRow({ id, icon, tint, label, selected, windowKey, onSelect, count, onDoubleClick, onContextMenu, menuTarget }: SidebarRowProps) {
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      className={[styles.row, selected ? styles.selected : "", selected && windowKey ? styles.key : "", menuTarget ? styles.menuTarget : ""].join(" ")}
      onClick={onSelect}
      onDoubleClick={onDoubleClick}
      onContextMenu={onContextMenu}
    >
      <IconTile name={icon} tint={tint} />
      <span className={[styles.label, "mt-truncate"].join(" ")}>{label}</span>
      {count ? <span className={styles.count}>{count}</span> : null}
    </div>
  );
}
