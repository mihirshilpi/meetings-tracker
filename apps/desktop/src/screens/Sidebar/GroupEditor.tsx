/**
 * Group editor — a popover anchored to the sidebar row (or the "+" button for
 * a new group). Name, tint and icon on top; below, the optional rules that
 * file meetings automatically. Nothing is saved until Done / Return; Esc and
 * an outside click discard.
 */
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { Button, PopUpButton, PopoverSurface, SegmentedControl, TextField } from "../../components/primitives";
import { tileTints } from "../../components/primitives/tints";
import { Icon } from "../../icons";
import type { GroupCondition, GroupInfo, GroupRules } from "../../ipc";
import { cleanRules, describeRules, emptyRules, groupIcon, groupIcons, groupTints, weekdayNames } from "../../lib/groups";
import styles from "./GroupEditor.module.css";

export interface GroupDraft {
  name: string;
  colour_index: number;
  icon: string;
  rules: GroupRules;
}

export interface GroupEditorProps {
  anchorEl: HTMLElement | null;
  open: boolean;
  /** The group being edited; null creates a new one. */
  group: GroupInfo | null;
  /** Tint suggested for a new group (the next unused one). */
  nextColour: number;
  onSave: (draft: GroupDraft) => Promise<void>;
  onClose: () => void;
}

type Kind = GroupCondition["kind"];

const kindOptions: readonly { value: Kind; label: string }[] = [
  { value: "title_contains", label: "Title contains" },
  { value: "participant", label: "Person in meeting" },
  { value: "people_count", label: "Number of people" },
  { value: "weekday", label: "Day of the week" },
  { value: "app", label: "Recorded from" },
];

const matchOptions = [
  { value: "any", label: "Any" },
  { value: "all", label: "All" },
] as const;

const appOptions = [
  { value: "teams", label: "A Teams call" },
  { value: "manual", label: "A manual recording" },
] as const;

function blank(kind: Kind): GroupCondition {
  switch (kind) {
    case "title_contains":
      return { kind, text: "" };
    case "participant":
      return { kind, text: "" };
    case "people_count":
      return { kind, min: 2, max: 2 };
    case "weekday":
      return { kind, days: [0, 1, 2, 3, 4] };
    case "app":
      return { kind, app: "teams" };
  }
}

const parseCount = (v: string): number | null => {
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) && n >= 1 ? Math.min(n, 999) : null;
};

export function GroupEditor({ anchorEl, open, group, nextColour, onSave, onClose }: GroupEditorProps) {
  return (
    <PopoverSurface anchorEl={anchorEl} open={open} onClose={onClose} width={320} placement="right" label={group ? "Edit group" : "New group"}>
      {open ? <EditorForm key={group?.id ?? "new"} group={group} nextColour={nextColour} onSave={onSave} onClose={onClose} /> : null}
    </PopoverSurface>
  );
}

