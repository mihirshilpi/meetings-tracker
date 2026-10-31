/** System Settings icon-tile tints. */
export const tileTints = {
  grey: "#8E8E93",
  red: "#FF3B30",
  orange: "#FF9500",
  yellow: "#FFCC00",
  green: "#34C759",
  blue: "#007AFF",
  indigo: "#5856D6",
  purple: "#AF52DE",
  pink: "#FF2D55",
  teal: "#30B0C7",
} as const;

export type TileTint = keyof typeof tileTints;
