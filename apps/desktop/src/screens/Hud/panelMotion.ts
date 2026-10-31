import type { Variants } from "framer-motion";
import { fade, spring, useReducedMotion, variants as motionVariants } from "../../motion";

const reducedFade = { duration: 0.15, ease: "linear" } as const;

/**
 * Panel show/hide motion (UI-SPEC §5): y −20 → 0 with `spring.ui` and a fade in;
 * fade-only exit to y −12 (no spring on exit). Under reduced motion both become
 * a 150 ms opacity fade.
 */
export function usePanelVariants(): Variants {
  const reduced = useReducedMotion();
  if (reduced) {
    return {
      initial: { opacity: 0 },
      animate: { opacity: 1, transition: reducedFade },
      exit: { opacity: 0, transition: reducedFade },
    };
  }
  return {
    initial: { ...motionVariants.hudIn.initial },
    animate: { ...motionVariants.hudIn.animate, transition: { y: spring.ui, opacity: fade } },
    exit: { ...motionVariants.hudIn.exit, transition: fade },
  };
}

/** Content crossfade between variants (`AnimatePresence mode="wait"`). */
export function useCrossfade() {
  const reduced = useReducedMotion();
  return reduced ? reducedFade : fade;
}
