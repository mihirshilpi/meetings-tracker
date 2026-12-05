/**
 * A person's page — column 3 while the People view is open: who they are (name
 * and the other names they have appeared under), every meeting they spoke in,
 * and what they said, filterable. Picking a meeting or a line opens it in the
 * library at that moment.
 */
import { useMemo, useState } from "react";
import { Avatar, Button, IconButton, PopoverSurface, SegmentedControl, Spinner, TextField } from "../../components/primitives";
import { Icon } from "../../icons";
import { mergePeople, removePerson, updatePerson, type PersonDetail, type PersonLine } from "../../ipc";
import { formatDuration, formatOffset, formatTime, lastSeenDay, relativeDay, titleOf } from "../../lib/format";
import { useAppActions, useAppStore } from "../../state";
import { MenuPopover, type MenuItem } from "../MeetingDetail/MenuPopover";
import styles from "./People.module.css";
import { personColour, usePeople, usePerson, usePersonLines } from "./usePeople";

type Tab = "meetings" | "lines";
const tabs = [
  { value: "meetings", label: "Meetings" },
  { value: "lines", label: "What they said" },
] as const;

function summaryLine(p: PersonDetail): string {
  if (p.meetings === 0) return "Hasn't spoken in a meeting yet";
  const parts = [`${p.meetings} meeting${p.meetings === 1 ? "" : "s"}`, `${formatDuration(p.speech_ms)} of speech`];
  if (p.last_meeting_at) parts.push(`last ${lastSeenDay(p.last_meeting_at)}`);
  return parts.join(" · ");
}

function groupByMeeting(lines: PersonLine[]): { id: string; title: string; when: string; lines: PersonLine[] }[] {
  const out: { id: string; title: string; when: string; lines: PersonLine[] }[] = [];
  for (const line of lines) {
    const last = out[out.length - 1];
    if (last && last.id === line.meeting_id) last.lines.push(line);
    else out.push({ id: line.meeting_id, title: line.meeting_title ?? "Teams call", when: `${relativeDay(line.meeting_started_at)}`, lines: [line] });
  }
  return out;
}

