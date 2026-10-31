import type { EventHandler, EventName, EventPayload, Unsubscribe } from "../types";

/** Minimal typed event bus shared by the mock backend and the live simulator. */
export class EventBus {
  private handlers = new Map<EventName, Set<EventHandler<EventName>>>();

  on<E extends EventName>(event: E, handler: EventHandler<E>): Unsubscribe {
    let set = this.handlers.get(event);
    if (!set) {
      set = new Set();
      this.handlers.set(event, set);
    }
    const h = handler as EventHandler<EventName>;
    set.add(h);
    return () => {
      set?.delete(h);
    };
  }

  emit<E extends EventName>(event: E, payload: EventPayload<E>): void {
    const set = this.handlers.get(event);
    if (!set) return;
    // Deliver asynchronously like a real IPC channel would.
    queueMicrotask(() => {
      for (const h of Array.from(set)) h(payload);
    });
  }

  count(event: EventName): number {
    return this.handlers.get(event)?.size ?? 0;
  }
}
