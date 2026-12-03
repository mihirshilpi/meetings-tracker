/**
 * HUD window (hud.html, UI-SPEC §2.7). One 360×76 non-activating panel driven by
 * `hud://show` / `hud://hide`; every button sends `hud_action`. No app store: the
 * window is separate and only needs the payload it was shown with.
 *
 * Preview: `/hud.html?variant=<name>` (see harness.ts).
 */
import { AnimatePresence, motion } from "framer-motion";
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { VisuallyHidden } from "../../components/primitives";
import { getAppearance, hudAction, keepRecording, subscribe, type Appearance, type HudAction, type HudShowEvent } from "../../ipc";
import { appearanceFromMedia, applyAppearance, watchMediaAppearance } from "../../lib/appearance";
import { useBackendEvent } from "../../state";
import { readHarness } from "./harness";
import { HudPanel } from "./HudPanel";
import styles from "./HudPanel.module.css";
import { contentFor, expiryAction, graceState, nextNonce, stateFromShow, ticks, type HudState } from "./hudModel";
import { usePanelVariants } from "./panelMotion";
import { useAutoDismiss } from "./useAutoDismiss";

/**
 * The HUD has no app store: mirror `get_appearance` + `system://appearance`
 * (accent, reduce motion / transparency) and the webview's media queries onto <html> here.
 */
function useHudAppearance(forcedTheme: "light" | "dark" | null): void {
  useEffect(() => {
    let current: Appearance = appearanceFromMedia();
    let alive = true;
    const set = (patch: Partial<Appearance>) => {
      current = { ...current, ...patch };
      // Preview with ?theme=: the query wins over this machine's own appearance.
      if (forcedTheme) current = { ...current, dark: forcedTheme === "dark" };
      applyAppearance(current);
    };
    void getAppearance()
      .then((a) => {
        if (alive) set(a);
      })
      .catch(() => undefined);
    const off = subscribe("system://appearance", set);
    const stopMedia = watchMediaAppearance(set);
    return () => {
      alive = false;
      off();
      stopMedia();
    };
  }, [forcedTheme]);
}

/** 1 s clock, subscribed only while a live number is on screen. */
function useNow(active: boolean): number {
  return useSyncExternalStore(
    (notify) => {
      if (!active) return () => undefined;
      const t = setInterval(notify, 1000);
      return () => clearInterval(t);
    },
    () => (active ? Math.floor(Date.now() / 1000) * 1000 : 0),
    () => 0,
  );
}

