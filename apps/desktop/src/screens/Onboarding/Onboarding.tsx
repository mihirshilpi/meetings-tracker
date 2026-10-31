/**
 * First-run onboarding window (UI-SPEC §2.10): 560×440, six pages, one idea
 * per page. Loaded with `?window=onboarding`; Settings can open it again.
 *
 * Welcome · Microphone · Screen Recording · Accessibility · Speech model · Done.
 * Pages slide horizontally with `spring.layout` + `fade` (a 150 ms fade under
 * reduced motion). Permission pages re-poll `get_permissions` every 2 s and on
 * window focus. The Done page marks `onboarding_complete` and returns to the app.
 */
import { AnimatePresence, motion, type Transition } from "framer-motion";
import { useCallback, useEffect, useRef, useState } from "react";
import { Button, Tooltip, VisuallyHidden } from "../../components/primitives";
import { closeOnboarding } from "../../lib/window";
import { fade, reducedFade, spring, useReducedMotion } from "../../motion";
import { useAppActions, usePermissions } from "../../state";
import styles from "./Onboarding.module.css";
import { PageDots } from "./PageDots";
import { AccessibilityPage, DonePage, MicrophonePage, ModelsPage, ScreenRecordingPage, WelcomePage } from "./pages";
import { useModels } from "./useModels";
import { useTestRecording } from "./useTestRecording";

const PAGES = ["welcome", "microphone", "screen", "accessibility", "models", "done"] as const;
type PageId = (typeof PAGES)[number];
const PAGE_NAMES: Record<PageId, string> = {
  welcome: "Welcome",
  microphone: "Microphone",
  screen: "Screen Recording",
  accessibility: "Accessibility",
  models: "Speech model",
  done: "You're set",
};

const SLIDE = 40;
const pageVariants = {
  enter: (dir: number) => ({ x: dir >= 0 ? SLIDE : -SLIDE, opacity: 0 }),
  center: { x: 0, opacity: 1 },
  exit: (dir: number) => ({ x: dir >= 0 ? -SLIDE : SLIDE, opacity: 0 }),
};
const slideTransition: Transition = { x: spring.layout, opacity: fade };

/** Re-polls `get_permissions` every 2 s and on window focus while `active`. */
function usePermissionPolling(active: boolean) {
  const actions = useAppActions();
  useEffect(() => {
    if (!active) return;
    void actions.refreshPermissions();
    const timer = setInterval(() => void actions.refreshPermissions(), 2000);
    const onFocus = () => void actions.refreshPermissions();
    window.addEventListener("focus", onFocus);
    return () => {
      clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  }, [active, actions]);
}

export function Onboarding() {
  const [index, setIndex] = useState(0);
  const [direction, setDirection] = useState(1);
  const reduced = useReducedMotion();
  const permissions = usePermissions();
  const actions = useAppActions();
  const models = useModels();
  const test = useTestRecording();
  const titleRef = useRef<HTMLHeadingElement | null>(null);
  const page = PAGES[index] as PageId;
  const isPermissionPage = page === "microphone" || page === "screen" || page === "accessibility";

  usePermissionPolling(isPermissionPage);

  const go = useCallback(
    (next: number) => {
      const clamped = Math.max(0, Math.min(PAGES.length - 1, next));
      setDirection(clamped >= index ? 1 : -1);
      setIndex(clamped);
    },
    [index],
  );
  const next = useCallback(() => go(index + 1), [go, index]);
  const back = useCallback(() => go(index - 1), [go, index]);

  // Reaching "You're set" completes onboarding (UI-SPEC §10.4 `onboarding_complete`).
  const completed = useRef(false);
  useEffect(() => {
    if (page !== "done" || completed.current) return;
    completed.current = true;
    void actions.updateSettings({ onboarding_complete: true });
  }, [page, actions]);

  // Move VoiceOver focus to the new page's title.
  useEffect(() => {
    titleRef.current?.focus({ preventScroll: true });
  }, [index]);

  const continueEnabled = page !== "models" || models.engineInstalled;

  // Return activates the default button, as in Setup Assistant.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Enter" || e.metaKey || e.altKey || e.ctrlKey || e.shiftKey) return;
      const target = e.target as HTMLElement | null;
      if (target && target.closest("button, a, input, textarea, select")) return;
      e.preventDefault();
      if (page === "done") closeOnboarding();
      else if (continueEnabled) next();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [page, continueEnabled, next]);

  const granted =
    page === "microphone" ? (permissions?.microphone ?? false)
    : page === "screen" ? (permissions?.screen ?? false)
    : page === "accessibility" ? (permissions?.accessibility ?? false)
    : false;
  const showSkip = isPermissionPage && !granted;
  const showBack = index > 0 && page !== "done";

  const continueButton = (
    <Button kind="default" size="large" disabled={!continueEnabled} onClick={next}>
      Continue
    </Button>
  );

  return (
    <div className={styles.window}>
      <div className={styles.dragStrip} data-tauri-drag-region />
      <VisuallyHidden role="status" aria-live="polite">
        {`Step ${index + 1} of ${PAGES.length}: ${PAGE_NAMES[page]}`}
      </VisuallyHidden>
      <div className={styles.stage}>
        <AnimatePresence initial={false} custom={direction}>
          <motion.section
            key={page}
            className={styles.page}
            custom={direction}
            variants={pageVariants}
            initial="enter"
            animate="center"
            exit="exit"
            transition={reduced ? reducedFade : slideTransition}
            aria-label={`${PAGE_NAMES[page]}, step ${index + 1} of ${PAGES.length}`}
          >
            {page === "welcome" ? <WelcomePage titleRef={titleRef} /> : null}
            {page === "microphone" ? <MicrophonePage permissions={permissions} onRequested={() => void actions.refreshPermissions()} titleRef={titleRef} /> : null}
            {page === "screen" ? <ScreenRecordingPage permissions={permissions} titleRef={titleRef} /> : null}
            {page === "accessibility" ? <AccessibilityPage permissions={permissions} titleRef={titleRef} /> : null}
            {page === "models" ? <ModelsPage models={models} titleRef={titleRef} /> : null}
            {page === "done" ? <DonePage test={test} titleRef={titleRef} /> : null}
          </motion.section>
        </AnimatePresence>
      </div>
      <footer className={styles.footer}>
        <div className={styles.footerSide}>
          {showSkip ? (
            <Button kind="plain" className={styles.skip} onClick={next}>
              Skip for now
            </Button>
          ) : null}
        </div>
        <PageDots count={PAGES.length} index={index} />
        <div className={[styles.footerSide, styles.footerRight].join(" ")}>
          {showBack ? (
            <Button kind="standard" size="large" onClick={back}>
              Back
            </Button>
          ) : null}
          {page === "done" ? (
            <Button kind="default" size="large" disabled={test.phase === "recording"} onClick={closeOnboarding}>
              Open Meetings Tracker
            </Button>
          ) : continueEnabled ? (
            continueButton
          ) : (
            <Tooltip content="Install a speech model to continue">
              <span className={styles.continueWrap}>{continueButton}</span>
            </Tooltip>
          )}
        </div>
      </footer>
    </div>
  );
}

export default Onboarding;
