import { motion } from "framer-motion";
import { instant, spring, useReducedMotion } from "../../motion";
import styles from "./Onboarding.module.css";

export interface PageDotsProps {
  count: number;
  index: number;
}

/** 6 px dots; the active one widens to 16 px with `spring.ui` (instant under reduced motion). Colour snaps. */
export function PageDots({ count, index }: PageDotsProps) {
  const reduced = useReducedMotion();
  return (
    <div className={styles.dots} aria-hidden>
      {Array.from({ length: count }, (_, i) => (
        <motion.span
          key={i}
          className={[styles.dot, i === index ? styles.dotActive : ""].join(" ")}
          initial={false}
          animate={{ width: i === index ? 16 : 6 }}
          transition={reduced ? instant : spring.ui}
        />
      ))}
    </div>
  );
}
