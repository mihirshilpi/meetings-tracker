/**
 * Export: write each finished meeting to a folder of your choice
 * (Markdown, JSON or both) and run something when a meeting ends: a shell
 * command, a POST to an address, or both. Neither can hold up a recording:
 * they run after the transcript is saved.
 */
import { useEffect, useState } from "react";
import { Button, GroupedList, PopUpButton, Row, TextField, Toggle } from "../../../components/primitives";
import { chooseExportFolder, exportAll, getAutomation, revealPath, setAutomation, testMeetingHook, type Automation, type HookOutcome } from "../../../ipc";
import { useBackendEvent } from "../../../state";
import { CodeBlock, Intro } from "../controls";
import { useAsync } from "../lib";
import styles from "./AutomationPanes.module.css";

const formatOptions = [
  { value: "markdown", label: "Markdown" },
  { value: "json", label: "JSON" },
  { value: "both", label: "Markdown and JSON" },
] as const satisfies readonly { value: Automation["auto_export_format"]; label: string }[];

const hookVariables = "MT_MEETING_ID  MT_TITLE  MT_STARTED_AT  MT_DURATION_MS\nMT_MEETING_DIR  MT_TRANSCRIPT_MD  MT_EXPORT_MD  MT_EXPORT_JSON";

/** A text field that saves on Return or when focus leaves, not on every keystroke. */
function CommitField({ value, onCommit, label, placeholder, mono, required }: { value: string; onCommit: (v: string) => void; label: string; placeholder: string; mono?: boolean; required?: boolean }) {
  const [draft, setDraft] = useState(value);
  const [seen, setSeen] = useState(value);
  if (seen !== value) {
    setSeen(value);
    setDraft(value);
  }
  const commit = () => {
    const next = draft.trim();
    if (required && !next) setDraft(value);
    else if (next !== value) onCommit(next);
  };
  return (
    <TextField
      variant="bordered"
      className={[styles.wide, mono ? styles.mono : ""].join(" ")}
      value={draft}
      onChange={setDraft}
      label={label}
      placeholder={placeholder}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          commit();
        }
      }}
    />
  );
}

/** What a template gives for a sample meeting, so the pattern can be checked before a meeting ends. */
function previewName(template: string, format: Automation["auto_export_format"]): string {
  const now = new Date();
  const pad = (n: number) => n.toString().padStart(2, "0");
  const date = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
  const name = (template.trim() || "{date} {title}")
    .replace(/\{date(?::[^}]*)?\}/g, date)
    .replace(/\{time(?::[^}]*)?\}/g, `${pad(now.getHours())}${pad(now.getMinutes())}`)
    .replace(/\{title\}/g, "Weekly sync")
    .replace(/\{id\}/g, "a1b2")
    .replace(/\{app\}/g, "teams");
  return `${name}.${format === "json" ? "json" : "md"}`;
}

/** Plain wording for the reasons the backend refuses a change. */
function friendly(e: unknown): string {
  const raw = e instanceof Error ? e.message : typeof e === "object" && e !== null && "message" in e ? String((e as { message: unknown }).message) : "";
  if (/webhook/.test(raw)) return "The address must start with http:// or https://";
  if (/choose a folder/.test(raw)) return "Choose a folder first";
  if (/absolute/.test(raw)) return "Pick the folder with Choose…";
  if (/template/.test(raw)) return "The file name can't be empty";
  return "Couldn't save that";
}

function outcomeText(kind: string, o: HookOutcome | null): string | null {
  if (!o) return null;
  const tail = o.output.trim() ? `: ${o.output.trim().split("\n").slice(-1)[0]}` : "";
  return `${kind} ${o.ok ? "worked" : "failed"} (${o.detail})${o.ok ? "" : tail}`;
}

