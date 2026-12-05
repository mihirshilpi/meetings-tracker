/**
 * Permissions: Microphone, Screen Recording, Accessibility. Re-polled every
 * 2 s while visible and on window focus. "Granted ✓" or "Off" — never
 * "Denied" (UI-SPEC §0, §2.9).
 */
import { useEffect, useState } from "react";
import { Badge, Button, GroupedList, IconTile, Row, type TileTint } from "../../../components/primitives";
import type { IconName } from "../../../icons";
import { calendarStatus, openCalendarPrivacyPane, relaunch, requestCalendarAccess, type CalendarStatus, type PermissionKind } from "../../../ipc";
import { allowPermission, hasAskedPermission } from "../../../lib/permissions";
import { useAppActions, useAppStore } from "../../../state";
import { FootnoteAction } from "../controls";

const rows: readonly { kind: PermissionKind; label: string; consequence: string; icon: IconName; tint: TileTint }[] = [
  { kind: "microphone", label: "Microphone", consequence: "Your voice", icon: "mic", tint: "orange" },
  { kind: "screen", label: "Screen Recording", consequence: "Others' audio and snapshots", icon: "rectangle.inset.filled.and.person.filled", tint: "indigo" },
  { kind: "accessibility", label: "Accessibility", consequence: "Speaker names", icon: "accessibility", tint: "blue" },
];

export function PermissionsPane() {
  const permissions = useAppStore((s) => s.permissions);
  const actions = useAppActions();
  // Re-render after an "Allow…" so the button reads "Open System Settings" from then on.
  const [, setAsked] = useState(0);
  // Calendar is optional and has its own status (it is not one of the three recording permissions).
  const [calendar, setCalendar] = useState<CalendarStatus | null>(null);
  const allow = async (kind: PermissionKind) => {
    await allowPermission(kind);
    setAsked((n) => n + 1);
    void actions.refreshPermissions();
  };

  useEffect(() => {
    void actions.refreshPermissions();
    const refreshCalendar = () => void calendarStatus().then(setCalendar, () => setCalendar(null));
    refreshCalendar();
    const t = setInterval(() => void actions.refreshPermissions(), 2000);
    const onFocus = () => {
      void actions.refreshPermissions();
      refreshCalendar();
    };
    window.addEventListener("focus", onFocus);
    return () => {
      clearInterval(t);
      window.removeEventListener("focus", onFocus);
    };
  }, [actions]);

  if (!permissions) return null;
  const needsRelaunch = permissions.screen_needs_relaunch;

  return (
    <GroupedList
      footnote={
        <>
          macOS asks once. If you turned one off, open System Settings › Privacy &amp; Security and turn on Meetings Tracker.
          {needsRelaunch ? (
            <FootnoteAction text="Screen Recording may need Meetings Tracker to relaunch.">
              <Button onClick={() => void relaunch()}>Relaunch</Button>
            </FootnoteAction>
          ) : null}
        </>
      }
    >
      {rows.map((r) => {
        const granted = permissions[r.kind];
        return (
          <Row
            key={r.kind}
            leading={<IconTile name={r.icon} tint={r.tint} />}
            label={r.label}
            description={r.consequence}
            control={
              granted ? (
                <Badge kind="granted">Granted</Badge>
              ) : (
                <>
                  <Badge kind="off">Off</Badge>
                  <Button onClick={() => void allow(r.kind)}>{hasAskedPermission(r.kind) ? "Open System Settings" : "Allow…"}</Button>
                </>
              )
            }
          />
        );
      })}
      {calendar && calendar.status !== "unavailable" ? (
        <Row
          leading={<IconTile name="calendar" tint="red" />}
          label="Calendar"
          description="Optional. Meeting titles and who was invited"
          control={
            calendar.authorized ? (
              <Badge kind="granted">Granted</Badge>
            ) : (
              <>
                <Badge kind="off">Off</Badge>
                {calendar.status === "not_determined" ? (
                  <Button onClick={() => void requestCalendarAccess().then(setCalendar)}>Allow…</Button>
                ) : (
                  <Button onClick={() => void openCalendarPrivacyPane()}>Open System Settings</Button>
                )}
              </>
            )
          }
        />
      ) : null}
    </GroupedList>
  );
}
