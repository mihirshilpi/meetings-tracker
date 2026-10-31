import { AnimatePresence, motion } from "framer-motion";
import { Button, IconButton } from "../../components/primitives";
import { fade, spring, useMotionTransition } from "../../motion";
import styles from "./Banner.module.css";

export interface BannerSpec {
  key: string;
  text: string;
  action?: { label: string; onClick: () => void };
  secondary?: { label: string; onClick: () => void };
  dismissible?: boolean;
  onDismiss?: () => void;
}

export interface BannerProps {
  banner: BannerSpec | null;
}

/**
 * Banner slot (UI-SPEC §2.12): 36 px, `--fill-tertiary`, `--r-banner`, 13 px
 * text, one trailing standard button, optional ✕. It pushes content down with
 * `spring.layout` and never overlays. One banner at a time.
 */
export function Banner({ banner }: BannerProps) {
  const layout = useMotionTransition(spring.layout);
  return (
    <AnimatePresence initial={false}>
      {banner ? (
        <motion.div
          key={banner.key}
          className={styles.slot}
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: "auto", opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={{ height: layout, opacity: fade }}
        >
          <div className={styles.banner} role="status">
            <span className={[styles.text, "mt-truncate"].join(" ")}>{banner.text}</span>
            {banner.secondary ? (
              <Button kind="plain" onClick={banner.secondary.onClick}>
                {banner.secondary.label}
              </Button>
            ) : null}
            {banner.action ? (
              <Button kind="standard" onClick={banner.action.onClick}>
                {banner.action.label}
              </Button>
            ) : null}
            {banner.dismissible && banner.onDismiss ? <IconButton icon="xmark" label="Dismiss" small iconSize={12} onClick={banner.onDismiss} /> : null}
          </div>
        </motion.div>
      ) : null}
    </AnimatePresence>
  );
}
