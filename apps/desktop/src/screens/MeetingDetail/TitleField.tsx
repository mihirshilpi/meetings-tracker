import { useEffect, useRef, useState } from "react";
import styles from "./DetailToolbar.module.css";

export interface TitleFieldProps {
  value: string | null;
  fallback: string;
  editing: boolean;
  onBeginEdit: () => void;
  onCommit: (value: string | null) => void;
  onCancel: () => void;
}

/**
 * Voice Memos style in-place title (UI-SPEC §2.1): 15 px semibold; clicking (or
 * ⌘L) turns the same box into a text field with no border change. Return
 * commits, Esc reverts, an empty commit reverts to the fallback title.
 */
export function TitleField({ value, fallback, editing, onBeginEdit, onCommit, onCancel }: TitleFieldProps) {
  if (editing) return <TitleEditor initial={value ?? ""} fallback={fallback} onCommit={onCommit} onCancel={onCancel} />;
  return (
    <button type="button" className={[styles.title, styles.titleButton, "mt-truncate"].join(" ")} onClick={onBeginEdit} title="Edit title" aria-label={`Title: ${value ?? fallback}. Edit title`}>
      {value ?? fallback}
    </button>
  );
}

/** Mounted only while editing, so its draft resets on every edit session. */
function TitleEditor({ initial, fallback, onCommit, onCancel }: { initial: string; fallback: string; onCommit: (v: string | null) => void; onCancel: () => void }) {
  const [draft, setDraft] = useState(initial);
  const inputRef = useRef<HTMLInputElement>(null);
  const done = useRef(false);

  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.focus();
    el.select();
  }, []);

  const commit = () => {
    if (done.current) return;
    done.current = true;
    const next = draft.trim();
    onCommit(next ? next : null);
  };

  return (
    <input
      ref={inputRef}
      className={[styles.title, styles.titleInput].join(" ")}
      value={draft}
      placeholder={fallback}
      aria-label="Meeting title"
      spellCheck={false}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          commit();
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          done.current = true;
          onCancel();
        }
      }}
    />
  );
}
