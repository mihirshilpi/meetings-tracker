/**
 * Motion presets — UI-SPEC §5. Springs for things that move position or size,
 * short fades for things that appear in place, nothing for text changes.
 */
import { useReducedMotion as useFramerReducedMotion } from "framer-motion";
import { useEffect, useState } from "react";
import type { Transition } from "framer-motion";

export const spring = {
  ui: { type: "spring", stiffness: 400, damping: 30, mass: 1 }, // ≈ 300 ms settle
  layout: { type: "spring", stiffness: 170, damping: 26, mass: 1 }, // ≈ 550 ms settle
} as const satisfies Record<string, Transition>;

export const fade = { duration: 0.15, ease: [0.25, 0.1, 0.25, 1] } as const satisfies Transition;
export const fadeSlow = { duration: 0.2, ease: [0.25, 0.1, 0.25, 1] } as const satisfies Transition;
export const hover = "background-color 80ms linear"; // CSS, not framer

/** No motion at all: used while the pointer is dragging. */
export const instant = { duration: 0 } as const satisfies Transition;

/** Reduced-motion stand-in for any spring or slide: a 150 ms opacity fade. */
export const reducedFade = { duration: 0.15, ease: "linear" } as const satisfies Transition;

/** Common variant sets so screens do not re-declare them. */
export const variants = {
  fade: { initial: { opacity: 0 }, animate: { opacity: 1 }, exit: { opacity: 0 } },
  hudIn: { initial: { opacity: 0, y: -20 }, animate: { opacity: 1, y: 0 }, exit: { opacity: 0, y: -12 } },
  capsule: { initial: { opacity: 0, y: 8 }, animate: { opacity: 1, y: 0 }, exit: { opacity: 0 } },
  popover: { initial: { opacity: 0, scale: 0.96 }, animate: { opacity: 1, scale: 1 }, exit: { opacity: 0 } },
  thumbAppend: { initial: { opacity: 0, scale: 0.92 }, animate: { opacity: 1, scale: 1 } },
  rowInsert: { initial: { opacity: 0, height: 0 }, animate: { opacity: 1, height: "auto" }, exit: { opacity: 0, height: 0 } },
} as const;

/** Reads `data-reduce-motion` on <html> (mirrored from NSWorkspace); the attribute wins over the media query. */
export function readReduceMotionAttribute(): boolean | null {
  if (typeof document === "undefined") return null;
  const v = document.documentElement.dataset["reduceMotion"];
  if (v === "true") return true;
  if (v === "false") return false;
  return null;
}

/**
 * True when motion should be reduced. Combines framer's `useReducedMotion`
 * (media query via MotionConfig reducedMotion="user") with the html attribute.
 */
export function useReducedMotion(): boolean {
  const fromMedia = useFramerReducedMotion() ?? false;
  const [attr, setAttr] = useState<boolean | null>(() => readReduceMotionAttribute());
  useEffect(() => {
    if (typeof document === "undefined") return;
    const el = document.documentElement;
    const obs = new MutationObserver(() => setAttr(readReduceMotionAttribute()));
    obs.observe(el, { attributes: true, attributeFilter: ["data-reduce-motion"] });
    return () => obs.disconnect();
  }, []);
  return attr ?? fromMedia;
}

/**
 * Picks the transition for the current motion setting: the given spring (or
 * fade) normally, a 150 ms opacity fade under reduced motion, nothing while
 * `dragging`.
 */
export function useMotionTransition(normal: Transition, options?: { dragging?: boolean }): Transition {
  const reduced = useReducedMotion();
  if (options?.dragging) return instant;
  return reduced ? reducedFade : normal;
}

/** Non-hook variant for event handlers and imperative code. */
export function pickTransition(normal: Transition, reduced: boolean, dragging = false): Transition {
  if (dragging) return instant;
  return reduced ? reducedFade : normal;
}

/** `scrollTo` behaviour per §4: smooth within 4 thumbs (≈ 416 px), instant otherwise; instant under reduced motion. */
export function scrollBehaviourFor(distancePx: number, reduced: boolean): ScrollBehavior {
  if (reduced) return "instant";
  return Math.abs(distancePx) <= 416 ? "smooth" : "instant";
}
