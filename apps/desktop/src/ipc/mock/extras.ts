/**
 * Mock side of transcript editing, marks, vocabulary, people and automation.
 * Mirrors what `commands/extras.rs` does closely enough to build the screens in
 * a browser: same commands, same events, in-memory state.
 */
import type {
  Automation,
  CommandArgs,
  CommandName,
  Mark,
  Person,
  PersonDetail,
  PersonLine,
  PersonMeeting,
  PersonSummary,
  Segment,
  Term,
  TermSuggestion,
  VocabularyView,
} from "../types";
import type { EventBus } from "./bus";
import { summaryOf, type MockMeeting } from "./dataset";

export const NOT_HANDLED: unique symbol = Symbol("not handled");

export interface ExtrasDeps {
  bus: EventBus;
  meetings: () => MockMeeting[];
  /** The live meeting's id and elapsed offset, when one is recording. */
  livePosition: () => { id: string; offsetMs: number } | null;
  reject: (code: "not_found" | "io", message: string) => Error;
}

const personKey = (name: string): string => name.trim().toLowerCase().replace(/\s+/g, " ");
const personId = (name: string): string => `p_${personKey(name).replace(/[^a-z0-9]+/g, "_")}`;
const isRealName = (name: string | null): name is string => name !== null && name !== "Me" && !/^Speaker \d+$/.test(name);

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function createExtras({ bus, meetings, livePosition, reject }: ExtrasDeps) {
  let terms: Term[] = [
    { term: "Orukeet", sounds_like: ["oru keet", "aura keet"], enabled: true, source: "user" },
    { term: "RiskSpan", sounds_like: ["risk span"], enabled: true, source: "user" },
    { term: "Kubernetes", sounds_like: [], enabled: false, source: "user" },
  ];
  let suggestions: TermSuggestion[] = [{ term: "Hermes", sounds_like: ["her miss"], count: 3 }];
  let automation: Automation = {
    mark_shortcut: "Control+Alt+Super+K",
    auto_export_enabled: false,
    auto_export_dir: "",
    auto_export_format: "markdown",
    auto_export_template: "{date} {title}",
    auto_export_frames: true,
    meeting_ended_command: "",
    meeting_ended_webhook: "",
  };
  const marks = new Map<string, Mark[]>();
  const overrides = new Map<string, Person>();
  const removed = new Set<string>();
  let markSeq = 0;

  const first = meetings()[0];
  if (first) {
    const at = (i: number) => first.segments[Math.min(first.segments.length - 1, i)]?.offset_ms ?? 0;
    marks.set(first.detail.id, [
      { id: "mk_seed1", offset_ms: at(6), note: "Follow up on the budget number", created_at: first.detail.started_at },
      { id: "mk_seed2", offset_ms: at(22), created_at: first.detail.started_at },
    ]);
  }

  const find = (id: string): MockMeeting => {
    const m = meetings().find((x) => x.detail.id === id);
    if (!m) throw reject("not_found", `No meeting ${id}`);
    return m;
  };

  const vocabularyView = (): VocabularyView => ({ terms: terms.map((t) => ({ ...t })), suggestions: suggestions.map((s) => ({ ...s })), near_miss: true });

  /* ───────── people ───────── */

  const people = (): Person[] => {
    const byId = new Map<string, Person>();
    for (const m of meetings()) {
      for (const sp of m.detail.speakers) {
        if (!isRealName(sp.name)) continue;
        const id = personId(sp.name);
        if (removed.has(id) || byId.has(id)) continue;
        byId.set(id, { id, name: sp.name, aliases: [], hidden: false, manual: false, created_at: m.detail.started_at });
      }
    }
    for (const [id, p] of overrides) byId.set(id, { ...p });
    // A merged-away person appears as an alias of another: drop the derived entry.
    const aliasKeys = new Set([...byId.values()].flatMap((p) => p.aliases.map(personKey)));
    return [...byId.values()].filter((p) => !aliasKeys.has(personKey(p.name)));
  };

  const namesOf = (p: Person): Set<string> => new Set([p.name, ...p.aliases].map(personKey));

  const tally = (p: Person): { history: PersonMeeting[]; lines: PersonLine[] } => {
    const names = namesOf(p);
    const history: PersonMeeting[] = [];
    const lines: PersonLine[] = [];
    for (const m of meetings()) {
      const keys = new Set(m.detail.speakers.filter((sp) => sp.name !== null && names.has(personKey(sp.name))).map((sp) => sp.key));
      if (keys.size === 0) continue;
      let count = 0;
      let speech = 0;
      for (const seg of m.segments) {
        if (!keys.has(seg.speaker_key)) continue;
        count += 1;
        speech += seg.duration_ms;
        lines.push({ meeting_id: m.detail.id, meeting_title: m.detail.title, meeting_started_at: m.detail.started_at, segment_id: seg.id, offset_ms: seg.offset_ms, text: seg.text });
      }
      history.push({ meeting: summaryOf(m.detail), lines: count, speech_ms: speech });
    }
    history.sort((a, b) => b.meeting.started_at.localeCompare(a.meeting.started_at));
    lines.sort((a, b) => b.meeting_started_at.localeCompare(a.meeting_started_at) || a.offset_ms - b.offset_ms);
    return { history, lines };
  };

  const summarise = (p: Person): PersonSummary => {
    const t = tally(p);
    return {
      ...p,
      meetings: t.history.length,
      lines: t.lines.length,
      speech_ms: t.history.reduce((a, h) => a + h.speech_ms, 0),
      last_meeting_at: t.history[0]?.meeting.started_at ?? null,
    };
  };

  const getPersonOrThrow = (id: string): Person => {
    const p = people().find((x) => x.id === id);
    if (!p) throw reject("not_found", `No person ${id}`);
    return p;
  };

  /* ───────── transcript edits ───────── */

  const emitEdited = (meetingId: string, segments: Segment[], deleted: string[]) =>
    bus.emit("meeting://transcript_edited", { meeting_id: meetingId, segments: segments.map((s) => ({ ...s })), deleted });

  const replaceSegment = (m: MockMeeting, next: Segment) => {
    const i = m.segments.findIndex((s) => s.id === next.id);
    if (i >= 0) m.segments[i] = next;
  };

  const correct = (text: string): string => {
    let out = text;
    for (const t of terms) {
      if (!t.enabled) continue;
      for (const variant of [t.term, ...t.sounds_like]) {
        if (!variant.trim()) continue;
        out = out.replace(new RegExp(`\\b${escapeRegExp(variant)}\\b`, "gi"), t.term);
      }
    }
    return out;
  };

  const emitMarks = (id: string) => bus.emit("meeting://marks_changed", { meeting_id: id, marks: (marks.get(id) ?? []).map((x) => ({ ...x })) });

  function dispatch<K extends CommandName>(command: K, raw: CommandArgs<K>): unknown {
    switch (command) {
      case "edit_segment_text": {
        const { id, segment_id, text } = raw as CommandArgs<"edit_segment_text">;
        const m = find(id);
        const seg = m.segments.find((s) => s.id === segment_id);
        if (!seg) throw reject("not_found", "No such line");
        const clean = text.replace(/\s+/g, " ").trim();
        if (!clean) throw reject("io", "A line can't be empty. Delete it instead.");
        if (clean === seg.text) return { ...seg };
        const original = seg.asr_text ?? seg.text;
        const next: Segment = { ...seg, text: clean };
        if (clean === original) delete next.asr_text;
        else next.asr_text = original;
        replaceSegment(m, next);
        emitEdited(id, [next], []);
        return { ...next };
      }
      case "revert_segment_text": {
        const { id, segment_id } = raw as CommandArgs<"revert_segment_text">;
        const m = find(id);
        const seg = m.segments.find((s) => s.id === segment_id);
        if (!seg) throw reject("not_found", "No such line");
        if (seg.asr_text === undefined) return { ...seg };
        const next: Segment = { ...seg, text: seg.asr_text };
        delete next.asr_text;
        replaceSegment(m, next);
        emitEdited(id, [next], []);
        return { ...next };
      }
      case "delete_segments": {
        const { id, segment_ids } = raw as CommandArgs<"delete_segments">;
        const m = find(id);
        const gone = new Set(segment_ids);
        const deleted = m.segments.filter((s) => gone.has(s.id)).map((s) => s.id);
        m.segments = m.segments.filter((s) => !gone.has(s.id));
        for (const sp of m.detail.speakers) {
          const own = m.segments.filter((s) => s.speaker_key === sp.key);
          sp.segment_count = own.length;
          sp.speech_ms = own.reduce((a, s) => a + s.duration_ms, 0);
        }
        if (deleted.length) emitEdited(id, [], deleted);
        return undefined;
      }
      case "list_marks": {
        const { id } = raw as CommandArgs<"list_marks">;
        return (marks.get(id) ?? []).map((x) => ({ ...x }));
      }
      case "add_mark": {
        const { id, offset_ms, note } = raw as CommandArgs<"add_mark">;
        const live = livePosition();
        const offset = offset_ms ?? (live && live.id === id ? live.offsetMs : null);
        if (offset === null) return null;
        markSeq += 1;
        const mark: Mark = { id: `mk_${Date.now().toString(36)}_${markSeq}`, offset_ms: Math.round(offset), created_at: new Date().toISOString(), ...(note?.trim() ? { note: note.trim() } : {}) };
        const list = [...(marks.get(id) ?? []), mark].sort((a, b) => a.offset_ms - b.offset_ms);
        marks.set(id, list);
        bus.emit("meeting://mark_added", { meeting_id: id, ...mark });
        emitMarks(id);
        return { ...mark };
      }
      case "set_mark_note": {
        const { id, mark_id, note } = raw as CommandArgs<"set_mark_note">;
        const list = marks.get(id) ?? [];
        const mark = list.find((x) => x.id === mark_id);
        if (!mark) throw reject("not_found", "No such mark");
        const clean = note?.trim().slice(0, 280) ?? "";
        if (clean) mark.note = clean;
        else delete mark.note;
        emitMarks(id);
        return { ...mark };
      }
      case "delete_mark": {
        const { id, mark_id } = raw as CommandArgs<"delete_mark">;
        marks.set(id, (marks.get(id) ?? []).filter((x) => x.id !== mark_id));
        emitMarks(id);
        return undefined;
      }

      case "get_vocabulary":
        return vocabularyView();
      case "set_vocabulary": {
        const next = (raw as CommandArgs<"set_vocabulary">).terms;
        const seen = new Set<string>();
        terms = [];
        for (const t of next) {
          const term = t.term.trim();
          const key = term.toLowerCase();
          if (!term || seen.has(key)) continue;
          seen.add(key);
          terms.push({ ...t, term, sounds_like: [...new Set(t.sounds_like.map((x) => x.trim()).filter(Boolean))] });
        }
        suggestions = suggestions.filter((s) => !seen.has(s.term.toLowerCase()));
        bus.emit("vocabulary://changed", undefined);
        return vocabularyView();
      }
      case "dismiss_vocabulary_suggestion": {
        const { term } = raw as CommandArgs<"dismiss_vocabulary_suggestion">;
        suggestions = suggestions.filter((s) => s.term !== term);
        bus.emit("vocabulary://changed", undefined);
        return vocabularyView();
      }
      case "apply_vocabulary_to_past": {
        let touchedMeetings = 0;
        let touchedLines = 0;
        for (const m of meetings()) {
          const changed: Segment[] = [];
          for (const seg of m.segments) {
            const fixed = correct(seg.text);
            if (fixed === seg.text) continue;
            const next: Segment = { ...seg, text: fixed, asr_text: seg.asr_text ?? seg.text };
            replaceSegment(m, next);
            changed.push(next);
          }
          if (changed.length) {
            touchedMeetings += 1;
            touchedLines += changed.length;
            emitEdited(m.detail.id, changed, []);
          }
        }
        return { meetings: touchedMeetings, lines: touchedLines };
      }

      case "list_people":
        return people()
          .map(summarise)
          .sort((a, b) => (b.last_meeting_at ?? "").localeCompare(a.last_meeting_at ?? "") || a.name.localeCompare(b.name));
      case "get_person": {
        const p = getPersonOrThrow((raw as CommandArgs<"get_person">).id);
        return { ...summarise(p), history: tally(p).history } satisfies PersonDetail;
      }
      case "get_person_lines": {
        const { id, query, limit, offset } = raw as CommandArgs<"get_person_lines">;
        const words = (query ?? "").toLowerCase().split(/\s+/).filter(Boolean);
        const all = tally(getPersonOrThrow(id)).lines.filter((l) => {
          const lower = l.text.toLowerCase();
          return words.every((w) => lower.includes(w));
        });
        const from = offset ?? 0;
        return { lines: all.slice(from, from + (limit ?? 100)), total: all.length };
      }
      case "add_person": {
        const name = (raw as CommandArgs<"add_person">).name.trim();
        if (!name) throw reject("io", "A person needs a name");
        const id = personId(name);
        removed.delete(id);
        const p: Person = { id, name, aliases: [], hidden: false, manual: true, created_at: new Date().toISOString() };
        overrides.set(id, p);
        bus.emit("people://changed", undefined);
        return { ...p };
      }
      case "update_person": {
        const { id, name, aliases, hidden } = raw as CommandArgs<"update_person">;
        const p = { ...getPersonOrThrow(id) };
        if (name !== undefined && name.trim() && name.trim() !== p.name) {
          // The old name stays as an alias so past meetings still count.
          p.aliases = [...new Set([...p.aliases, p.name])];
          p.name = name.trim();
        }
        if (aliases !== undefined) p.aliases = [...new Set(aliases.map((a) => a.trim()).filter((a) => a && personKey(a) !== personKey(p.name)))];
        if (hidden !== undefined) p.hidden = hidden;
        overrides.set(id, p);
        bus.emit("people://changed", undefined);
        return { ...p };
      }
      case "merge_people": {
        const { into, from } = raw as CommandArgs<"merge_people">;
        const a = { ...getPersonOrThrow(into) };
        const b = getPersonOrThrow(from);
        a.aliases = [...new Set([...a.aliases, b.name, ...b.aliases])].filter((x) => personKey(x) !== personKey(a.name));
        overrides.set(into, a);
        overrides.delete(from);
        removed.add(from);
        bus.emit("people://changed", undefined);
        return { ...a };
      }
      case "remove_person": {
        const { id } = raw as CommandArgs<"remove_person">;
        overrides.delete(id);
        removed.add(id);
        bus.emit("people://changed", undefined);
        return undefined;
      }

      case "get_automation":
        return { ...automation };
      case "set_automation": {
        automation = { ...automation, ...(raw as CommandArgs<"set_automation">) };
        bus.emit("automation://changed", { ...automation });
        return { ...automation };
      }
      case "choose_export_folder":
        return "~/Documents/Meeting notes";
      case "export_now": {
        if (!automation.auto_export_dir) return null;
        const m = find((raw as CommandArgs<"export_now">).id);
        return `${automation.auto_export_dir}/${m.detail.started_at.slice(0, 10)} ${m.detail.title ?? "Teams call"}.md`;
      }
      case "export_all":
        return { exported: automation.auto_export_dir ? meetings().length : 0, failed: 0 };
      case "test_meeting_hook": {
        const newest = meetings()[0];
        if (!newest) throw reject("not_found", "There is no meeting to test with yet");
        return {
          meeting_id: newest.detail.id,
          command: automation.meeting_ended_command ? { ok: true, detail: "Finished in 0.1 s", output: "" } : null,
          webhook: automation.meeting_ended_webhook ? { ok: true, detail: "200 OK", output: "" } : null,
        };
      }
      default:
        return NOT_HANDLED;
    }
  }

  return { dispatch };
}
