/**
 * Transcription: engines from `get_models` (radio picks the active one),
 * downloads with progress and cancel, speaker models, and models found in
 * another app (link or copy, progress via `models://progress`).
 */
import { useRef, useState, type KeyboardEvent } from "react";
import { Button, GroupedList, ProgressBar, Radio, Row, Tooltip } from "../../../components/primitives";
import {
  cancelCopyExternalModels,
  cancelDownload,
  copyExternalModels,
  downloadModel,
  getModels,
  linkExternalModels,
  setActiveEngine,
  type EngineId,
  type ModelInfo,
  type ModelsInfo,
  type ModelsProgressEvent,
} from "../../../ipc";
import { formatBytes } from "../../../lib/format";
import { useAppActions, useAppStore, useBackendEvent } from "../../../state";
import { OkValue, Value } from "../controls";
import { progressClass, progressLabel, useAsync } from "../lib";

/** "~/.cache/openwhispr/…" → "OpenWhispr"; otherwise the folder the models sit in. */
function sourceAppName(path: string): string {
  const lower = path.toLowerCase();
  if (lower.includes("openwhispr")) return "OpenWhispr";
  if (lower.includes("whisperkit")) return "WhisperKit";
  if (lower.includes("macwhisper")) return "MacWhisper";
  if (lower.includes("huggingface")) return "Hugging Face";
  const parts = path.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? "another app";
}

function engineLabel(m: ModelInfo): string {
  return m.live ? `${m.name} · live` : m.name;
}

function EngineStatus({ model, onDownload }: { model: ModelInfo; onDownload: () => void }) {
  if (model.installed) return <OkValue>Installed · {formatBytes(model.bytes)}</OkValue>;
  return (
    <>
      <Value>Not installed · {formatBytes(model.bytes)}</Value>
      <Button onClick={onDownload}>Download</Button>
    </>
  );
}

export function TranscriptionPane() {
  const settings = useAppStore((s) => s.settings);
  const actions = useAppActions();
  const models = useAsync<ModelsInfo>(getModels);
  const [copying, setCopying] = useState<{ bytes: number; total: number; eta_s: number | null } | null>(null);
  const lastPaint = useRef(0);

  // ≤ 2 updates per second on the progress rows (UI-SPEC §2.9).
  useBackendEvent("models://progress", (e: ModelsProgressEvent) => {
    const now = Date.now();
    const final = e.done || Boolean(e.error);
    if (!final && now - lastPaint.current < 450) return;
    lastPaint.current = now;
    if (copying) {
      // The copy from another app reports through the same event.
      if (final) {
        setCopying(null);
        models.reload();
      } else setCopying({ bytes: e.bytes, total: e.total, eta_s: e.eta_s });
      return;
    }
    if (final) {
      models.reload();
      return;
    }
    if (models.data) {
      models.set({
        ...models.data,
        engines: models.data.engines.map((m) => (m.engine === e.engine ? { ...m, downloading: { bytes: e.bytes, total: e.total, eta_s: e.eta_s } } : m)),
      });
    }
  });
  useBackendEvent("models://found_external", (external) => {
    if (models.data) models.set({ ...models.data, external });
    else models.reload();
  });

  const activeEngine: EngineId | null = settings?.engine ?? models.data?.active_engine ?? null;

  if (!models.data) return null;
  const { engines, speaker_models_installed, external } = models.data;

  const choose = (engine: EngineId) => {
    void actions.updateSettings({ engine });
    void setActiveEngine(engine);
  };

  const onGroupKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const delta = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1 : e.key === "ArrowUp" || e.key === "ArrowLeft" ? -1 : 0;
    if (!delta) return;
    const selectable = engines.filter((m) => m.installed);
    const i = selectable.findIndex((m) => m.engine === activeEngine);
    const next = selectable[(i + delta + selectable.length) % selectable.length];
    if (!next || next.engine === activeEngine) return;
    e.preventDefault();
    choose(next.engine);
    document.getElementById(`mt-engine-${next.engine}`)?.focus();
  };

  const startDownload = (engine: EngineId) => {
    models.set({
      ...models.data!,
      engines: engines.map((m) => (m.engine === engine ? { ...m, downloading: { bytes: 0, total: m.bytes, eta_s: null } } : m)),
    });
    void downloadModel(engine);
  };
  const stopDownload = (engine: EngineId) => {
    void cancelDownload(engine);
    models.set({ ...models.data!, engines: engines.map((m) => (m.engine === engine ? { ...m, downloading: null } : m)) });
  };

  return (
    <>
      <GroupedList caption="Engine" footnote="Orukeet transcribes while you talk. Whisper punctuates better but isn't live; it runs after the meeting if selected.">
        <div role="radiogroup" aria-label="Engine" onKeyDown={onGroupKey}>
          {engines.map((m) => {
            const selected = m.engine === activeEngine;
            const radio = (
              <Radio
                id={`mt-engine-${m.engine}`}
                checked={selected}
                disabled={!m.installed}
                tabIndex={selected || (!engines.some((x) => x.engine === activeEngine && x.installed) && m.installed) ? 0 : -1}
                label={engineLabel(m)}
                onSelect={() => choose(m.engine)}
              />
            );
            if (m.downloading) {
              const d = m.downloading;
              return (
                <Row key={m.engine} leading={radio} label={engineLabel(m)} stacked>
                  <ProgressBar
                    kind="determinate"
                    value={d.total ? d.bytes / d.total : 0}
                    label={progressLabel(d.bytes, d.total, d.eta_s)}
                    ariaLabel={`Downloading ${m.name}`}
                    onCancel={() => stopDownload(m.engine)}
                    className={progressClass}
                  />
                </Row>
              );
            }
            return <Row key={m.engine} leading={radio} label={engineLabel(m)} control={<EngineStatus model={m} onDownload={() => startDownload(m.engine)} />} />;
          })}
        </div>
      </GroupedList>

      <GroupedList caption="Speakers">
        <Row
          label="Speaker models"
          control={
            speaker_models_installed ? (
              <Tooltip content="pyannote segmentation 3.0 · CAM++ · Silero VAD">
                <span>
                  <OkValue>Installed · 3 models</OkValue>
                </span>
              </Tooltip>
            ) : (
              <Value>Not installed</Value>
            )
          }
        />
      </GroupedList>

      {external ? (
        <GroupedList footnote="Link uses the models where they are. Copy makes Meetings Tracker independent of the other app.">
          {copying ? (
            <Row label={`Copying models from ${sourceAppName(external.path)}`} stacked>
              <ProgressBar
                kind="determinate"
                value={copying.total ? copying.bytes / copying.total : 0}
                label={progressLabel(copying.bytes, copying.total, copying.eta_s)}
                ariaLabel="Copying models"
                className={progressClass}
                onCancel={() => {
                  setCopying(null);
                  void cancelCopyExternalModels().then(models.reload, models.reload);
                }}
              />
            </Row>
          ) : (
            <Row
              label={`Models found in ${sourceAppName(external.path)}`}
              description={external.path}
              truncateDescription
              control={
                <>
                  <Button
                    onClick={() => {
                      void linkExternalModels().then(models.reload, models.reload);
                    }}
                  >
                    Link
                  </Button>
                  <Button
                    onClick={() => {
                      setCopying({ bytes: 0, total: external.bytes, eta_s: null });
                      void copyExternalModels();
                    }}
                  >
                    Copy {formatBytes(external.bytes)}
                  </Button>
                </>
              }
            />
          )}
        </GroupedList>
      ) : null}
    </>
  );
}
