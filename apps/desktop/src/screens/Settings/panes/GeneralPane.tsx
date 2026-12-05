/**
 * General: what happens when a call starts in each app, short calls, the record shortcut, the
 * menu bar timer and launch at login. Every control writes through
 * `set_settings`; the store reflects `settings://changed`.
 */
import { useEffect, useState } from "react";
import { Button, GroupedList, Kbd, PopUpButton, Row, Toggle, VisuallyHidden } from "../../../components/primitives";
import { getAutomation, setAutomation, type Automation, type Settings } from "../../../ipc";
import { useAppActions, useAppStore, useBackendEvent } from "../../../state";
import { keycapClass, listeningClass, useAsync } from "../lib";

const onCallOptions = [
  { value: "always", label: "Record automatically" },
  { value: "ask", label: "Ask first" },
  { value: "never", label: "Never" },
] as const satisfies readonly { value: Settings["on_call"]; label: string }[];

/** One row per app the detector knows. `on_call` is the Microsoft Teams policy. */
const callApps = [
  { key: "on_call", label: "Microsoft Teams" },
  { key: "on_call_zoom", label: "Zoom" },
  { key: "on_call_meet", label: "Google Meet" },
  { key: "on_call_slack", label: "Slack huddles" },
] as const satisfies readonly { key: keyof Settings; label: string }[];

const minCallOptions = [
  { value: 0, label: "Off" },
  { value: 10, label: "10 seconds" },
  { value: 15, label: "15 seconds" },
  { value: 30, label: "30 seconds" },
  { value: 60, label: "1 minute" },
  { value: 120, label: "2 minutes" },
] as const satisfies readonly { value: number; label: string }[];

/** Maps a DOM `code` to a Tauri accelerator key token; null for keys that cannot be bound. */
function keyToken(code: string): string | null {
  const letter = /^Key([A-Z])$/.exec(code);
  if (letter) return letter[1] as string;
  const digit = /^Digit(\d)$/.exec(code);
  if (digit) return digit[1] as string;
  const fn = /^F(\d{1,2})$/.exec(code);
  if (fn) return `F${fn[1]}`;
  if (code === "Space") return "Space";
  return null;
}

function modifiersOf(e: KeyboardEvent): string[] {
  const m: string[] = [];
  if (e.ctrlKey) m.push("Control");
  if (e.altKey) m.push("Alt");
  if (e.shiftKey) m.push("Shift");
  if (e.metaKey) m.push("Super");
  return m;
}

/** "⌃⌥⌘R  [ Change ]": Change listens for the next chord; Esc cancels. */
function ShortcutRecorder({ value, onChange }: { value: string; onChange: (accelerator: string) => void }) {
  const [listening, setListening] = useState(false);
  const [held, setHeld] = useState<string[]>([]);

  useEffect(() => {
    if (!listening) return;
    const onDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setListening(false);
        return;
      }
      const mods = modifiersOf(e);
      setHeld(mods);
      const key = keyToken(e.code);
      if (!key) return;
      if (!(e.ctrlKey || e.altKey || e.metaKey)) return; // a global chord needs a real modifier
      onChange([...mods, key].join("+"));
      setListening(false);
    };
    const onUp = (e: KeyboardEvent) => setHeld(modifiersOf(e));
    const onBlur = () => setListening(false);
    window.addEventListener("keydown", onDown, true);
    window.addEventListener("keyup", onUp, true);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onDown, true);
      window.removeEventListener("keyup", onUp, true);
      window.removeEventListener("blur", onBlur);
      setHeld([]);
    };
  }, [listening, onChange]);

  const shown = listening && held.length ? held.join("+") : value;
  return (
    <>
      <span className={[keycapClass, listening ? listeningClass : ""].join(" ")}>
        <Kbd keys={shown} boxed />
      </span>
      <Button onClick={() => setListening((v) => !v)} aria-pressed={listening}>
        {listening ? "Cancel" : "Change"}
      </Button>
      {listening ? <VisuallyHidden role="status">Press the new shortcut. Escape cancels.</VisuallyHidden> : null}
    </>
  );
}

export function GeneralPane() {
  const settings = useAppStore((s) => s.settings);
  const actions = useAppActions();
  const automation = useAsync<Automation>(getAutomation);
  const [markError, setMarkError] = useState<string | null>(null);
  useBackendEvent("automation://changed", automation.set);
  if (!settings) return null;
  const update = (patch: Partial<Settings>) => void actions.updateSettings(patch);
  const setMarkShortcut = (mark_shortcut: string) => {
    if (mark_shortcut === settings.record_shortcut) {
      setMarkError("That is the record shortcut. Pick a different one.");
      return;
    }
    setMarkError(null);
    void setAutomation({ mark_shortcut })
      .then(automation.set)
      .catch(() => setMarkError("That shortcut can't be used. Try another."));
  };

  return (
    <>
    <GroupedList
      caption="When a call starts"
      footnote="Record automatically starts as soon as the call connects. Ask first shows a prompt you can ignore. Never only shows a dot in the menu bar."
    >
      {callApps.map(({ key, label }) => (
        <Row
          key={key}
          label={label}
          control={<PopUpButton label={`When a ${label} call starts`} value={settings[key]} options={onCallOptions} onChange={(value) => update({ [key]: value })} />}
        />
      ))}
    </GroupedList>
    <GroupedList>
      <Row
        label="Ignore calls shorter than"
        description="A call that ends sooner is not kept."
        control={
          <PopUpButton
            label="Ignore calls shorter than"
            value={settings.min_call_seconds}
            options={minCallOptions.some((o) => o.value === settings.min_call_seconds) ? minCallOptions : [...minCallOptions, { value: settings.min_call_seconds, label: `${settings.min_call_seconds} seconds` }]}
            onChange={(min_call_seconds) => update({ min_call_seconds })}
          />
        }
      />
      <Row
        label="Only record meetings on my calendar automatically"
        description="Other calls ask first."
        control={
          <Toggle
            label="Only record meetings on my calendar automatically"
            checked={settings.calendar_meetings_only}
            onChange={(calendar_meetings_only) => update({ calendar_meetings_only })}
          />
        }
      />
    </GroupedList>
    <GroupedList>
      <Row label="Record shortcut" control={<ShortcutRecorder value={settings.record_shortcut} onChange={(record_shortcut) => update({ record_shortcut })} />} />
      <Row
        label="Show timer in menu bar"
        control={<Toggle label="Show timer in menu bar" checked={settings.show_menu_bar_timer} onChange={(show_menu_bar_timer) => update({ show_menu_bar_timer })} />}
      />
      <Row label="Launch at login" control={<Toggle label="Launch at login" checked={settings.launch_at_login} onChange={(launch_at_login) => update({ launch_at_login })} />} />
    </GroupedList>
    {automation.data ? (
      <GroupedList footnote={markError ?? "Works from any app while a recording is running, without bringing Meetings Tracker forward. The moment is flagged in the transcript; add a note later."}>
        <Row label="Mark this moment" control={<ShortcutRecorder value={automation.data.mark_shortcut} onChange={setMarkShortcut} />} />
      </GroupedList>
    ) : null}
    </>
  );
}
