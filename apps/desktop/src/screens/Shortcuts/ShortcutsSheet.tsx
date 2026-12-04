/**
 * Keyboard Shortcuts sheet (⌘/): every chord the main window answers to, in one place.
 * The list mirrors the handlers in App.tsx, MeetingList and MeetingDetail; keep them in step.
 */
import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useRef } from "react";
import { Button, Kbd, Material } from "../../components/primitives";
import { fade, useMotionTransition } from "../../motion";
import { useSettings } from "../../state";
import styles from "./ShortcutsSheet.module.css";

interface Shortcut {
  keys: string[];
  label: string;
}
interface Group {
  title: string;
  items: Shortcut[];
}

function groupsFor(recordShortcut: string): Group[] {
  return [
    {
      title: "Recording",
      items: [
        { keys: ["⌘N"], label: "Record now" },
        { keys: ["⌘."], label: "Stop recording" },
        { keys: [recordShortcut], label: "Start or stop from any app" },
      ],
    },
    {
      title: "Library",
      items: [
        { keys: ["⌘F"], label: "Search" },
        { keys: ["⌘G", "⇧⌘G"], label: "Next or previous result" },
        { keys: ["↑", "↓"], label: "Previous or next meeting" },
        { keys: ["⌘1", "⌘2", "⌘3"], label: "Switch library view" },
        { keys: ["⌥⌘S"], label: "Show or hide the sidebar" },
        { keys: ["⌃⌥⌘M"], label: "Open the window from any app" },
      ],
    },
    {
      title: "Meeting",
      items: [
        { keys: ["⌘L"], label: "Rename" },
        { keys: ["⌘E"], label: "Export as Markdown" },
        { keys: ["⇧⌘C"], label: "Copy for Claude" },
        { keys: ["⇧⌘R"], label: "Reveal in Finder" },
        { keys: ["⌘⌫"], label: "Delete" },
      ],
    },
    {
      title: "Transcript",
      items: [
        { keys: ["[", "]"], label: "Previous or next snapshot" },
        { keys: ["⌥↑", "⌥↓"], label: "Previous or next speaker" },
        { keys: ["Home", "End"], label: "Start or end of the meeting" },
        { keys: ["⌘C"], label: "Copy the selected lines" },
      ],
    },
    {
      title: "App",
      items: [
        { keys: ["⌘,"], label: "Settings" },
        { keys: ["⌘/"], label: "Keyboard shortcuts" },
      ],
    },
  ];
}

export interface ShortcutsSheetProps {
  open: boolean;
  onClose: () => void;
}

export function ShortcutsSheet({ open, onClose }: ShortcutsSheetProps) {
  const settings = useSettings();
  const transition = useMotionTransition(fade);
  const panelRef = useRef<HTMLDivElement>(null);

  // Focus moves into the sheet and returns to where it was; Esc closes. Other chords are swallowed while it is open.
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const t = window.setTimeout(() => panelRef.current?.focus(), 0);
    const onKey = (e: KeyboardEvent) => {
      // ⌘/ does not close: the Help menu item shares the chord and would open the sheet again.
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      } else if (e.key !== "Tab" && e.key !== "Enter" && e.key !== " ") {
        if (e.metaKey && e.key === "/") e.preventDefault();
        e.stopPropagation();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.clearTimeout(t);
      window.removeEventListener("keydown", onKey, true);
      previous?.focus?.();
    };
  }, [open, onClose]);

  const groups = groupsFor(settings?.record_shortcut ?? "Control+Alt+Super+R");
  const columns = [groups.slice(0, 2), groups.slice(2)];

  return (
    <AnimatePresence>
      {open ? (
        <motion.div className={styles.scrim} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition} onMouseDown={onClose}>
          <div
            ref={panelRef}
            className={styles.frame}
            role="dialog"
            aria-modal="true"
            aria-labelledby="mt-shortcuts-title"
            tabIndex={-1}
            onMouseDown={(e) => e.stopPropagation()}
          >
          <Material kind="popover" className={styles.sheet}>
            <h2 id="mt-shortcuts-title" className={styles.title}>
              Keyboard Shortcuts
            </h2>
            <div className={styles.columns}>
              {columns.map((column, c) => (
                <div key={c} className={styles.column}>
                  {column.map((group) => (
                    <section key={group.title} className={styles.group}>
                      <h3 className={styles.groupTitle}>{group.title}</h3>
                      <dl className={styles.list}>
                        {group.items.map((item) => (
                          <div key={item.label} className={styles.row}>
                            <dt className={styles.label}>{item.label}</dt>
                            <dd className={styles.keys}>
                              {item.keys.map((k) => (
                                <Kbd key={k} keys={k} boxed className={styles.key} />
                              ))}
                            </dd>
                          </div>
                        ))}
                      </dl>
                    </section>
                  ))}
                </div>
              ))}
            </div>
            <div className={styles.footer}>
              <Button kind="default" onClick={onClose}>
                Done
              </Button>
            </div>
          </Material>
          </div>
        </motion.div>
      ) : null}
    </AnimatePresence>
  );
}
