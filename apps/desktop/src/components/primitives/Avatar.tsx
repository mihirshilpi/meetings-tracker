import { Icon } from "../../icons";
import { initialsOf } from "../../lib/format";
import styles from "./Avatar.module.css";

export interface AvatarProps {
  /** Display name; null for an unnamed cluster ("Speaker 2"). */
  name: string | null;
  colourIndex: number;
  size?: 20 | 32;
  className?: string;
  /** Tooltip (e.g. the full name next to initials). The avatar stays aria-hidden: its name is always in adjacent text. */
  title?: string;
}

/** Initials in the speaker colour (`--speaker-N`); person glyph for unnamed clusters. */
export function Avatar({ name, colourIndex, size = 20, className, title }: AvatarProps) {
  const unnamed = !name;
  return (
    <span
      className={[styles.avatar, size === 32 ? styles.s32 : styles.s20, unnamed ? styles.unnamed : "", className ?? ""].join(" ")}
      style={unnamed ? undefined : { background: `var(--speaker-${((colourIndex % 8) + 8) % 8})` }}
      title={title}
      aria-hidden
    >
      {unnamed ? <Icon name="person.fill" size={size === 32 ? 16 : 12} /> : initialsOf(name)}
    </span>
  );
}
