import type { Variants } from "framer-motion";
import { fade, useReducedMotion } from "../../motion";

const reducedFade = { duration: 0.15, ease: "linear" } as const;

/**
 * Panel show/hide. The window is exactly the size of the panel and the app fades the window itself
 * in and out, so the page must not move the panel (a slide is cut off at the window edge) and only
 * needs a short fade of its own for the browser preview.
 */
export function usePanelVariants(): Variants {
  const reduced = useReducedMotion();
  const t = reduced ? reducedFade : fade;
  return {
    initial: { opacity: 0 },
    animate: { opacity: 1, transition: t },
    exit: { opacity: 0, transition: t },
  };
}

/** Content crossfade between variants (`AnimatePresence mode="wait"`). */
export function useCrossfade() {
  const reduced = useReducedMotion();
  return reduced ? reducedFade : fade;
}
