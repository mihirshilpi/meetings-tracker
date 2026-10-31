import { AnimatePresence, motion } from "framer-motion";
import { Button, Row } from "../../components/primitives";
import { fade } from "../../motion";
import styles from "./Onboarding.module.css";

/** Green stroked check whose `stroke-dashoffset` draws in over 320 ms ease-out (UI-SPEC §5). */
export function DrawnCheck() {
  return (
    <svg className={styles.check} width={12} height={12} viewBox="0 0 12 12" aria-hidden focusable="false">
      <path className={styles.checkPath} d="M2.25 6.5 L4.9 9.1 L9.9 3.4" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** "Granted ✓" / "Installed ✓": the text, then the drawn check. */
export function StatusCheck({ children }: { children: string }) {
  return (
    <span className={styles.granted}>
      {children}
      <DrawnCheck />
    </span>
  );
}

export interface PermissionRowProps {
  label: string;
  granted: boolean;
  /** Screen Recording only: TCC says granted but CGPreflight disagrees until the app relaunches. */
  needsRelaunch?: boolean;
  actionLabel: "Allow Access" | "Open System Settings";
  onAction: () => void;
  onRelaunch?: () => void;
}

/**
 * One permission in an inset group: label at the left, at the right the action
 * button, "Granted ✓", or "Granted · relaunch needed  [ Relaunch ]". The three
 * states crossfade with `fade` (AnimatePresence mode="wait").
 */
export function PermissionRow({ label, granted, needsRelaunch = false, actionLabel, onAction, onRelaunch }: PermissionRowProps) {
  const state = granted ? (needsRelaunch ? "relaunch" : "granted") : "action";
  return (
    <Row
      className={styles.rowLabel}
      label={label}
      control={
        <span className={styles.statusSlot}>
          <AnimatePresence mode="wait" initial={false}>
            {state === "action" ? (
              <motion.span key="action" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
                <Button kind="standard" size="large" onClick={onAction}>
                  {actionLabel}
                </Button>
              </motion.span>
            ) : state === "relaunch" ? (
              <motion.span key="relaunch" className={styles.relaunch} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
                <span className={styles.relaunchText}>Granted · relaunch needed</span>
                <Button kind="standard" size="large" onClick={onRelaunch}>
                  Relaunch
                </Button>
              </motion.span>
            ) : (
              <motion.span key="granted" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
                <StatusCheck>Granted</StatusCheck>
              </motion.span>
            )}
          </AnimatePresence>
        </span>
      }
    />
  );
}
