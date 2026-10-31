import type { PointerEvent } from "react";
import type { SearchHit } from "../../ipc";
import { formatOffset } from "../../lib/format";
import { parseSnippet } from "./model";
import styles from "./SearchResults.module.css";

export interface SearchHitRowProps {
  id: string;
  hit: SearchHit;
  active: boolean;
  windowKey: boolean;
  onPick: () => void;
}

/**
 * One search hit (UI-SPEC §2.4): "02:10 Priya  …flag on the roadmap is the **migration date**…".
 * Frame-title hits render as "08:44 ▮ Q3 **roadmap.pptx** — slide 4". Matches are 13 px semibold primary, the rest secondary.
 */
export function SearchHitRow({ id, hit, active, windowKey, onPick }: SearchHitRowProps) {
  const runs = parseSnippet(hit.snippet_html);
  const spoken = runs.map((r) => r.text).join("");
  const label = hit.kind === "title" ? `Title: ${spoken}` : `${formatOffset(hit.offset_ms)}${hit.speaker ? ` ${hit.speaker}` : ""}: ${spoken}`;
  const hasSpeaker = hit.kind === "segment" && Boolean(hit.speaker);
  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button === 0) onPick();
  };
  return (
    <div
      id={id}
      role="option"
      aria-selected={active}
      aria-label={label}
      className={[styles.hit, active ? styles.hitActive : "", active && windowKey ? styles.hitKey : ""].join(" ")}
      onPointerDown={onPointerDown}
    >
      {hit.kind === "title" ? <span className={styles.hitTime}>Title</span> : <span className={[styles.hitTime, "mt-tabular"].join(" ")}>{formatOffset(hit.offset_ms)}</span>}
      {hit.kind === "frame" ? <span className={styles.frameGlyph} aria-hidden /> : null}
      {hasSpeaker ? <span className={[styles.hitSpeaker, "mt-truncate"].join(" ")}>{hit.speaker}</span> : null}
      <span className={[styles.snippet, hit.kind === "frame" || hasSpeaker ? "" : styles.snippetWide].join(" ")}>
        {runs.map((run, i) =>
          run.match ? (
            <span key={i} className={styles.match}>
              {run.text}
            </span>
          ) : (
            <span key={i}>{run.text}</span>
          ),
        )}
      </span>
    </div>
  );
}
