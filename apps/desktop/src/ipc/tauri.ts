import { convertFileSrc, invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import type {
  Backend,
  CommandArgs,
  CommandName,
  CommandResult,
  EventHandler,
  EventName,
  Unsubscribe,
} from "./types";

/** Commands whose Rust handler takes the whole object as one `patch: serde_json::Value` parameter. */
const patchCommands: ReadonlySet<CommandName> = new Set<CommandName>(["set_settings", "set_ui_state"]);

const camel = (key: string): string => key.replace(/_([a-z0-9])/g, (_, c: string) => c.toUpperCase());

/**
 * Maps the contract's snake_case args onto Tauri's parameter names. `#[tauri::command]`
 * (without `rename_all`) matches top-level keys in camelCase (`speaker_key` → `speakerKey`);
 * nested values are deserialised by serde and stay snake_case. `set_settings` /
 * `set_ui_state` take their object as a single `patch` parameter.
 */
export function toTauriArgs(command: CommandName, args: unknown): Record<string, unknown> | undefined {
  if (args === undefined || args === null) return undefined;
  if (patchCommands.has(command)) return { patch: args };
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(args as Record<string, unknown>)) out[camel(k)] = v;
  return out;
}

/**
 * Tauri 2 transport. Commands go through `invoke`; events through `listen`.
 * Event names with `://` are valid Tauri event names.
 */
export function createTauriBackend(): Backend {
  return {
    kind: "tauri",
    async invoke<K extends CommandName>(command: K, args: CommandArgs<K>): Promise<CommandResult<K>> {
      return tauriInvoke<CommandResult<K>>(command, toTauriArgs(command, args));
    },
    listen<E extends EventName>(event: E, handler: EventHandler<E>): Unsubscribe {
      let disposed = false;
      let unlisten: (() => void) | null = null;
      void tauriListen<Parameters<EventHandler<E>>[0]>(event, (e) => {
        if (!disposed) handler(e.payload);
      }).then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      });
      return () => {
        disposed = true;
        unlisten?.();
      };
    },
    assetUrl(path: string): string {
      return convertFileSrc(path);
    },
  };
}
