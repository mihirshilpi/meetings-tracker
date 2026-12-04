import { useCallback, useEffect, useRef, useState } from "react";
import { getPerson, getPersonLines, listPeople, type PersonDetail, type PersonLine, type PersonSummary } from "../../ipc";
import { useBackendEvent } from "../../state";

/** Stable colour for a person's avatar (0–7), from their id. */
export function personColour(id: string): number {
  let h = 0;
  for (let i = 0; i < id.length; i += 1) h = (h * 31 + id.charCodeAt(i)) >>> 0;
  return h % 8;
}

/** Everyone, newest activity first. Reloads when people or meetings change. */
export function usePeople(): { people: PersonSummary[] | null; reload: () => void } {
  const [people, setPeople] = useState<PersonSummary[] | null>(null);
  const [nonce, setNonce] = useState(0);
  const reload = useCallback(() => setNonce((n) => n + 1), []);
  useEffect(() => {
    let alive = true;
    listPeople()
      .then((p) => {
        if (alive) setPeople(p);
      })
      .catch(() => {
        if (alive) setPeople([]);
      });
    return () => {
      alive = false;
    };
  }, [nonce]);
  useBackendEvent("people://changed", reload);
  useBackendEvent("meeting://ready", reload);
  useBackendEvent("meeting://deleted", reload);
  useBackendEvent("meeting://speakers_updated", reload);
  return { people, reload };
}

/** One person's page; null while loading, `missing` when they no longer exist. */
export function usePerson(id: string | null): { person: PersonDetail | null; missing: boolean } {
  const [state, setState] = useState<{ id: string | null; person: PersonDetail | null; missing: boolean }>({ id: null, person: null, missing: false });
  const [nonce, setNonce] = useState(0);
  const reload = useCallback(() => setNonce((n) => n + 1), []);
  useEffect(() => {
    if (!id) return;
    let alive = true;
    getPerson(id)
      .then((person) => {
        if (alive) setState({ id, person, missing: false });
      })
      .catch(() => {
        if (alive) setState({ id, person: null, missing: true });
      });
    return () => {
      alive = false;
    };
  }, [id, nonce]);
  useBackendEvent("people://changed", reload);
  useBackendEvent("meeting://ready", reload);
  useBackendEvent("meeting://speakers_updated", reload);
  if (state.id !== id) return { person: null, missing: false };
  return { person: state.person, missing: state.missing };
}

const PAGE = 100;

/** A person's lines, filtered by `query` (debounced), loaded a page at a time. */
export function usePersonLines(id: string | null, query: string, enabled: boolean): { lines: PersonLine[]; total: number; loading: boolean; more: () => void } {
  const [state, setState] = useState<{ key: string; lines: PersonLine[]; total: number; loading: boolean }>({ key: "", lines: [], total: 0, loading: false });
  const key = `${id ?? ""}\u0000${query.trim()}`;
  const seq = useRef(0);
  useEffect(() => {
    if (!id || !enabled) return;
    const mine = (seq.current += 1);
    const t = setTimeout(() => {
      setState((s) => (s.key === key ? { ...s, loading: true } : { key, lines: [], total: 0, loading: true }));
      getPersonLines(id, query.trim() || undefined, PAGE, 0)
        .then((r) => {
          if (seq.current === mine) setState({ key, lines: r.lines, total: r.total, loading: false });
        })
        .catch(() => {
          if (seq.current === mine) setState({ key, lines: [], total: 0, loading: false });
        });
    }, 120);
    return () => clearTimeout(t);
  }, [id, query, key, enabled]);
  const more = useCallback(() => {
    if (!id) return;
    const mine = (seq.current += 1);
    const from = state.lines.length;
    setState((s) => ({ ...s, loading: true }));
    getPersonLines(id, query.trim() || undefined, PAGE, from)
      .then((r) => {
        if (seq.current === mine) setState((s) => ({ key: s.key, lines: [...s.lines, ...r.lines], total: r.total, loading: false }));
      })
      .catch(() => {
        if (seq.current === mine) setState((s) => ({ ...s, loading: false }));
      });
  }, [id, query, state.lines.length]);
  if (state.key !== key) return { lines: [], total: 0, loading: enabled, more };
  return { lines: state.lines, total: state.total, loading: state.loading, more };
}
