/**
 * Settings window (UI-SPEC §2.9) — 720×520, System Settings style. Titlebar
 * strip, 180 px sidebar material with icon tiles, scrolling grouped canvas on
 * the right. The pane switch is the only animation here: a 150 ms crossfade.
 * Loaded with `?window=settings` (see lib/window.ts and App.tsx).
 */
import { AnimatePresence, motion } from "framer-motion";
import { useCallback, useState } from "react";
import { fade, useMotionTransition } from "../../motion";
import { useAppStore } from "../../state";
import { SettingsSidebar } from "./SettingsSidebar";
import styles from "./SettingsWindow.module.css";
import { paneFromLocation, panelId, tabId, type SettingsPane } from "./panes";
import { AboutPane } from "./panes/AboutPane";
import { ConnectPane } from "./panes/ConnectPane";
import { ExportPane } from "./panes/ExportPane";
import { LiveFeedPane } from "./panes/LiveFeedPane";
import { GeneralPane } from "./panes/GeneralPane";
import { PermissionsPane } from "./panes/PermissionsPane";
import { RecordingPane } from "./panes/RecordingPane";
import { StoragePane } from "./panes/StoragePane";
import { TranscriptionPane } from "./panes/TranscriptionPane";
import { VocabularyPane } from "./panes/VocabularyPane";

function PaneBody({ pane, onPane }: { pane: SettingsPane; onPane: (p: SettingsPane) => void }) {
  switch (pane) {
    case "general":
      return <GeneralPane />;
    case "recording":
      return <RecordingPane />;
    case "transcription":
      return <TranscriptionPane />;
    case "vocabulary":
      return <VocabularyPane />;
    case "export":
      return <ExportPane />;
    case "storage":
      return <StoragePane />;
    case "permissions":
      return <PermissionsPane />;
    case "connect":
      return <ConnectPane />;
    case "live":
      return <LiveFeedPane />;
    case "about":
      return <AboutPane onPane={onPane} />;
  }
}

export function SettingsWindow() {
  const [pane, setPane] = useState<SettingsPane>(paneFromLocation);
  const settings = useAppStore((s) => s.settings);
  const windowKey = useAppStore((s) => s.windowKey);
  const transition = useMotionTransition(fade);
  const onPane = useCallback((p: SettingsPane) => setPane(p), []);

  return (
    <div className={[styles.window, windowKey ? "" : styles.inactive].join(" ")}>
      <header className={styles.titlebar} data-tauri-drag-region>
        <span className={styles.lights} aria-hidden>
          <span className={[styles.light, styles.close].join(" ")} />
          <span className={[styles.light, styles.minimize].join(" ")} />
          <span className={[styles.light, styles.zoom].join(" ")} />
        </span>
        <h1 className={styles.title}>Settings</h1>
      </header>
      <div className={styles.body}>
        <SettingsSidebar pane={pane} onPane={onPane} windowKey={windowKey} />
        <main className={styles.content}>
          <AnimatePresence mode="wait" initial={false}>
            <motion.div
              key={pane}
              id={panelId(pane)}
              role="tabpanel"
              aria-labelledby={tabId(pane)}
              className={styles.canvas}
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={transition}
            >
              {settings ? <PaneBody pane={pane} onPane={onPane} /> : null}
            </motion.div>
          </AnimatePresence>
        </main>
      </div>
    </div>
  );
}

export default SettingsWindow;
