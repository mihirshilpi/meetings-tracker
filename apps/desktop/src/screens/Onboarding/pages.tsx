import type { RefObject } from "react";
import { AppIcon, Button, GroupedList, ProgressBar, Row } from "../../components/primitives";
import { openPrivacyPane, relaunch, requestPermission, type Permissions } from "../../ipc";
import { formatBytes, formatTimer } from "../../lib/format";
import styles from "./Onboarding.module.css";
import { PageHeader } from "./PageHeader";
import { PermissionRow, StatusCheck } from "./PermissionRow";
import type { ModelsState } from "./useModels";
import type { TestRecordingState } from "./useTestRecording";

type TitleRef = RefObject<HTMLHeadingElement | null>;

const emptyPermissions: Permissions = { microphone: false, screen: false, accessibility: false, screen_needs_relaunch: false };

/* ───────────── Page 1 · Welcome ───────────── */

export function WelcomePage({ titleRef }: { titleRef: TitleRef }) {
  return (
    <div className={[styles.header, styles.welcome].join(" ")}>
      <AppIcon className={styles.appIcon} size={160} />
      <h1 ref={titleRef} className={[styles.title, styles.welcomeTitle].join(" ")} tabIndex={-1}>
        Meetings Tracker records your Teams calls as searchable text.
      </h1>
      <p className={[styles.body, styles.welcomeBody].join(" ")}>
        Everything stays on this Mac. No account, no cloud. Claude can read meetings if you let it.
      </p>
    </div>
  );
}

/* ───────────── Page 2 · Microphone ───────────── */

export function MicrophonePage({ permissions, onRequested, titleRef }: { permissions: Permissions | null; onRequested: () => void; titleRef: TitleRef }) {
  const p = permissions ?? emptyPermissions;
  const allow = async () => {
    await requestPermission("microphone");
    onRequested();
  };
  return (
    <>
      <PageHeader icon="mic" tint="orange" title="Microphone" body="To transcribe what you say." titleRef={titleRef} />
      <div className={styles.content}>
        <GroupedList className={styles.group}>
          <PermissionRow label="Microphone" granted={p.microphone} actionLabel="Allow Access" onAction={() => void allow()} />
        </GroupedList>
        <p className={styles.footnote}>Without it your side of the call isn't recorded.</p>
      </div>
    </>
  );
}

/* ───────────── Page 3 · Screen Recording ───────────── */

export function ScreenRecordingPage({ permissions, titleRef }: { permissions: Permissions | null; titleRef: TitleRef }) {
  const p = permissions ?? emptyPermissions;
  return (
    <>
      <PageHeader
        icon="rectangle.inset.filled.and.person.filled"
        tint="indigo"
        title="Screen Recording"
        body="To hear the other people and capture what they share. macOS bundles both under Screen Recording."
        titleRef={titleRef}
      />
      <div className={styles.content}>
        <GroupedList className={styles.group}>
          <PermissionRow
            label="Screen Recording"
            granted={p.screen}
            needsRelaunch={p.screen_needs_relaunch}
            actionLabel="Open System Settings"
            onAction={() => void openPrivacyPane("screen")}
            onRelaunch={() => void relaunch()}
          />
        </GroupedList>
        <p className={styles.footnote}>Without it only your microphone is recorded, and calls can't be recorded automatically.</p>
      </div>
    </>
  );
}

/* ───────────── Page 4 · Accessibility ───────────── */

export function AccessibilityPage({ permissions, titleRef }: { permissions: Permissions | null; titleRef: TitleRef }) {
  const p = permissions ?? emptyPermissions;
  return (
    <>
      <PageHeader
        icon="accessibility"
        tint="blue"
        title="Accessibility"
        body="To read who is speaking from the Teams window. Without it, speakers are labelled Speaker 1, 2, … and you can name them later."
        titleRef={titleRef}
      />
      <div className={styles.content}>
        <GroupedList className={styles.group}>
          <PermissionRow label="Accessibility" granted={p.accessibility} actionLabel="Open System Settings" onAction={() => void openPrivacyPane("accessibility")} />
        </GroupedList>
      </div>
    </>
  );
}

/* ───────────── Page 5 · Speech model ───────────── */

function progressLabel(bytes: number, total: number, etaS: number | null): string {
  const amount = `${formatBytes(bytes)} of ${formatBytes(total)}`;
  if (etaS === null || total === 0) return amount;
  if (etaS < 60) return `${amount} · less than a minute left`;
  const min = Math.round(etaS / 60);
  return `${amount} · ${min} min left`;
}

