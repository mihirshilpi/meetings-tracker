import { Icon, type IconName } from "../../icons";
import styles from "./IconTile.module.css";
import { tileTints, type TileTint } from "./tints";

export interface IconTileProps {
  name: IconName;
  tint: TileTint | string;
  size?: 20 | 32;
  className?: string;
}

/** 20 px rounded (5 px) coloured square with a white 16 px glyph, as the Settings and Library sidebars draw them. */
export function IconTile({ name, tint, size = 20, className }: IconTileProps) {
  const colour = tint in tileTints ? tileTints[tint as TileTint] : tint;
  return (
    <span className={[styles.tile, size === 32 ? styles.large : "", className ?? ""].join(" ")} style={{ background: colour }} aria-hidden>
      <Icon name={name} size={size === 32 ? 20 : 12} />
    </span>
  );
}