export function HudApp() {
  const harness = useMemo(() => readHarness(), []);
  useHudAppearance(harness?.theme ?? null);
  const [state, setState] = useState<HudState | null>(harness?.state ?? null);
  const [liveStartedAt, setLiveStartedAt] = useState<string | null>(harness?.liveStartedAt ?? null);
  const [diskFull, setDiskFull] = useState(false);
  const [hovered, setHovered] = useState(false);
  /** Nonce of the show an action has already been sent for; buttons disable until the next show. */
  const [actedNonce, setActedNonce] = useState<number | null>(null);

  const hide = useCallback(() => setState(null), []);

  /* ── Backend events ── */

  useBackendEvent("hud://show", (payload: HudShowEvent) => {
    setState(stateFromShow(payload, { diskFull }));
  });
  useBackendEvent("hud://hide", hide);
  useBackendEvent("recording://started", (e) => {
    setLiveStartedAt(e.started_at);
    setDiskFull(false);
  });
  useBackendEvent("recording://grace", (e) => {
    // A Problem panel outranks the grace notice; everything else gives way to it.
    setState((s) => (s?.kind === "problem" && !s.resolved ? s : graceState(e.ends_at, s?.meeting ?? null)));
  });
  useBackendEvent("recording://grace_cancelled", () => setState((s) => (s?.kind === "grace" ? null : s)));
  useBackendEvent("recording://finished", () => {
    setLiveStartedAt(null);
    setState((s) => (s?.kind === "grace" ? null : s));
  });
  useBackendEvent("problem://raised", (p) => {
    if (p.code === "disk_full") setDiskFull(true);
  });
  useBackendEvent("problem://cleared", ({ code }) => {
    // D → "Back to full recording" for 3 s, then out (UI-SPEC §2.7 D).
    setState((s) =>
      s?.kind === "problem" && !s.resolved && s.problem?.code === code
        ? { ...s, resolved: true, autoDismissMs: 3000, nonce: nextNonce() }
        : s,
    );
  });
  useBackendEvent("permission://changed", (e) => {
    // A′ becomes A with the timer reset the moment Screen Recording is granted.
    if (e.kind !== "screen" || !e.granted) return;
    setState((s) => (s?.kind === "blocked" ? { ...s, kind: "detected", autoDismissMs: 20_000, nonce: nextNonce() } : s));
  });

  /* ── Actions ── */

  const act = useCallback(
    (action: HudAction) => {
      if (!state) return;
      const { kind, nonce } = state;
      if (actedNonce === nonce && action !== "close") return;
      setActedNonce(nonce);

      if (harness) {
        // No backend: dismiss on anything but a Detected "Record" (which would crossfade to Recording).
        if (kind === "detected" && action === "primary") {
          setState({ ...state, kind: "recording", autoDismissMs: null, nonce: nextNonce() });
        } else {
          hide();
        }
        return;
      }

      if (kind === "grace") {
        // "Keep Recording" is the spec'd `keep_recording` command; close tells the backend to hide the panel.
        if (action === "primary") void keepRecording().catch((err: unknown) => console.warn("keep_recording failed", err));
        else void hudAction("grace", action).catch((err: unknown) => console.warn("hud_action failed", err));
        hide();
        return;
      }

      // Dismissals hide at once; a primary waits for the backend (Record → Recording crossfades in place).
      if (action !== "primary") hide();
      void hudAction(kind, action).catch((err: unknown) => {
        // Re-enable the buttons so the person can try again (e.g. Record rejected).
        setActedNonce((n) => (n === nonce ? null : n));
        console.warn("hud_action failed", err);
      });
    },
    [state, actedNonce, harness, hide],
  );

  /* ── Timers ── */

  useAutoDismiss(state?.autoDismissMs ?? null, state?.nonce ?? 0, hovered || Boolean(harness?.hover), () => {
    if (state) act(expiryAction(state.kind));
  });

  const now = useNow(ticks(state));
  // `now` is only read by the two ticking variants, for which the clock is subscribed.
  const content = state ? contentFor(state, now, liveStartedAt) : null;

  /* ── Keyboard: Return = primary, Esc = close ── */

  useEffect(() => {
    if (!content) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.repeat || e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.key === "Enter" && content.primary) {
        e.preventDefault();
        act(content.primary.action);
      } else if (e.key === "Escape") {
        e.preventDefault();
        act("close");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [content, act]);

  const panelVariants = usePanelVariants();
  const busy = state !== null && actedNonce === state.nonce;
  const contentKey = state ? `${state.kind}:${state.resolved ? "resolved" : "live"}:${state.partial ? "partial" : "full"}` : "";

  const panel = (
    <AnimatePresence>
      {state && content ? (
        <motion.div
          key="hud-panel"
          className={styles.panel}
          variants={panelVariants}
          initial="initial"
          animate="animate"
          exit="exit"
        >
          <HudPanel
            content={content}
            contentKey={contentKey}
            busy={busy}
            forceHover={harness?.hover}
            onAction={act}
            onHoverChange={setHovered}
          />
        </motion.div>
      ) : null}
    </AnimatePresence>
  );

  return (
    <>
      <VisuallyHidden role="status" aria-live="polite">
        {content?.announce ?? ""}
      </VisuallyHidden>
      {harness ? <div className={[styles.stage, harness.backdrop ? "" : styles.stageBare].join(" ")}>{panel}</div> : panel}
    </>
  );
}

export default HudApp;
