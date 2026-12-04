/**
 * Pure helpers for the agent-card stack (docs/LIVE-FEED.md, "Cards"): which
 * cards are shown, in what order, and how each kind looks.
 */
import type { IconName } from "../../icons";
import type { AgentCard, CardKind } from "../../ipc/live";

/** Cards shown at once; older ones wait behind a "+N more" line. */
export const VISIBLE_CARDS = 3;

export interface KindStyle {
  icon: IconName;
  /** Tint of the icon disc. */
  tint: string;
  /** Read by VoiceOver before the title. */
  label: string;
}

export const kindStyles: Record<CardKind, KindStyle> = {
  info: { icon: "info.circle", tint: "#0A84FF", label: "Note" },
  answer: { icon: "sparkle", tint: "#BF5AF2", label: "Answer" },
  alert: { icon: "exclamationmark.triangle.fill", tint: "#FF9F0A", label: "Alert" },
  action: { icon: "checkmark.circle.fill", tint: "#30D158", label: "Action" },
};

/** Adds or replaces (same id: an agent refined its card) and keeps arrival order. */
export function upsert(cards: readonly AgentCard[], card: AgentCard): AgentCard[] {
  const i = cards.findIndex((c) => c.id === card.id);
  if (i === -1) return [...cards, card];
  const next = cards.slice();
  next[i] = card;
  return next;
}

export function remove(cards: readonly AgentCard[], id: string): AgentCard[] {
  return cards.filter((c) => c.id !== id);
}

export function isExpired(card: AgentCard, now: number): boolean {
  return card.expires_at !== null && Date.parse(card.expires_at) <= now;
}

/** Newest first, at most `VISIBLE_CARDS`, plus how many are waiting. */
export function visibleStack(cards: readonly AgentCard[], now: number): { shown: AgentCard[]; hidden: number } {
  const live = cards.filter((c) => !c.dismissed && !isExpired(c, now));
  const newestFirst = live.slice().reverse();
  return { shown: newestFirst.slice(0, VISIBLE_CARDS), hidden: Math.max(0, newestFirst.length - VISIBLE_CARDS) };
}

/** "example.com" for the link line under a card. */
export function hostOf(url: string): string {
  try {
    return new URL(url).host.replace(/^www\./, "");
  } catch {
    return url;
  }
}
