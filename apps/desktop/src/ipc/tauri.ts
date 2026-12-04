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
const patchCommands: ReadonlySet<CommandName> = new Set<CommandName>(["set_settings", "set_ui_state", "set_automation"]);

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

interface RustModelInfo {
  engine: string;
  name: string;
  live: boolean;
  installed: boolean;
  bytes: number;
  downloadable: boolean;
  downloading: boolean | { bytes: number; total: number; eta_s: number | null } | null;
  version?: string;
}

/**
 * Adapts the few Rust payloads whose wire shape differs from the UI contract.
 * `get_models`: Rust sends `downloading: bool` and no `version`; live progress
 * arrives separately on `models://progress`.
 */
export function fromTauriResult(command: CommandName, result: unknown): unknown {
  if (command === "get_models" && result && typeof result === "object" && "engines" in result) {
    const r = result as { engines: RustModelInfo[] };
    return {
      ...r,
      engines: r.engines.map((m) => ({
        ...m,
        version: m.version ?? m.name.replace(/^\S+\s*/, ""),
        downloading:
          typeof m.downloading === "object" && m.downloading !== null
            ? m.downloading
            : m.downloading
              ? { bytes: 0, total: m.bytes, eta_s: null }
              : null,
      })),
    };
  }
  return result;
}

/**
 * Tauri 2 transport. Commands go through `invoke`; events through `listen`.
 * Event names with `://` are valid Tauri event names.
 */
export function createTauriBackend(): Backend {
  return {
    kind: "tauri",
    async invoke<K extends CommandName>(command: K, args: CommandArgs<K>): Promise<CommandResult<K>> {
      const result = await tauriInvoke<unknown>(command, toTauriArgs(command, args));
      return fromTauriResult(command, result) as CommandResult<K>;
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
