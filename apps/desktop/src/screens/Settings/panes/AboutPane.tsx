/**
 * About: app identity, what the app does in one line, and the two things a
 * person needs when something is wrong (logs, report).
 */
import { AppIcon, Button, GroupedList, Row } from "../../../components/primitives";
import { getAppInfo, openLogs, reportIssue, type AppInfo } from "../../../ipc";
import { openOnboardingWindow } from "../../../lib/window";
import { useAsync } from "../lib";
import type { SettingsPane } from "../panes";
import styles from "./AboutPane.module.css";

export function AboutPane({ onPane }: { onPane: (pane: SettingsPane) => void }) {
  const info = useAsync<AppInfo>(getAppInfo).data;
  const version = info ? `Version ${info.version}${info.build ? ` (${info.build})` : ""}` : "\u00a0";
  return (
    <>
      <div className={styles.hero}>
        <AppIcon size={64} />
        <div className={styles.text}>
          <span className={styles.name}>{info?.name ?? "Meetings Tracker"}</span>
          <span className={styles.version}>{version}</span>
          <p className={styles.body}>Records your Teams calls as searchable text. Everything stays on this Mac. No account, no cloud.</p>
        </div>
      </div>

      <GroupedList
        footnote={
          <>
            Claude can read meetings if you let it.{" "}
            <Button kind="plain" onClick={() => onPane("connect")}>
              Connect to Claude
            </Button>
          </>
        }
      >
        <Row label="Logs" description="~/Library/Logs/MeetingsTracker" control={<Button onClick={() => void openLogs()}>Show in Finder</Button>} />
        <Row
          label="Setup"
          description="Permissions, speech model and a test recording, step by step"
          control={<Button onClick={() => openOnboardingWindow()}>Set Up Again…</Button>}
        />
        <Row label="Something not working" description="Opens a prefilled report in your browser" control={<Button onClick={() => void reportIssue("settings_about")}>Report…</Button>} />
      </GroupedList>
    </>
  );
}
