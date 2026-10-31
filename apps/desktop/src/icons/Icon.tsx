import type { CSSProperties } from "react";
import { glyphs, type IconName } from "./glyphs";

export type IconSize = 12 | 16 | 20 | 32;

export interface IconProps {
  name: IconName;
  /** Rendered size in px. Glyphs are drawn on a 16-grid and scale with viewBox. */
  size?: IconSize;
  /** Accessible label. Omit for decorative icons (they get aria-hidden). */
  label?: string;
  className?: string;
  style?: CSSProperties;
  /** Colour; defaults to currentColor. */
  tint?: string;
}

/**
 * SF-Symbol-like inline SVG. Strokes scale with size so a 32 px icon keeps the
 * same optical weight as a 16 px one (like SF Symbols' point sizes).
 */
export function Icon({ name, size = 16, label, className, style, tint }: IconProps) {
  const glyph = glyphs[name];
  const baseStroke = 1.5;
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox="0 0 16 16"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      focusable="false"
      style={{ color: tint, flex: "none", ...style }}
    >
      {glyph.parts.map((part, i) => {
        const colour = part.inverse ? "var(--icon-inverse, #fff)" : "currentColor";
        if (part.fill) return <path key={i} d={part.d} fill={colour} />;
        return (
          <path
            key={i}
            d={part.d}
            fill="none"
            stroke={colour}
            strokeWidth={part.strokeWidth ?? baseStroke}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        );
      })}
    </svg>
  );
}
