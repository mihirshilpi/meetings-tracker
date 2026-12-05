/**
 * People — column 2 while the People view is open. Everyone who has spoken in
 * a meeting (names come from Teams, speaker renames and people added by hand),
 * newest activity first. Hidden people sit in their own section at the end.
 */
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Avatar, IconButton, TextField } from "../../components/primitives";
import { addPerson, type PersonSummary } from "../../ipc";
import { lastSeenDay } from "../../lib/format";
import { useAppActions, useAppStore } from "../../state";
import styles from "./People.module.css";
import { personColour, usePeople } from "./usePeople";

function subtitle(p: PersonSummary): string {
  if (p.meetings === 0) return "No meetings yet";
  const count = `${p.meetings} meeting${p.meetings === 1 ? "" : "s"}`;
  return p.last_meeting_at ? `${count} · last ${lastSeenDay(p.last_meeting_at)}` : count;
}

export function PeopleList() {
  const personId = useAppStore((s) => s.personId);
  const windowKey = useAppStore((s) => s.windowKey);
  const sidebarCollapsed = useAppStore((s) => s.sidebarCollapsed);
  const actions = useAppActions();
  const { people } = usePeople();
  const [filter, setFilter] = useState("");
  const [adding, setAdding] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const { shown, hidden } = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const match = (p: PersonSummary) => !q || p.name.toLowerCase().includes(q) || p.aliases.some((a) => a.toLowerCase().includes(q));
    const all = (people ?? []).filter(match);
    return { shown: all.filter((p) => !p.hidden), hidden: all.filter((p) => p.hidden) };
  }, [people, filter]);
  const ordered = useMemo(() => [...shown, ...hidden], [shown, hidden]);

  // Open the first person when nothing (or someone who is gone) is selected.
  const selectedExists = ordered.some((p) => p.id === personId);
  const first = ordered[0]?.id ?? null;
  const pickFirst = Boolean(people) && !filter && !selectedExists && first !== null;
  useEffect(() => {
    if (pickFirst && first) actions.selectPerson(first);
  }, [pickFirst, first, actions]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") return;
    e.preventDefault();
    const i = ordered.findIndex((p) => p.id === personId);
    const next = e.key === "Home" ? 0 : e.key === "End" ? ordered.length - 1 : Math.max(0, Math.min(ordered.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)));
    const p = ordered[next];
    if (p) {
      actions.selectPerson(p.id);
      listRef.current?.querySelector(`#mt-person-${CSS.escape(p.id)}`)?.scrollIntoView({ block: "nearest" });
    }
  };

  const commitAdd = () => {
    const name = (adding ?? "").trim();
    setAdding(null);
    if (!name) return;
    void addPerson(name)
      .then((p) => actions.selectPerson(p.id))
      .catch(() => actions.announce("Couldn't add that person"));
  };

  const row = (p: PersonSummary) => {
    const selected = p.id === personId;
    return (
      <div
        key={p.id}
        id={`mt-person-${p.id}`}
        role="option"
        aria-selected={selected}
        className={[styles.row, selected ? styles.selected : "", selected && windowKey ? styles.key : ""].join(" ")}
        onPointerDown={(e) => {
          if (e.button === 0) actions.selectPerson(p.id);
        }}
      >
        <Avatar name={p.name} colourIndex={personColour(p.id)} size={32} />
        <span className={styles.rowText}>
          <span className={[styles.rowName, "mt-truncate"].join(" ")}>{p.name}</span>
          <span className={[styles.rowMeta, "mt-truncate"].join(" ")}>{subtitle(p)}</span>
        </span>
      </div>
    );
  };

  return (
    <div className={styles.listColumn}>
      <div className={[styles.listToolbar, sidebarCollapsed ? styles.clearToggle : ""].join(" ")} data-tauri-drag-region>
        <div className={styles.fieldWrap}>
          <TextField variant="search" value={filter} onChange={setFilter} onClear={() => setFilter("")} placeholder="Find a person" label="Find a person" />
        </div>
        <IconButton icon="plus" label="Add Person" onClick={() => setAdding("")} />
      </div>
      {adding !== null ? (
        <div className={styles.addRow}>
          <TextField
            variant="bordered"
            value={adding}
            onChange={setAdding}
            placeholder="Name"
            label="New person's name"
            autoFocus
            onBlur={commitAdd}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                commitAdd();
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                setAdding(null);
              }
            }}
          />
        </div>
      ) : null}
      <div ref={listRef} className={styles.listbox} role="listbox" aria-label="People" aria-activedescendant={personId ? `mt-person-${personId}` : undefined} tabIndex={0} onKeyDown={onKeyDown}>
        {people === null ? null : ordered.length === 0 ? (
          <div className={styles.listEmpty}>
            <span>{filter ? "No one matches" : "No people yet"}</span>
            {filter ? null : <span className={styles.listEmptySub}>Names appear here once a meeting has named speakers.</span>}
          </div>
        ) : (
          <>
            {shown.map(row)}
            {hidden.length ? <div className={styles.sectionHeader}>Hidden</div> : null}
            {hidden.map(row)}
          </>
        )}
      </div>
      <div className={styles.statusBar} role="status" aria-live="off">
        <span className="mt-tabular">{people ? `${shown.length} ${shown.length === 1 ? "person" : "people"}${hidden.length ? ` · ${hidden.length} hidden` : ""}` : ""}</span>
      </div>
    </div>
  );
}

export default PeopleList;