function EditorForm({ group, nextColour, onSave, onClose }: Omit<GroupEditorProps, "anchorEl" | "open">) {
  const [name, setName] = useState(group?.name ?? "");
  const [colour, setColour] = useState(group?.colour_index ?? nextColour);
  const [icon, setIcon] = useState<string>(groupIcon(group?.icon));
  const [rules, setRules] = useState<GroupRules>(group?.rules ?? emptyRules());
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const nameRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const t = setTimeout(() => {
      nameRef.current?.focus();
      nameRef.current?.select();
    }, 60);
    return () => clearTimeout(t);
  }, []);

  const summary = useMemo(() => describeRules(cleanRules(rules)), [rules]);

  const setCondition = (i: number, c: GroupCondition) => setRules((r) => ({ ...r, conditions: r.conditions.map((x, j) => (j === i ? c : x)) }));
  const removeCondition = (i: number) => setRules((r) => ({ ...r, conditions: r.conditions.filter((_, j) => j !== i) }));
  const addCondition = () => setRules((r) => ({ ...r, conditions: [...r.conditions, blank("title_contains")] }));

  const submit = async (e?: FormEvent) => {
    e?.preventDefault();
    if (saving) return;
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Give the group a name.");
      nameRef.current?.focus();
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onSave({ name: trimmed, colour_index: colour, icon, rules: cleanRules(rules) });
      onClose();
    } catch (err) {
      const message = err && typeof err === "object" && "message" in err ? String((err as { message: unknown }).message) : "";
      setError(/already a group/i.test(message) ? "There is already a group with that name." : "The group could not be saved.");
      setSaving(false);
    }
  };

  return (
    <form className={styles.form} onSubmit={submit}>
      <TextField
        ref={nameRef}
        variant="bordered"
        value={name}
        onChange={(v) => {
          setName(v);
          setError(null);
        }}
        placeholder="Group name"
        label="Group name"
        maxLength={60}
        className={styles.name}
      />

      <div className={styles.swatches} role="radiogroup" aria-label="Colour">
        {groupTints.map((tint, i) => (
          <button
            key={tint}
            type="button"
            role="radio"
            aria-checked={i === colour}
            aria-label={tint}
            className={[styles.swatch, i === colour ? styles.swatchOn : ""].join(" ")}
            style={{ background: tileTints[tint] }}
            onClick={() => setColour(i)}
          />
        ))}
      </div>

      <div className={styles.icons} role="radiogroup" aria-label="Icon">
        {groupIcons.map((name) => (
          <button
            key={name}
            type="button"
            role="radio"
            aria-checked={name === icon}
            aria-label={name}
            className={[styles.iconChoice, name === icon ? styles.iconOn : ""].join(" ")}
            style={name === icon ? { background: tileTints[groupTints[colour] ?? "blue"] } : undefined}
            onClick={() => setIcon(name)}
          >
            <Icon name={name} size={12} />
          </button>
        ))}
      </div>

      <div className={styles.rulesHead}>
        <span className={styles.caption}>Add meetings automatically</span>
        {rules.conditions.length > 1 ? (
          <span className={styles.match}>
            <span className={styles.matchLabel}>Match</span>
            <SegmentedControl value={rules.match} options={matchOptions} onChange={(match) => setRules((r) => ({ ...r, match }))} label="Match any or all conditions" size="small" />
          </span>
        ) : null}
      </div>

      {rules.conditions.length === 0 ? <p className={styles.hint}>No rules. You add meetings to this group by hand.</p> : null}

      <div className={styles.conditions}>
        {rules.conditions.map((c, i) => (
          <div key={i} className={styles.condition}>
            <div className={styles.conditionTop}>
              <PopUpButton value={c.kind} options={kindOptions} onChange={(kind) => setCondition(i, kind === c.kind ? c : blank(kind))} label="Condition" className={styles.kind} />
              <button type="button" className={styles.remove} aria-label="Remove condition" title="Remove condition" onClick={() => removeCondition(i)}>
                <Icon name="minus" size={12} />
              </button>
            </div>
            {c.kind === "title_contains" || c.kind === "participant" ? (
              <TextField
                variant="bordered"
                value={c.text}
                onChange={(text) => setCondition(i, { ...c, text })}
                placeholder={c.kind === "title_contains" ? "standup" : "Priya"}
                label={c.kind === "title_contains" ? "Text in the title" : "Part of a name"}
              />
            ) : c.kind === "people_count" ? (
              <div className={styles.range}>
                <TextField variant="bordered" inputMode="numeric" value={c.min === null ? "" : String(c.min)} onChange={(v) => setCondition(i, { ...c, min: parseCount(v) })} placeholder="any" label="At least" className={styles.count} />
                <span className={styles.rangeText}>to</span>
                <TextField variant="bordered" inputMode="numeric" value={c.max === null ? "" : String(c.max)} onChange={(v) => setCondition(i, { ...c, max: parseCount(v) })} placeholder="any" label="At most" className={styles.count} />
                <span className={styles.rangeText}>people, you included</span>
              </div>
            ) : c.kind === "weekday" ? (
              <div className={styles.days} role="group" aria-label="Days">
                {weekdayNames.map((d, day) => {
                  const on = c.days.includes(day);
                  return (
                    <button
                      key={d}
                      type="button"
                      aria-pressed={on}
                      className={[styles.day, on ? styles.dayOn : ""].join(" ")}
                      onClick={() => setCondition(i, { ...c, days: on ? c.days.filter((x) => x !== day) : [...c.days, day].sort((a, b) => a - b) })}
                    >
                      {d.charAt(0)}
                    </button>
                  );
                })}
              </div>
            ) : (
              <PopUpButton value={c.app} options={appOptions} onChange={(app) => setCondition(i, { ...c, app })} label="Recorded from" className={styles.kind} />
            )}
          </div>
        ))}
      </div>

      <button type="button" className={styles.add} onClick={addCondition}>
        <Icon name="plus" size={12} />
        Add Rule
      </button>

      {summary ? <p className={styles.summary}>{summary}. Meetings you move by hand stay where you put them.</p> : null}
      {error ? (
        <p className={styles.error} role="alert">
          {error}
        </p>
      ) : null}

      <div className={styles.buttons}>
        <Button kind="standard" type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button kind="default" type="submit" disabled={saving}>
          {group ? "Done" : "Create"}
        </Button>
      </div>
    </form>
  );
}
