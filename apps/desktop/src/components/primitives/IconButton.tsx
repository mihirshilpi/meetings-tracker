import { forwardRef, type ButtonHTMLAttributes } from "react";
import { Icon, type IconName, type IconSize } from "../../icons";
import styles from "./Button.module.css";

export interface IconButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children" | "aria-label" | "title"> {
  icon: IconName;
  /** Visible tooltip and accessible name (UI-SPEC §9: every icon-only button has both). */
  label: string;
  iconSize?: IconSize;
  /** 24 px hit target (default) or a 16 px inline one (e.g. the ⧉ copy button). */
  small?: boolean;
}

/** Icon-only toolbar button: 24×24 hit target, 16 px glyph, `title` + `aria-label`. Forwards its ref (popover anchors). */
export const IconButton = forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  { icon, label, iconSize = 16, small = false, className, type = "button", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      className={[styles.button, styles.icon, small ? styles.iconSmall : "", className ?? ""].join(" ")}
      title={label}
      aria-label={label}
      {...rest}
    >
      <Icon name={icon} size={iconSize} />
    </button>
  );
});
