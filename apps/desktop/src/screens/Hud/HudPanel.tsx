import { AnimatePresence, motion } from "framer-motion";
import { useState } from "react";
import { AppIcon, Button, Material } from "../../components/primitives";
import { Icon } from "../../icons";
import { variants as motionVariants } from "../../motion";
import type { HudAction } from "../../ipc";
import type { HudContent, HudIcon } from "./hudModel";
import styles from "./HudPanel.module.css";
import { useCrossfade } from "./panelMotion";

export interface HudPanelProps {
  content: HudContent;
  /** Changes when the content should crossfade rather than update in place (variant, resolved state). */
  contentKey: string;
  /** Buttons are disabled once an action has been sent, until the next show. */
  busy: boolean;
  /** Harness: draw the hover state without a pointer. */
  forceHover?: boolean;
  onAction: (action: HudAction) => void;
  onHoverChange: (hovered: boolean) => void;
}

const fadeIn = motionVariants.fade;

function LeadingIcon({ icon }: { icon: HudIcon }) {
  if (icon.kind === "app") return <AppIcon className={styles.appIcon} size={36} />;
  return (
    <span className={[styles.symbol, icon.tone === "orange" ? styles.orange : styles.green].join(" ")}>
      <Icon name={icon.name} size={20} />
    </span>
  );
}

/**
 * The 360×76 panel, drawn like a system notification banner: it follows light and dark, the title is
 * the headline and one or two quiet lines sit under it. Content crossfades between variants with
 * `AnimatePresence mode="wait"`; the panel itself never changes size.
 */
export function HudPanel({ content, contentKey, busy, forceHover = false, onAction, onHoverChange }: HudPanelProps) {
  const crossfade = useCrossfade();
  const [pointerOver, setPointerOver] = useState(false);
  const hovered = pointerOver || forceHover;
  const inlineAction = content.layout === "inline" ? content.primary : null;
  const stackedAction = content.layout === "stacked" ? content.primary : null;
  const inlineLine = content.layout === "inline" ? content.lines[0] : undefined;

  return (
    <Material
      kind="hud"
      as="section"
      className={[styles.material, styles.hud, hovered ? styles.hovered : ""].join(" ")}
      aria-label={content.title}
      onPointerEnter={() => {
        setPointerOver(true);
        onHoverChange(true);
      }}
      onPointerLeave={() => {
        setPointerOver(false);
        onHoverChange(false);
      }}
    >
      <button
        type="button"
        className={styles.close}
        aria-label="Close"
        title="Close"
        tabIndex={-1}
        onClick={() => onAction("close")}
      >
        <span className={styles.closeDisc} aria-hidden>
          <Icon name="xmark" size={12} />
        </span>
      </button>

      <AnimatePresence mode="wait" initial={false}>
        <motion.div
          key={contentKey}
          className={styles.content}
          variants={fadeIn}
          initial="initial"
          animate="animate"
          exit="exit"
          transition={crossfade}
        >
          <div className={styles.leading} aria-hidden>
            <LeadingIcon icon={content.icon} />
          </div>

          <div className={styles.text}>
            <span className={styles.title}>{content.title}</span>
            {content.layout === "inline" ? (
              inlineLine !== undefined || inlineAction ? (
                <p className={styles.body}>
                  {inlineLine}
                  {inlineAction ? (
                    <Button
                      kind="plain"
                      className={styles.floatButton}
                      disabled={busy}
                      onClick={() => onAction(inlineAction.action)}
                    >
                      {inlineAction.label}
                    </Button>
                  ) : null}
                </p>
              ) : null
            ) : (
              content.lines.slice(0, 2).map((line) => (
                <p key={line} className={styles.line}>
                  {line}
                </p>
              ))
            )}
          </div>

          {stackedAction || content.secondary ? (
            <div className={styles.trailing}>
              {stackedAction ? (
                <Button
                  kind={stackedAction.style}
                  className={styles.pushButton}
                  data-accent={stackedAction.style === "default"}
                  disabled={busy}
                  onClick={() => onAction(stackedAction.action)}
                >
                  {stackedAction.label}
                </Button>
              ) : null}
              {content.secondary ? (
                <Button
                  kind="plain"
                  className={styles.plainButton}
                  disabled={busy}
                  onClick={() => onAction(content.secondary?.action ?? "secondary")}
                >
                  {content.secondary.label}
                </Button>
              ) : null}
            </div>
          ) : null}
        </motion.div>
      </AnimatePresence>
    </Material>
  );
}
