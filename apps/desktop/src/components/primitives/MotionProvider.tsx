import { MotionConfig } from "framer-motion";
import type { ReactNode } from "react";
import { useReducedMotion } from "../../motion";

export interface MotionProviderProps {
  children: ReactNode;
}

/**
 * `MotionConfig reducedMotion="user"` plus the `data-reduce-motion` attribute
 * mirrored from NSWorkspace (the attribute wins when they differ, UI-SPEC §5).
 */
export function MotionProvider({ children }: MotionProviderProps) {
  const reduced = useReducedMotion();
  return <MotionConfig reducedMotion={reduced ? "always" : "user"}>{children}</MotionConfig>;
}
