/**
 * Live feed IPC (docs/LIVE-FEED.md): settings for the feed that local agents
 * read, and the cards those agents show. Kept apart from the main typed
 * surface in `./types` because it is its own small contract; in a plain
 * browser (`npm run dev`) an in-memory stand-in answers instead of Tauri.
 */
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";

export interface LiveConfig {
  enabled: boolean;
  port: number;
  token: string;
  include_partials: boolean;
  jsonl: boolean;
  webhook_url: string | null;
  cards: boolean;
  hide_cards_from_capture: boolean;
}

export interface LiveStatus {
  enabled: boolean;
  running: boolean;
  port: number;
  base_url: string;
  ws_url: string;
  sse_url: string;
  jsonl_path: string;
  endpoint_path: string;
  clients: number;
  error: string | null;
}

export interface LiveFeedInfo {
  config: LiveConfig;
  status: LiveStatus;
  meeting_live: boolean;
}

export type CardKind = "info" | "answer" | "alert" | "action";

export interface CardAction {
  id: string;
  label: string;
  url?: string;
}

export interface AgentCard {
  id: string;
  created_at: string;
  updated_at: string;
  meeting_id: string | null;
  kind: CardKind;
  title: string;
  body: string | null;
  url: string | null;
  actions: CardAction[];
  source: string | null;
  expires_at: string | null;
  dedupe_key: string | null;
  segment_id: string | null;
  dismissed: boolean;
}

export interface CardDismissed {
  id: string;
  by: "user" | "agent" | "expired";
}

interface LiveEvents {
  "agent://card": AgentCard;
  "agent://card_dismissed": CardDismissed;
  "live://changed": LiveFeedInfo;
}

type Unsubscribe = () => void;

const inTauri = (): boolean => typeof window !== "undefined" && window.__TAURI_INTERNALS__ !== undefined;

/* ───────────── Browser stand-in ───────────── */

const mockListeners = new Map<string, Set<(payload: unknown) => void>>();
const mockEmit = <E extends keyof LiveEvents>(event: E, payload: LiveEvents[E]): void => {
  mockListeners.get(event)?.forEach((fn) => fn(payload));
};

const mock = {
  config: {
    enabled: false,
    port: 47821,
    token: "mt_3f9a1c07b2d84e6f9a0c5d7e1b3f4a6c8d0e2f4a6b8c0d2e",
    include_partials: true,
    jsonl: true,
    webhook_url: null,
    cards: true,
    hide_cards_from_capture: true,
  } as LiveConfig,
  cards: [] as AgentCard[],
  next: 1,
};

function mockInfo(): LiveFeedInfo {
  const c = mock.config;
  const base = `http://127.0.0.1:${c.port}`;
  const dir = "/Users/you/Library/Application Support/MeetingsTracker/live";
  return {
    config: { ...c },
    status: {
      enabled: c.enabled,
      running: c.enabled && c.port !== 5000,
      port: c.port,
      base_url: base,
      ws_url: `ws://127.0.0.1:${c.port}/v1/ws`,
      sse_url: `${base}/v1/events`,
      jsonl_path: `${dir}/feed.jsonl`,
      endpoint_path: `${dir}/endpoint.json`,
      clients: c.enabled ? 1 : 0,
      error: c.enabled && c.port === 5000 ? "Port 5000 is in use by another app. Choose a different port." : null,
    },
    meeting_live: false,
  };
}

/** Browser only: put a card up as an agent would (used by the mock and by `?demo` on the cards page). */
export function mockPostCard(card: Partial<AgentCard> & { title: string }): AgentCard {
  const now = new Date().toISOString();
  const full: AgentCard = {
    id: `card_${mock.next++}`,
    created_at: now,
    updated_at: now,
    meeting_id: null,
    kind: "info",
    body: null,
    url: null,
    actions: [],
    source: null,
    expires_at: null,
    dedupe_key: null,
    segment_id: null,
    dismissed: false,
    ...card,
  };
  mock.cards.push(full);
  mockEmit("agent://card", full);
  return full;
}