export function PersonPage() {
  const personId = useAppStore((s) => s.personId);
  const actions = useAppActions();
  const { person, missing } = usePerson(personId);
  const { people } = usePeople();
  const [tab, setTab] = useState<Tab>("meetings");
  const [query, setQuery] = useState("");
  const [renaming, setRenaming] = useState<string | null>(null);
  const [alias, setAlias] = useState<string | null>(null);
  const [menu, setMenu] = useState(false);
  const [merging, setMerging] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [moreEl, setMoreEl] = useState<HTMLButtonElement | null>(null);
  const lines = usePersonLines(personId, query, tab === "lines");
  const grouped = useMemo(() => groupByMeeting(lines.lines), [lines.lines]);

  // Per-person UI resets when another person opens.
  const [uiFor, setUiFor] = useState(personId);
  if (uiFor !== personId) {
    setUiFor(personId);
    setQuery("");
    setRenaming(null);
    setAlias(null);
    setMenu(false);
    setMerging(false);
    setConfirmRemove(false);
  }

  if (!personId || missing) {
    return (
      <div className={styles.page}>
        <div className={styles.strip} data-tauri-drag-region />
        <div className={styles.pageEmpty}>
          <span className={styles.pageEmptyGlyph}>
            <Icon name="person.2" size={32} style={{ width: 64, height: 64 }} />
          </span>
          <span>{missing ? "This person is no longer in the list" : "Choose a person"}</span>
        </div>
      </div>
    );
  }
  if (!person) {
    return (
      <div className={styles.page}>
        <div className={styles.strip} data-tauri-drag-region />
      </div>
    );
  }

  const fail = (what: string) => () => actions.announce(what);
  const commitRename = () => {
    const name = (renaming ?? "").trim();
    setRenaming(null);
    if (name && name !== person.name) void updatePerson(person.id, { name }).catch(fail("Couldn't rename"));
  };
  const commitAlias = () => {
    const name = (alias ?? "").trim();
    setAlias(null);
    if (name && !person.aliases.includes(name)) void updatePerson(person.id, { aliases: [...person.aliases, name] }).catch(fail("Couldn't add that name"));
  };
  const others = (people ?? []).filter((p) => p.id !== person.id);
  const menuItems: MenuItem[] = [
    { id: "rename", label: "Rename…" },
    { id: "alias", label: "Add Another Name…" },
    { id: "merge", label: "Merge Into…", disabled: others.length === 0 },
    { id: "hide", label: person.hidden ? "Show in People" : "Hide from People", separatorBefore: true },
    { id: "remove", label: "Remove…", destructive: true, separatorBefore: true },
  ];

  return (
    <div className={styles.page}>
      <div className={styles.strip} data-tauri-drag-region>
        <div className={styles.headRow}>
          <Avatar name={person.name} colourIndex={personColour(person.id)} size={32} />
          {renaming === null ? (
            <button type="button" className={styles.name} onClick={() => setRenaming(person.name)} title="Rename">
              <span className="mt-truncate">{person.name}</span>
            </button>
          ) : (
            <input
              className={[styles.name, styles.nameInput].join(" ")}
              value={renaming}
              autoFocus
              aria-label="Name"
              onChange={(e) => setRenaming(e.target.value)}
              onFocus={(e) => e.currentTarget.select()}
              onBlur={commitRename}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitRename();
                else if (e.key === "Escape") {
                  e.stopPropagation();
                  setRenaming(null);
                }
              }}
            />
          )}
          <span className={styles.spacer} />
          <IconButton ref={setMoreEl} icon="ellipsis.circle" label="More" onClick={() => setMenu(true)} />
        </div>
      </div>

      <div className={styles.meta}>
        <span>{summaryLine(person)}</span>
        {person.aliases.length > 0 || alias !== null ? (
          <span className={styles.aliases}>
            <span className={styles.aliasLabel}>Also appears as</span>
            {person.aliases.map((a) => (
              <span key={a} className={styles.alias}>
                {a}
                <button
                  type="button"
                  className={styles.aliasRemove}
                  aria-label={`Remove the name ${a}`}
                  title="Remove this name"
                  onClick={() => void updatePerson(person.id, { aliases: person.aliases.filter((x) => x !== a) }).catch(fail("Couldn't remove that name"))}
                >
                  <Icon name="xmark" size={12} />
                </button>
              </span>
            ))}
            {alias !== null ? (
              <input
                className={styles.aliasInput}
                value={alias}
                autoFocus
                placeholder="Another name"
                aria-label="Another name for this person"
                onChange={(e) => setAlias(e.target.value)}
                onBlur={commitAlias}
                onKeyDown={(e) => {
                  if (e.key === "Enter") commitAlias();
                  else if (e.key === "Escape") {
                    e.stopPropagation();
                    setAlias(null);
                  }
                }}
              />
            ) : null}
          </span>
        ) : null}
      </div>

      <div className={styles.tabs}>
        <SegmentedControl value={tab} options={tabs} onChange={setTab} label="Show" size="small" />
        {tab === "lines" ? (
          <div className={styles.lineFilter}>
            <TextField variant="search" value={query} onChange={setQuery} onClear={() => setQuery("")} placeholder={`Search what ${person.name.split(" ")[0]} said`} label="Search their lines" />
          </div>
        ) : null}
      </div>
      <div className={styles.hairline} />

      {tab === "meetings" ? (
        <div className={styles.scroll} role="list" aria-label={`Meetings with ${person.name}`}>
          {person.history.length === 0 ? (
            <div className={styles.pageEmpty}>
              <span>No meetings yet</span>
              <span className={styles.pageEmptySub}>They appear here once a meeting names them as a speaker.</span>
            </div>
          ) : (
            person.history.map((h) => (
              <button key={h.meeting.id} type="button" role="listitem" className={styles.meetingRow} onClick={() => actions.openMeetingAt(h.meeting.id)}>
                <span className={styles.meetingMain}>
                  <span className={[styles.meetingTitle, "mt-truncate"].join(" ")}>{titleOf(h.meeting)}</span>
                  <span className={[styles.meetingMeta, "mt-truncate"].join(" ")}>
                    {relativeDay(h.meeting.started_at)} · {formatTime(h.meeting.started_at)} · {formatDuration(h.meeting.duration_ms)}
                  </span>
                </span>
                <span className={styles.meetingSide}>
                  {h.lines} line{h.lines === 1 ? "" : "s"} · {formatDuration(h.speech_ms)}
                </span>
                <span className={styles.chevron} aria-hidden>
                  <Icon name="chevron.right" size={12} />
                </span>
              </button>
            ))
          )}
        </div>
      ) : (
        <div className={styles.scroll}>
          {lines.lines.length === 0 ? (
            <div className={styles.pageEmpty}>{lines.loading ? <Spinner /> : <span>{query.trim() ? "Nothing they said matches" : "Nothing said yet"}</span>}</div>
          ) : (
            <>
              {grouped.map((g, gi) => (
                <section key={`${g.id}:${gi}`} className={styles.lineGroup} aria-label={g.title}>
                  <button type="button" className={styles.lineGroupHead} onClick={() => actions.openMeetingAt(g.id)}>
                    <span className="mt-truncate">{g.title}</span>
                    <span className={styles.lineGroupWhen}>{g.when}</span>
                  </button>
                  {g.lines.map((line) => (
                    <button key={line.segment_id} type="button" className={styles.line} onClick={() => actions.openMeetingAt(line.meeting_id, line.offset_ms)} title="Open at this moment">
                      <span className={styles.lineTime}>{formatOffset(line.offset_ms)}</span>
                      <span className={styles.lineText}>{line.text}</span>
                    </button>
                  ))}
                </section>
              ))}
              <div className={styles.linesFoot}>
                <span>
                  {lines.lines.length} of {lines.total} line{lines.total === 1 ? "" : "s"}
                </span>
                {lines.lines.length < lines.total ? (
                  <Button kind="standard" onClick={lines.more} disabled={lines.loading}>
                    Show More
                  </Button>
                ) : null}
              </div>
            </>
          )}
        </div>
      )}

      <MenuPopover
        anchorEl={moreEl}
        open={menu}
        onClose={() => setMenu(false)}
        label={`More for ${person.name}`}
        items={menuItems}
        onPick={(id) => {
          if (id === "rename") setRenaming(person.name);
          else if (id === "alias") setAlias("");
          else if (id === "merge") setMerging(true);
          else if (id === "hide") void updatePerson(person.id, { hidden: !person.hidden }).catch(fail("Couldn't change that"));
          else if (id === "remove") setConfirmRemove(true);
        }}
      />

      <PopoverSurface anchorEl={moreEl} open={merging} onClose={() => setMerging(false)} width={260} placement="bottom" label="Merge into another person">
        <div className={styles.popover}>
          <span className={styles.popoverTitle}>Merge {person.name} into</span>
          <span className={styles.popoverBody}>Their meetings and lines move to the person you pick. {person.name} becomes another name for them.</span>
          <div className={styles.mergeList} role="listbox" aria-label="People">
            {others.map((p) => (
              <button
                key={p.id}
                type="button"
                role="option"
                aria-selected={false}
                className={styles.mergeRow}
                onClick={() => {
                  setMerging(false);
                  void mergePeople(p.id, person.id)
                    .then((kept) => actions.selectPerson(kept.id))
                    .catch(fail("Couldn't merge"));
                }}
              >
                <Avatar name={p.name} colourIndex={personColour(p.id)} size={20} />
                <span className="mt-truncate">{p.name}</span>
              </button>
            ))}
          </div>
        </div>
      </PopoverSurface>

      <PopoverSurface anchorEl={moreEl} open={confirmRemove} onClose={() => setConfirmRemove(false)} width={260} placement="bottom" label="Remove person">
        <div className={styles.popover}>
          <span className={styles.popoverTitle}>Remove {person.name}?</span>
          <span className={styles.popoverBody}>They leave the People list and won't be added again. Their meetings and transcripts are not changed.</span>
          <div className={styles.popoverButtons}>
            <Button kind="standard" onClick={() => setConfirmRemove(false)}>
              Cancel
            </Button>
            <Button
              kind="destructive"
              onClick={() => {
                setConfirmRemove(false);
                void removePerson(person.id)
                  .then(() => actions.selectPerson(null))
                  .catch(fail("Couldn't remove"));
              }}
            >
              Remove
            </Button>
          </div>
        </div>
      </PopoverSurface>
    </div>
  );
}

export default PersonPage;
