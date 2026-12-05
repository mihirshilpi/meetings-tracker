/**
 * A backend the tests control: commands answer from a table (unknown commands
 * resolve to undefined), every call is recorded, and events are delivered
 * synchronously with `emit`.
 */
import type { Backend, CommandName, EventHandler, EventName, EventPayload, Streams } from "../ipc";

export interface FakeBackend extends Backend {
  calls: { command: string; args: unknown }[];
  on(command: CommandName, reply: (args: never) => unknown): void;
  emit<E extends EventName>(event: E, payload: EventPayload<E>): void;
  listenerCount(event: EventName): number;
  callsTo(command: CommandName): unknown[];
}

export const allStreams: Streams = { mic: true, system: true, snapshots: true, names: true };

export function createFakeBackend(): FakeBackend {
  const replies = new Map<string, (args: never) => unknown>();
  const handlers = new Map<string, Set<(payload: unknown) => void>>();
  const calls: { command: string; args: unknown }[] = [];
  replies.set("get_recording_state", () => ({ state: "idle", streams: allStreams }));
  replies.set("list_meetings", () => ({ rows: [], count: 0, bytes: 0 }));
  return {
    kind: "mock",
    calls,
    invoke(command, args) {
      calls.push({ command, args });
      const reply = replies.get(command);
      try {
        return Promise.resolve(reply ? reply(args as never) : undefined) as never;
      } catch (e) {
        return Promise.reject(e) as never;
      }
    },
    listen(event, handler) {
      let set = handlers.get(event);
      if (!set) handlers.set(event, (set = new Set()));
      const h = handler as (payload: unknown) => void;
      set.add(h);
      return () => {
        set.delete(h);
      };
    },
    assetUrl: (path) => `asset://${path}`,
    on(command, reply) {
      replies.set(command, reply);
    },
    emit(event, payload) {
      for (const h of Array.from(handlers.get(event) ?? [])) (h as EventHandler<typeof event>)(payload);
    },
    listenerCount: (event) => handlers.get(event)?.size ?? 0,
    callsTo: (command) => calls.filter((c) => c.command === command).map((c) => c.args),
  };
}