export function ExportPane() {
  const automation = useAsync<Automation>(getAutomation);
  const [error, setError] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exported, setExported] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [tested, setTested] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  useBackendEvent("automation://changed", automation.set);
  useBackendEvent("automation://problem", (p) => setProblem(p.message));
  useEffect(() => {
    if (!error) return;
    const t = setTimeout(() => setError(null), 6000);
    return () => clearTimeout(t);
  }, [error]);

  if (!automation.data) return null;
  const a = automation.data;
  const update = (patch: Partial<Automation>) => {
    setError(null);
    void setAutomation(patch)
      .then(automation.set)
      .catch((e: unknown) => setError(friendly(e)));
  };
  const chooseFolder = async () => {
    const dir = await chooseExportFolder().catch(() => null);
    if (dir) update({ auto_export_dir: dir, ...(a.auto_export_dir ? {} : { auto_export_enabled: true }) });
  };
  const hasFolder = a.auto_export_dir.length > 0;
  const hasHook = a.meeting_ended_command.length > 0 || a.meeting_ended_webhook.length > 0;

  return (
    <>
      <Intro>Send every finished meeting somewhere useful. Both steps run after the transcript is saved, so they can never interrupt a recording.</Intro>

      <GroupedList caption="Auto-export" footnote={error ?? problem ?? (hasFolder ? `File names can use {date}, {time}, {title}, {id} and {app}; a / makes a folder. Next file: ${previewName(a.auto_export_template, a.auto_export_format)}. An edited meeting replaces its own file.` : "Choose a folder to turn this on. An Obsidian vault or a synced folder works well.")}>
        <Row
          label="Export each meeting when it ends"
          control={<Toggle label="Export each meeting when it ends" checked={a.auto_export_enabled && hasFolder} disabled={!hasFolder} onChange={(auto_export_enabled) => update({ auto_export_enabled })} />}
        />
        <Row
          label="Folder"
          description={hasFolder ? a.auto_export_dir : "Not chosen"}
          truncateDescription
          control={
            <>
              <Button onClick={() => void chooseFolder()}>Choose…</Button>
              {hasFolder ? <Button onClick={() => void revealPath(a.auto_export_dir).catch(() => undefined)}>Show in Finder</Button> : null}
            </>
          }
        />
        <Row label="Format" control={<PopUpButton label="Format" value={a.auto_export_format} options={formatOptions} onChange={(auto_export_format) => update({ auto_export_format })} />} />
        <Row
          label="File name"
          control={<CommitField value={a.auto_export_template} onCommit={(auto_export_template) => update({ auto_export_template })} label="File name pattern" placeholder="{date} {title}" mono required />}
        />
        <Row label="Include snapshots" description="Copies the images next to the Markdown file" control={<Toggle label="Include snapshots" checked={a.auto_export_frames} onChange={(auto_export_frames) => update({ auto_export_frames })} />} />
        <Row
          label="Meetings you already have"
          description={exported ?? undefined}
          control={
            <Button
              disabled={!hasFolder || exporting}
              onClick={() => {
                setExporting(true);
                setExported(null);
                void exportAll()
                  .then((r) => setExported(`Exported ${r.exported} meeting${r.exported === 1 ? "" : "s"}${r.failed ? `, ${r.failed} failed` : ""}`))
                  .catch(() => setExported("Couldn't export. Check the folder."))
                  .finally(() => setExporting(false));
              }}
            >
              {exporting ? "Exporting…" : "Export All Now"}
            </Button>
          }
        />
      </GroupedList>

      <GroupedList caption="When a meeting ends" footnote="The command runs in /bin/sh and is stopped after 60 seconds. The address gets a POST with the same details as JSON.">
        <Row
          label="Run a command"
          control={<CommitField value={a.meeting_ended_command} onCommit={(meeting_ended_command) => update({ meeting_ended_command })} label="Command" placeholder={'e.g. ~/bin/after-meeting.sh "$MT_TRANSCRIPT_MD"'} mono />}
        />
        <Row
          label="Send to an address"
          control={<CommitField value={a.meeting_ended_webhook} onCommit={(meeting_ended_webhook) => update({ meeting_ended_webhook })} label="Address" placeholder="http://localhost:8787/meeting-ended" mono />}
        />
        <Row
          label="Try it"
          description={tested ?? "Runs with your most recent meeting"}
          control={
            <Button
              disabled={!hasHook || testing}
              onClick={() => {
                setTesting(true);
                setTested(null);
                void testMeetingHook()
                  .then((r) => setTested([outcomeText("Command", r.command), outcomeText("Address", r.webhook)].filter(Boolean).join(" · ") || "Nothing to run"))
                  .catch(() => setTested("Couldn't run the test. Record a meeting first."))
                  .finally(() => setTesting(false));
              }}
            >
              {testing ? "Running…" : "Test"}
            </Button>
          }
        />
        <Row stacked label="Available to the command">
          <CodeBlock code={hookVariables} label="Environment variables set for the command" />
        </Row>
      </GroupedList>
    </>
  );
}
