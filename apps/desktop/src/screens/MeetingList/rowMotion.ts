import { createContext } from "react";
import type { Transition } from "framer-motion";
import { fade, instant, reducedFade, spring } from "../../motion";

/** Row insert/remove transition (UI-SPEC §5): height on `spring.layout`, opacity on `fade`; a plain fade under reduced motion. */
export const rowMotion = {
  normal: { height: spring.layout, opacity: fade } as Transition,
  reduced: { height: instant, opacity: reducedFade } as Transition,
};

/** Provided once by the list so every row shares one transition without each row observing `data-reduce-motion`. */
export const RowMotionContext = createContext<Transition>(rowMotion.normal);
