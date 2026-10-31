import type { IconName } from "../../icons";
import type { SidebarScope } from "../../ipc";
import type { TileTint } from "../../components/primitives";

export interface LibraryRowSpec {
  scope: SidebarScope;
  label: string;
  icon: IconName;
  tint: TileTint;
}

/** UI-SPEC §2.1: All Meetings (grey tray.full) · Today (red calendar) · This Week (blue calendar.badge.clock). */
export const libraryRows: readonly LibraryRowSpec[] = [
  { scope: "all", label: "All Meetings", icon: "tray.full", tint: "grey" },
  { scope: "today", label: "Today", icon: "calendar", tint: "red" },
  { scope: "week", label: "This Week", icon: "calendar.badge.clock", tint: "blue" },
];
