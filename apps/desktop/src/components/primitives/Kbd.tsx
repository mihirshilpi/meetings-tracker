import { formatShortcut } from "../../lib/format";
import styles from "./Kbd.module.css";

export interface KbdProps {
  /** Shortcut as macOS writes it, e.g. "⌃⌥⌘R" or "⌘," — or a Tauri accelerator like "Control+Alt+Super+R". */
  keys: string;
  /** Draw a key cap (settings "Record shortcut" row). Menu-style plain glyphs by default. */
  boxed?: boolean;
  className?: string;
}

/** Keyboard shortcut label. */
export function Kbd({ keys, boxed, className }: KbdProps) {
  return (
    <kbd className={[styles.kbd, boxed ? styles.boxed : "", className ?? ""].join(" ")} aria-label={`Shortcut ${formatShortcut(keys)}`}>
      {formatShortcut(keys)}
    </kbd>
  );
}