export function ModelsPage({ models, titleRef }: { models: ModelsState; titleRef: TitleRef }) {
  const { info, operation, progress, error } = models;
  const live = info?.engines.find((e) => e.live) ?? info?.engines[0] ?? null;
  const external = info?.external ?? null;
  const copying = operation?.kind === "copy";
  const downloading = live !== null && operation?.kind === "download" && operation.engine === live.engine;

  return (
    <>
      <PageHeader icon="waveform" tint="purple" title="Speech model" body="Transcription runs on this Mac." titleRef={titleRef} />
      <div className={styles.content}>
        {info ? (
          <GroupedList className={styles.group} footnote={error ? <span className={styles.errorNote}>{error}</span> : undefined}>
            {external ? (
              copying && progress ? (
                <Row stacked label={`Models found in OpenWhispr · ${formatBytes(external.bytes)}`}>
                  <ProgressBar className={styles.progress} kind="determinate" value={progress.total ? progress.bytes / progress.total : 0} label={progressLabel(progress.bytes, progress.total, progress.eta_s)} />
                </Row>
              ) : (
                <Row
                  label={`Models found in OpenWhispr · ${formatBytes(external.bytes)}`}
                  control={
                    <>
                      <Button kind="standard" size="large" disabled={operation !== null} onClick={() => void models.link()}>
                        Link
                      </Button>
                      <Button kind="standard" size="large" disabled={operation !== null} onClick={() => void models.copy()}>
                        Copy
                      </Button>
                    </>
                  }
                />
              )
            ) : null}
            {live ? (
              downloading && progress ? (
                <Row stacked label={`${live.name} · ${formatBytes(live.bytes)}`}>
                  <ProgressBar
                    className={styles.progress}
                    kind="determinate"
                    value={progress.total ? progress.bytes / progress.total : 0}
                    label={progressLabel(progress.bytes, progress.total, progress.eta_s)}
                    onCancel={() => void models.cancel()}
                  />
                </Row>
              ) : (
                <Row
                  label={`${live.name} · ${formatBytes(live.bytes)}`}
                  control={
                    live.installed ? (
                      <StatusCheck>Installed</StatusCheck>
                    ) : (
                      <Button kind="standard" size="large" disabled={operation !== null} onClick={() => void models.download(live.engine)}>
                        Download
                      </Button>
                    )
                  }
                />
              )
            ) : null}
          </GroupedList>
        ) : null}
      </div>
    </>
  );
}

/* ───────────── Page 6 · Done ───────────── */

export function DonePage({ test, titleRef }: { test: TestRecordingState; titleRef: TitleRef }) {
  const showTranscript = test.phase !== "idle";
  return (
    <>
      <PageHeader
        icon="checkmark"
        tint="green"
        title="You're set"
        body={showTranscript ? undefined : "Join a Teams call and we'll ask to record it."}
        titleRef={titleRef}
      />
      <div className={[styles.content, showTranscript ? styles.contentTight : ""].join(" ")}>
        {showTranscript ? (
          <TestTranscript test={test} />
        ) : (
          <Button kind="plain" size="large" className={styles.testAction} onClick={() => void test.start()}>
            Start a 10-second test
          </Button>
        )}
      </div>
    </>
  );
}

function TestTranscript({ test }: { test: TestRecordingState }) {
  const remaining = Math.max(0, 10_000 - test.elapsedMs);
  const hasLines = test.segments.length > 0 || test.partial !== null;
  return (
    <div className={styles.transcript}>
      {test.phase === "recording" ? (
        <span className={styles.testStatus} role="status">
          <span className={styles.recDot} aria-hidden />
          <span className="mt-tabular">Recording · {formatTimer(remaining)}</span>
        </span>
      ) : null}
      <div className={[styles.lines, "mt-selectable"].join(" ")} aria-live={test.phase === "recording" ? "polite" : "off"}>
        {hasLines ? (
          <>
            {test.segments.map((s) => (
              <span key={s.id} className={styles.line}>
                <span className={styles.speaker}>Me</span>
                <span className={styles.text}>{s.text}</span>
              </span>
            ))}
            {test.partial ? (
              <span className={styles.line}>
                <span className={styles.speaker}>Me</span>
                <span className={[styles.text, styles.partial].join(" ")}>
                  {test.partial.text}
                  <span className={[styles.caret, "mt-keeps-motion"].join(" ")} aria-hidden />
                </span>
              </span>
            ) : null}
          </>
        ) : (
          <span className={styles.line}>
            <span className={styles.speaker}>Me</span>
            <span className={[styles.text, styles.partial].join(" ")}>
              <span className={[styles.caret, "mt-keeps-motion"].join(" ")} aria-hidden />
            </span>
          </span>
        )}
      </div>
      {test.phase === "done" ? <p className={styles.afterTest}>That's what a transcript looks like.</p> : null}
    </div>
  );
}
