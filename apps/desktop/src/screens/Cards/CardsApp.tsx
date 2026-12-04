/**
 * The agent-card panel (docs/LIVE-FEED.md, "Cards"): a transparent, always-on-top
 * panel under the HUD that stacks the cards local agents post during a meeting.
 * The page reports its own height so the native panel is exactly as tall as the
 * stack and never covers anything else; with no cards it reports 0 and hides.
 */
import { AnimatePresence, motion } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Button, Material } from "../../components/primitives";
import { Icon } from "../../icons";
import {
  agentCardAction,
  dismissAgentCard,
  getAgentCards,
  mockPostCard,
  openAgentCard,
  setCardsPanelHeight,
  subscribeLive,
  type AgentCard,
} from "../../ipc/live";
import { reducedFade, spring, useReducedMotion } from "../../motion";
import styles from "./Cards.module.css";
import { hostOf, kindStyles, remove, upsert, visibleStack } from "./cardsModel";

/** StrictMode runs effects twice in development; the demo cards go up once. */
let demoPosted = false;

function Card({ card, onDismiss }: { card: AgentCard; onDismiss: (id: string) => void }) {
  const kind = kindStyles[card.kind] ?? kindStyles.info;
  const [expanded, setExpanded] = useState(false);
  const long = (card.body?.length ?? 0) > 180;
  return (
    <Material kind="hud" className={styles.card} role="status" aria-label={`${kind.label}: ${card.title}`}>
      <button type="button" className={styles.close} onClick={() => onDismiss(card.id)} aria-label="Dismiss" title="Dismiss">
        <span className={styles.closeDisc}>
          <Icon name="xmark" size={12} />
        </span>
      </button>
      <div className={styles.head}>
        <span className={styles.kind} style={{ background: kind.tint }} aria-hidden>
          <Icon name={kind.icon} size={12} />
        </span>
        <span className={styles.source}>{card.source ?? kind.label}</span>
      </div>
      <p className={[styles.title, "mt-selectable"].join(" ")}>{card.title}</p>
      {card.body ? (
        <p
          className={[styles.body, expanded ? "" : styles.clamped, "mt-selectable"].join(" ")}
          onClick={long ? () => setExpanded((v) => !v) : undefined}
          title={long && !expanded ? "Show all" : undefined}
        >
          {card.body}
        </p>
      ) : null}
      {card.url || card.actions.length > 0 ? (
        <div className={styles.actions}>
          {card.url ? (
            <button type="button" className={styles.link} onClick={() => void openAgentCard(card.id)} title={card.url}>
              <Icon name="link" size={12} />
              <span>{hostOf(card.url)}</span>
            </button>
          ) : null}
          <span className={styles.spacer} />
          {card.actions.map((a) => (
            <Button key={a.id} onDark onClick={() => void agentCardAction(card.id, a.id)} title={a.url}>
              {a.label}
            </Button>
          ))}
        </div>
      ) : null}
    </Material>
  );
}

export function CardsApp() {
  const [cards, setCards] = useState<AgentCard[]>([]);
  const [now, setNow] = useState(() => Date.now());
  const stackRef = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotion();

  useEffect(() => {
    let alive = true;
    void getAgentCards().then((list) => {
      if (alive) setCards((cur) => list.reduce(upsert, cur));
    });
    const offCard = subscribeLive("agent://card", (card) => setCards((cur) => upsert(cur, card)));
    const offGone = subscribeLive("agent://card_dismissed", ({ id }) => setCards((cur) => remove(cur, id)));
    return () => {
      alive = false;
      offCard();
      offGone();
    };
  }, []);

  // Expiry is enforced by the app; this only stops an expired card lingering if that event is late.
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);

  // `?demo` in a browser: a few sample cards, for design work without the app.
  useEffect(() => {
    if (typeof window === "undefined" || window.__TAURI_INTERNALS__ !== undefined) return;
    if (!new URLSearchParams(window.location.search).has("demo") || demoPosted) return;
    demoPosted = true;
    mockPostCard({ kind: "info", title: "Marcus owns the billing migration", body: "He said on Tuesday he would send the runbook by Thursday.", source: "Hermes" });
    mockPostCard({
      kind: "answer",
      title: "Q3 revenue was $4.2M, up 18% on Q2",
      body: "From the October board deck, slide 6. Net revenue retention was 112%. Dana asked for this a moment ago.",
      source: "Hermes",
      url: "https://example.com/board/october",
      actions: [{ id: "open", label: "Open Deck", url: "https://example.com/board/october" }],
    });
    mockPostCard({
      kind: "action",
      title: "You said you would confirm the date with legal",
      source: "Claude",
      actions: [
        { id: "later", label: "Later" },
        { id: "draft", label: "Draft Email" },
      ],
    });
  }, []);

  const { shown, hidden } = visibleStack(cards, now);

  // Tell the native panel how tall the stack is. Reported on every size change, and 0 when empty.
  const report = useCallback(() => {
    const h = stackRef.current ? Math.ceil(stackRef.current.getBoundingClientRect().height) : 0;
    void setCardsPanelHeight(shown.length === 0 ? 0 : h);
  }, [shown.length]);
  useLayoutEffect(() => {
    report();
    const el = stackRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(report);
    ro.observe(el);
    return () => ro.disconnect();
  }, [report]);

  const dismiss = useCallback((id: string) => {
    setCards((cur) => remove(cur, id));
    void dismissAgentCard(id);
  }, []);
  const dismissAll = () => cards.forEach((c) => dismiss(c.id));

  const transition = reduced ? reducedFade : spring.ui;
  return (
    <div ref={stackRef} className={styles.stack}>
      <AnimatePresence initial={false} mode="popLayout">
        {shown.map((card) => (
          <motion.div
            key={card.id}
            layout={!reduced}
            initial={reduced ? { opacity: 0 } : { opacity: 0, y: -16, scale: 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={reduced ? { opacity: 0 } : { opacity: 0, x: 24 }}
            transition={transition}
          >
            <Card card={card} onDismiss={dismiss} />
          </motion.div>
        ))}
      </AnimatePresence>
      {hidden > 0 ? (
        <Material kind="pill" className={styles.more}>
          <span>
            {hidden} more {hidden === 1 ? "card" : "cards"}
          </span>
          <button type="button" className={styles.clear} onClick={dismissAll}>
            Clear All
          </button>
        </Material>
      ) : null}
    </div>
  );
}
