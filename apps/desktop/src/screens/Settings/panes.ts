/**
 * Settings panes (UI-SPEC §2.9 plus Recording and About). Order is the
 * sidebar order; `tint` and `icon` draw the System Settings icon tile.
 */
import type { TileTint } from "../../components/primitives";
import type { IconName } from "../../icons";
import type { SettingsPaneId } from "../../ipc";

/** Same ids as `open_settings { pane }`. */
export type SettingsPane = SettingsPaneId;

export interface PaneDef {
  id: SettingsPane;
  label: string;
  icon: IconName;
  tint: TileTint;
}

export const panes: readonly PaneDef[] = [
  { id: "general", label: "General", icon: "gearshape", tint: "grey" },
  { id: "recording", label: "Recording", icon: "record.circle", tint: "red" },
  { id: "transcription", label: "Transcription", icon: "waveform", tint: "purple" },
  { id: "vocabulary", label: "Vocabulary", icon: "textformat", tint: "indigo" },
  { id: "export", label: "Export", icon: "square.and.arrow.up", tint: "green" },
  { id: "storage", label: "Storage", icon: "externaldrive", tint: "teal" },
  { id: "permissions", label: "Permissions", icon: "hand.raised", tint: "blue" },
  { id: "connect", label: "Connect to Claude", icon: "sparkle", tint: "orange" },
  { id: "live", label: "Live Feed", icon: "dot.radiowaves", tint: "green" },
  { id: "about", label: "About", icon: "info.circle", tint: "grey" },
];

export function isSettingsPane(value: string | null): value is SettingsPane {
  return panes.some((p) => p.id === value);
}

/** `?window=settings&pane=storage` opens a pane directly (banner actions such as "Open Storage Settings"). */
export function paneFromLocation(): SettingsPane {
  if (typeof window === "undefined") return "general";
  const p = new URLSearchParams(window.location.search).get("pane");
  return isSettingsPane(p) ? p : "general";
}

export const tabId = (pane: SettingsPane): string => `mt-settings-tab-${pane}`;
export const panelId = (pane: SettingsPane): string => `mt-settings-pane-${pane}`;
