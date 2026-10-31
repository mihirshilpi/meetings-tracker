/**
 * Small controls the Settings panes share: Copy button with "Copied ✓", code
 * block, storage bar, a secondary value span. (Radio and the pane tiles are
 * shared primitives now: `Radio`, `IconTile`.)
 */
import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useState, type ReactNode } from "react";
import { Button } from "../../components/primitives";
import { Icon } from "../../icons";
import { copyText } from "../../ipc";
import { formatBytes } from "../../lib/format";
import { fade, useMotionTransition } from "../../motion";
import styles from "./controls.module.css";

/* ───────────── Copy button ───────────── */

/** Standard button "Copy" that reads "Copied ✓" for 1.5 s (crossfade, UI-SPEC §5). */
export function CopyButton({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);
  const transition = useMotionTransition(fade);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(t);
  }, [copied]);
  return (
    <Button
      onClick={() => {
        void copyText(text);
        setCopied(true);
      }}
      aria-label={label}
      aria-live="polite"
    >
      <span className={styles.copyStack}>
        <span className={styles.copyGhost} aria-hidden>
          Copied ✓
        </span>
        <AnimatePresence mode="wait" initial={false}>
          <motion.span key={copied ? "copied" : "copy"} className={styles.copyLabel} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
            {copied ? "Copied ✓" : "Copy"}
          </motion.span>
        </AnimatePresence>
      </span>
    </Button>
  );
}

/* ───────────── Code block ───────────── */

export function CodeBlock({ code, label }: { code: string; label: string }) {
  return (
    <pre className={[styles.code, "mt-selectable"].join(" ")} aria-label={label} tabIndex={0}>
      {code}
    </pre>
  );
}

/* ───────────── Value text + green check ───────────── */

export function Value({ children, wrap, title }: { children: ReactNode; wrap?: boolean; title?: string }) {
  return (
    <span className={[styles.value, wrap ? styles.valueWrap : ""].join(" ")} title={title}>
      {children}
    </span>
  );
}

/** "Installed · 670 MB ✓": text with the green check (always also text, §9). */
export function OkValue({ children }: { children: ReactNode }) {
  return (
    <span className={styles.ok}>
      <Value>{children}</Value>
      <span className={styles.okIcon}>
        <Icon name="checkmark.circle.fill" size={12} label="Yes" />
      </span>
    </span>
  );
}

/* ───────────── Storage bar ───────────── */

export interface StorageSegment {
  label: string;
  bytes: number;
  colour: string;
}

/** 8 px bar, segments over the whole disk, legend underneath (UI-SPEC §2.9 Storage). */
export function StorageBar({ segments, usedBytes, freeBytes }: { segments: StorageSegment[]; usedBytes: number; freeBytes: number }) {
  const total = Math.max(1, usedBytes + freeBytes);
  const summary = `${formatBytes(usedBytes)} used · ${formatBytes(freeBytes)} free`;
  return (
    <div className={styles.storage}>
      <div className={styles.storageLine}>
        <div className={styles.bar} role="img" aria-label={summary}>
          {segments
            .filter((s) => s.bytes > 0)
            .map((s) => (
              <span key={s.label} className={styles.segment} style={{ width: `${(s.bytes / total) * 100}%`, background: s.colour }} />
            ))}
        </div>
        <span className={styles.storageText}>{summary}</span>
      </div>
      <ul className={styles.legend} aria-label="Storage by kind">
        {segments.map((s) => (
          <li key={s.label} className={styles.legendItem}>
            <span className={styles.swatch} style={{ background: s.colour }} aria-hidden />
            {s.label} {formatBytes(s.bytes)}
          </li>
        ))}
      </ul>
    </div>
  );
}

/* ───────────── Misc layout ───────────── */

export function FootnoteAction({ text, children }: { text: string; children: ReactNode }) {
  return (
    <span className={styles.footnoteAction}>
      <span>{text}</span>
      {children}
    </span>
  );
}

export function Intro({ children }: { children: ReactNode }) {
  return <p className={styles.intro}>{children}</p>;
}
