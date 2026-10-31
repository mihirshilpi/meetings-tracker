import type { ReactNode, RefObject } from "react";
import { Icon, type IconName } from "../../icons";
import { tileTints, type TileTint } from "../../components/primitives";
import styles from "./Onboarding.module.css";

export interface PageHeaderProps {
  icon: IconName;
  tint: TileTint;
  title: string;
  /** Omitted when something else (the test transcript) takes the body's place. */
  body?: ReactNode;
  titleRef?: RefObject<HTMLHeadingElement | null>;
}

/** Centred 64 px tile, 17 px title and 13 px secondary body, as macOS Setup Assistant lays a step out. */
export function PageHeader({ icon, tint, title, body, titleRef }: PageHeaderProps) {
  return (
    <header className={styles.header}>
      <span className={styles.tile} style={{ ["--tile" as string]: tileTints[tint] }} aria-hidden>
        <Icon name={icon} size={32} />
      </span>
      <h1 ref={titleRef} className={styles.title} tabIndex={-1}>
        {title}
      </h1>
      {body !== undefined ? <p className={styles.body}>{body}</p> : null}
    </header>
  );
}
