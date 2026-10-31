import icon128 from "../../assets/app-icon-128.png";
import icon310 from "../../assets/app-icon-310.png";

export interface AppIconProps {
  /** Rendered size in px (HUD 32, About 64, onboarding 160). */
  size: number;
  className?: string;
}

/**
 * The application icon (same artwork as src-tauri/icons). Decorative: the app
 * name is always next to it. Picks the 128 px or 310 px bitmap so it stays
 * sharp at 2×.
 */
export function AppIcon({ size, className }: AppIconProps) {
  return (
    <img
      className={className}
      src={size * 2 <= 128 ? icon128 : icon310}
      srcSet={`${icon128} 128w, ${icon310} 310w`}
      sizes={`${size}px`}
      width={size}
      height={size}
      alt=""
      aria-hidden
      draggable={false}
      style={{ flex: "none", display: "block" }}
    />
  );
}