async function mockInvoke(command: string, args?: Record<string, unknown>): Promise<unknown> {
  switch (command) {
    case "get_live_feed":
      return mockInfo();
    case "set_live_feed": {
      const next = args?.["config"] as LiveConfig;
      if (next.port < 1024 || next.port > 65535) throw { code: "invalid", message: "port must be between 1024 and 65535" };
      if (next.webhook_url && !/^https?:\/\//.test(next.webhook_url)) {
        throw { code: "invalid", message: "webhook address must start with http:// or https://" };
      }
      mock.config = { ...next, webhook_url: next.webhook_url?.trim() || null };
      mockEmit("live://changed", mockInfo());
      return mockInfo();
    }
    case "regenerate_live_token": {
      const hex = Array.from({ length: 48 }, () => Math.floor(Math.random() * 16).toString(16)).join("");
      mock.config = { ...mock.config, token: `mt_${hex}` };
      mockEmit("live://changed", mockInfo());
      return mockInfo();
    }
    case "get_agent_cards":
      return mock.cards.filter((c) => !c.dismissed);
    case "dismiss_agent_card": {
      const c = mock.cards.find((x) => x.id === args?.["id"]);
      if (c && !c.dismissed) {
        c.dismissed = true;
        mockEmit("agent://card_dismissed", { id: c.id, by: "user" });
      }
      return undefined;
    }
    case "show_test_card":
      mockPostCard({
        kind: "answer",
        title: "This is what a card looks like",
        body: "Your agent can show an answer, a link or a reminder here while you are in a meeting.",
        source: "Meetings Tracker",
        expires_at: new Date(Date.now() + 20_000).toISOString(),
        dedupe_key: "test-card",
      });
      return undefined;
    default:
      return undefined;
  }
}

/* ───────────── Transport ───────────── */

function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return (inTauri() ? tauriInvoke<T>(command, args) : (mockInvoke(command, args) as Promise<T>));
}

export function subscribeLive<E extends keyof LiveEvents>(event: E, handler: (payload: LiveEvents[E]) => void): Unsubscribe {
  if (!inTauri()) {
    const set = mockListeners.get(event) ?? new Set();
    mockListeners.set(event, set);
    const fn = handler as (payload: unknown) => void;
    set.add(fn);
    return () => set.delete(fn);
  }
  let disposed = false;
  let unlisten: (() => void) | null = null;
  void tauriListen<LiveEvents[E]>(event, (e) => {
    if (!disposed) handler(e.payload);
  }).then((fn) => {
    if (disposed) fn();
    else unlisten = fn;
  });
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/* ───────────── Commands ───────────── */

export const getLiveFeed = (): Promise<LiveFeedInfo> => call("get_live_feed");
export const setLiveFeed = (config: LiveConfig): Promise<LiveFeedInfo> => call("set_live_feed", { config });
export const regenerateLiveToken = (): Promise<LiveFeedInfo> => call("regenerate_live_token");
export const revealLiveFolder = (): Promise<void> => call("reveal_live_folder");
export const showTestCard = (): Promise<void> => call("show_test_card");
export const getAgentCards = (): Promise<AgentCard[]> => call("get_agent_cards");
export const dismissAgentCard = (id: string): Promise<void> => call("dismiss_agent_card", { id });
export const agentCardAction = (id: string, actionId: string): Promise<void> => call("agent_card_action", { id, actionId });
export const openAgentCard = (id: string): Promise<void> => call("open_agent_card", { id });
export const setCardsPanelHeight = (height: number): Promise<void> => call("set_cards_panel_height", { height });

/** The message of a rejected command (`{code, message}` from Rust, or an Error). */
export function liveErrorMessage(err: unknown): string {
  if (err && typeof err === "object" && "message" in err) return String((err as { message: unknown }).message);
  return String(err);
}

/** `mt_3f9a…0d2e`: enough to recognise the token without showing it to someone looking at the screen. */
export function maskToken(token: string): string {
  if (token.length <= 12) return "••••••••";
  return `${token.slice(0, 7)}…${token.slice(-4)}`;
}
