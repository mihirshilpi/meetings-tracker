import { motion } from "framer-motion";
import type { ButtonHTMLAttributes, ReactNode } from "react";
import { spring } from "../../motion";
import { useReducedMotion } from "../../motion";
import styles from "./Button.module.css";

export type ButtonKind = "default" | "standard" | "plain" | "destructive";

export interface ButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children" | "onAnimationStart" | "onDrag" | "onDragStart" | "onDragEnd"> {
  kind?: ButtonKind;
  /** 20 px (System Settings rows) or 28 px (HUD, onboarding, banners). */
  size?: "regular" | "large";
  /** White text variants for the HUD and the recording pill. */
  onDark?: boolean;
  children: ReactNode;
}

/**
 * PushButton (UI-SPEC §8). Standard and default buttons scale 1 → 0.97 on
 * press with `spring.ui`; plain buttons only dim.
 */
export function Button({ kind = "standard", size = "regular", onDark = false, className, children, type = "button", disabled, ...rest }: ButtonProps) {
  const reduced = useReducedMotion();
  const pressable = kind === "standard" || kind === "default" || kind === "destructive";
  const classes = [
    styles.button,
    kind === "destructive" ? styles.standard : "",
    styles[kind],
    size === "large" ? styles.large : "",
    onDark ? styles.onDark : "",
    className ?? "",
  ].join(" ");
  return (
    <motion.button
      type={type}
      className={classes}
      disabled={disabled}
      whileTap={pressable && !disabled && !reduced ? { scale: 0.97 } : undefined}
      transition={spring.ui}
      {...rest}
    >
      {children}
    </motion.button>
  );
}
