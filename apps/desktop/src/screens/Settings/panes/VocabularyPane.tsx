/**
 * Vocabulary: names and terms the recogniser tends to get wrong. Each term can
 * list the spellings it is heard as; new transcripts are corrected when a
 * meeting ends, and past meetings on request. Corrections made by hand in a
 * transcript come back here as suggestions.
 */
import { useState } from "react";
import { Badge, Button, GroupedList, IconButton, Row, TextField, Toggle } from "../../../components/primitives";
import { applyVocabularyToPast, dismissVocabularySuggestion, getVocabulary, setVocabulary, type Term, type VocabularyApplied, type VocabularyView } from "../../../ipc";
import { useBackendEvent } from "../../../state";
import { Intro } from "../controls";
import { useAsync } from "../lib";
import styles from "./AutomationPanes.module.css";

const splitList = (text: string): string[] => [...new Set(text.split(",").map((s) => s.trim()).filter(Boolean))];

function heardAs(term: Term): string {
  return term.sounds_like.length ? `Also heard as: ${term.sounds_like.join(", ")}` : "Fixes capitals and spacing";
}

function appliedText(r: VocabularyApplied): string {
  if (r.lines === 0) return "Nothing needed correcting";
  return `Corrected ${r.lines} line${r.lines === 1 ? "" : "s"} in ${r.meetings} meeting${r.meetings === 1 ? "" : "s"}`;
}

export function VocabularyPane() {
  const vocab = useAsync<VocabularyView>(getVocabulary);
  const [term, setTerm] = useState("");
  const [sounds, setSounds] = useState("");
  const [editing, setEditing] = useState<{ term: string; name: string; sounds: string } | null>(null);
  const [applying, setApplying] = useState(false);
  const [applied, setApplied] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useBackendEvent("vocabulary://changed", vocab.reload);

  if (!vocab.data) return null;
  const { terms, suggestions, near_miss } = vocab.data;

  const save = (next: Term[]) => {
    setError(null);
    void setVocabulary(next)
      .then(vocab.set)
      .catch((e: unknown) => setError(e instanceof Error ? e.message : "Couldn't save the vocabulary"));
  };
  const add = (name: string, soundsLike: string[]) => {
    const clean = name.trim();
    if (!clean) return;
    const existing = terms.find((t) => t.term.toLowerCase() === clean.toLowerCase());
    if (existing) save(terms.map((t) => (t === existing ? { ...t, enabled: true, sounds_like: [...new Set([...t.sounds_like, ...soundsLike])] } : t)));
    else save([...terms, { term: clean, sounds_like: soundsLike, enabled: true, source: "user" }]);
  };
  const commitNew = () => {
    add(term, splitList(sounds));
    setTerm("");
    setSounds("");
  };
  const commitEdit = () => {
    if (!editing) return;
    const name = editing.name.trim();
    const original = editing.term;
    setEditing(null);
    if (!name) return;
    save(terms.map((t) => (t.term === original ? { ...t, term: name, sounds_like: splitList(editing.sounds) } : t)));
  };
  const applyToPast = () => {
    setApplying(true);
    setApplied(null);
    void applyVocabularyToPast()
      .then((r) => setApplied(appliedText(r)))
      .catch(() => setApplied("Couldn't finish. Try again."))
      .finally(() => setApplying(false));
  };

  return (
    <>
      <Intro>Names and terms the recogniser gets wrong. They are corrected in every new transcript when the meeting ends; the original wording is kept and can be restored per line.</Intro>

      {suggestions.length > 0 ? (
        <GroupedList caption="Suggested from your corrections">
          {suggestions.map((s) => (
            <Row
              key={s.term}
              label={s.term}
              description={`You changed “${s.sounds_like.join("”, “")}” to this ${s.count} time${s.count === 1 ? "" : "s"}`}
              control={
                <>
                  <Button onClick={() => add(s.term, s.sounds_like)}>Add</Button>
                  <Button kind="plain" onClick={() => void dismissVocabularySuggestion(s.sounds_like[0] ?? "", s.term).then(vocab.set).catch(() => undefined)}>
                    Dismiss
                  </Button>
                </>
              }
            />
          ))}
        </GroupedList>
      ) : null}

      <GroupedList
        caption="Terms"
        footnote={
          error ??
          (near_miss
            ? "Close misspellings of long terms are corrected too, unless they are ordinary words."
            : "Only the spellings you list are corrected: this Mac has no word list to check near misses against.")
        }
      >
        {terms.length === 0 ? <Row label={<span className={styles.muted}>No terms yet</span>} /> : null}
        {terms.map((t) =>
          editing && editing.term === t.term ? (
            <Row
              key={t.term}
              stacked
              label={
                <span className={styles.editGrid}>
                  <TextField variant="bordered" value={editing.name} onChange={(name) => setEditing({ ...editing, name })} label="Term" placeholder="Term" autoFocus onKeyDown={(e) => e.key === "Enter" && commitEdit()} />
                  <TextField
                    variant="bordered"
                    value={editing.sounds}
                    onChange={(v) => setEditing({ ...editing, sounds: v })}
                    label="Heard as"
                    placeholder="Heard as, separated by commas"
                    onKeyDown={(e) => e.key === "Enter" && commitEdit()}
                  />
                </span>
              }
              control={
                <>
                  <Button kind="plain" onClick={() => setEditing(null)}>
                    Cancel
                  </Button>
                  <Button kind="default" onClick={commitEdit}>
                    Done
                  </Button>
                </>
              }
            />
          ) : (
            <Row
              key={t.term}
              label={
                <span className={styles.termLabel}>
                  <span className={t.enabled ? "" : styles.muted}>{t.term}</span>
                  {t.source === "person" ? <Badge kind="chip">Person</Badge> : null}
                </span>
              }
              description={heardAs(t)}
              truncateDescription
              control={
                <>
                  <Button kind="plain" onClick={() => setEditing({ term: t.term, name: t.term, sounds: t.sounds_like.join(", ") })}>
                    Edit
                  </Button>
                  <Toggle label={`Correct ${t.term}`} checked={t.enabled} onChange={(enabled) => save(terms.map((x) => (x === t ? { ...x, enabled } : x)))} />
                  <IconButton icon="minus" label={`Remove ${t.term}`} small iconSize={12} onClick={() => save(terms.filter((x) => x !== t))} />
                </>
              }
            />
          ),
        )}
        <Row
          stacked
          label={
            <span className={styles.editGrid}>
              <TextField variant="bordered" value={term} onChange={setTerm} label="New term" placeholder="Name or term" onKeyDown={(e) => e.key === "Enter" && commitNew()} />
              <TextField variant="bordered" value={sounds} onChange={setSounds} label="Heard as" placeholder="Heard as (optional), separated by commas" onKeyDown={(e) => e.key === "Enter" && commitNew()} />
            </span>
          }
          control={
            <Button onClick={commitNew} disabled={!term.trim()}>
              Add
            </Button>
          }
        />
      </GroupedList>

      <GroupedList footnote="Lines you edited by hand are left alone.">
        <Row
          label="Past meetings"
          description={applied ?? "Run the corrections over transcripts you already have"}
          control={
            <Button onClick={applyToPast} disabled={applying || terms.every((t) => !t.enabled)}>
              {applying ? "Correcting…" : "Correct Past Meetings"}
            </Button>
          }
        />
      </GroupedList>
    </>
  );
}
