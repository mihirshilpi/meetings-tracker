import { useEffect, useRef, useState } from "react";
import { Avatar, Button, Checkbox, PopoverSurface, TextField } from "../../components/primitives";
import { getSuggestions, type Speaker, type Suggestion } from "../../ipc";
import { speakerLabel } from "../../lib/format";
import { formatSpeech, type SegmentGroup } from "./model";
import styles from "./SpeakerRenamePopover.module.css";

export interface SpeakerRenamePopoverProps {
  open: boolean;
  anchorEl: HTMLElement | null;
  meetingId: string;
  speaker: Speaker;
  /** The clicked group, when opened from the transcript (lets "Apply to all" be unchecked). */
  group: SegmentGroup | null;
  speakers: Speaker[];
  onCommit: (change: { name: string; applyToAll: boolean }) => void;
  onCancel: () => void;
}

/**
 * Speaker rename popover (UI-SPEC §2.5): prefilled field with everything
 * selected, suggestions from `get_suggestions` (this call first, then recent),
 * "Apply to all N segments" with the speech time, and an inline merge note when
 * the name already exists in this meeting. Return = Done, Esc = Cancel.
 */
export function SpeakerRenamePopover({ open, anchorEl, meetingId, speaker, group, speakers, onCommit, onCancel }: SpeakerRenamePopoverProps) {
  return (
    <PopoverSurface anchorEl={anchorEl} open={open} onClose={onCancel} width={280} placement="bottom" label="Rename speaker">
      <RenameForm meetingId={meetingId} speaker={speaker} group={group} speakers={speakers} onCommit={onCommit} onCancel={onCancel} />
    </PopoverSurface>
  );
}

function RenameForm({ meetingId, speaker, group, speakers, onCommit, onCancel }: Omit<SpeakerRenamePopoverProps, "open" | "anchorEl">) {
  const initial = speakerLabel(speaker.name, speaker.colour_index);
  const [name, setName] = useState(initial);
  const [applyToAll, setApplyToAll] = useState(true);
  const [suggestions, setSuggestions] = useState<Suggestion[] | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let cancelled = false;
    getSuggestions(meetingId)
      .then((s) => {
        if (!cancelled) setSuggestions(s);
      })
      .catch(() => {
        if (!cancelled) setSuggestions([]);
      });
    return () => {
      cancelled = true;
    };
  }, [meetingId]);

  useEffect(() => {
    // PopoverSurface focuses the first input on open; select everything right after.
    const t = setTimeout(() => inputRef.current?.select(), 10);
    return () => clearTimeout(t);
  }, []);

  const trimmed = name.trim();
  const filter = name === initial ? "" : trimmed.toLowerCase();
  const shown = (suggestions ?? [])
    .filter((s) => s.name !== speaker.name)
    .filter((s) => !filter || s.name.toLowerCase().includes(filter))
    .slice(0, 6);
  const mergeWith = speakers.find((s) => s.key !== speaker.key && s.name && s.name.toLowerCase() === trimmed.toLowerCase()) ?? null;
  const canCommit = trimmed.length > 0 && trimmed !== (speaker.name ?? "");

  const commit = () => {
    if (!canCommit) return;
    onCommit({ name: trimmed, applyToAll: group ? applyToAll : true });
  };

  return (
    <div className={styles.popover}>
      <span className={styles.caption} id="mt-rename-caption">
        Rename speaker
      </span>
      <TextField
        ref={inputRef}
        variant="bordered"
        value={name}
        onChange={setName}
        onClear={() => setName("")}
        label="Speaker name"
        aria-describedby="mt-rename-caption"
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            commit();
          }
        }}
      />
      <span className={styles.caption}>Suggestions</span>
      {suggestions === null ? (
        <span className={styles.none}>Looking for names…</span>
      ) : shown.length === 0 ? (
        <span className={styles.none}>{filter ? "No matching names" : "No names from Teams or recent meetings"}</span>
      ) : (
        <div className={styles.suggestions} role="listbox" aria-label="Suggested names">
          {shown.map((s) => (
            <button key={s.name} type="button" role="option" aria-selected={s.name === trimmed} className={styles.suggestion} onClick={() => setName(s.name)}>
              <Avatar name={s.name} colourIndex={speaker.colour_index} size={20} />
              <span className={[styles.suggestionName, "mt-truncate"].join(" ")}>{s.name}</span>
              <span className={styles.origin}>{s.origin === "this_call" ? "in this call" : "recent"}</span>
            </button>
          ))}
        </div>
      )}
      <div className={styles.hairline} role="separator" />
      <div className={styles.scope}>
        {group ? (
          <Checkbox checked={applyToAll} onChange={setApplyToAll} label={`Apply to all ${speaker.segment_count} segment${speaker.segment_count === 1 ? "" : "s"}`} />
        ) : (
          <span className={styles.caption}>
            Applies to all {speaker.segment_count} segment{speaker.segment_count === 1 ? "" : "s"}
          </span>
        )}
        <span className={styles.detail}>{formatSpeech(speaker.speech_ms)} of speech</span>
        {mergeWith ? <span className={styles.merge}>Will merge with {mergeWith.name}</span> : null}
      </div>
      <div className={styles.buttons}>
        <Button kind="standard" onClick={onCancel}>
          Cancel
        </Button>
        <Button kind="default" onClick={commit} disabled={!canCommit}>
          Done
        </Button>
      </div>
    </div>
  );
}
