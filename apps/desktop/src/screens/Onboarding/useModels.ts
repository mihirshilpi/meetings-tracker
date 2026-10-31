import { useCallback, useEffect, useState } from "react";
import {
  cancelDownload,
  copyExternalModels,
  downloadModel,
  getModels,
  linkExternalModels,
  type EngineId,
  type ModelsInfo,
  type ModelsProgressEvent,
} from "../../ipc";
import { useBackendEvent } from "../../state";

export type ModelOperation = { kind: "download"; engine: EngineId } | { kind: "copy" } | null;

export interface ModelProgress {
  bytes: number;
  total: number;
  eta_s: number | null;
}

export interface ModelsState {
  info: ModelsInfo | null;
  /** The install that is running, if any. */
  operation: ModelOperation;
  progress: ModelProgress | null;
  error: string | null;
  /** True once any engine is installed: Continue is enabled. */
  engineInstalled: boolean;
  refresh(): Promise<void>;
  download(engine: EngineId): Promise<void>;
  cancel(): Promise<void>;
  link(): Promise<void>;
  copy(): Promise<void>;
}

/**
 * Models for the onboarding page: `get_models` plus `models://progress` and
 * `models://found_external`. Progress for a copy from OpenWhispr and for a
 * download arrive on the same event, so the running operation is tracked here.
 */
export function useModels(): ModelsState {
  const [info, setInfo] = useState<ModelsInfo | null>(null);
  const [operation, setOperation] = useState<ModelOperation>(null);
  const [progress, setProgress] = useState<ModelProgress | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    const next = await getModels();
    setInfo(next);
    // A download that was already running when the page opened.
    const running = next.engines.find((e) => e.downloading);
    if (running?.downloading) {
      setOperation((op) => op ?? { kind: "download", engine: running.engine });
      setProgress(running.downloading);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    void getModels().then((next) => {
      if (cancelled) return;
      setInfo(next);
      const running = next.engines.find((e) => e.downloading);
      if (running?.downloading) {
        setOperation({ kind: "download", engine: running.engine });
        setProgress(running.downloading);
      }
    });
    return () => {
      cancelled = true;
    };
  }, []);

  useBackendEvent("models://found_external", (external) => {
    setInfo((i) => (i ? { ...i, external } : i));
  });

  useBackendEvent("models://progress", (e: ModelsProgressEvent) => {
    if (operation === null) return;
    if (operation.kind === "download" && e.engine !== operation.engine) return;
    if (e.error) {
      setError(e.error);
      setOperation(null);
      setProgress(null);
      void refresh();
      return;
    }
    setProgress({ bytes: e.bytes, total: e.total, eta_s: e.eta_s });
    if (e.done) {
      setOperation(null);
      setProgress(null);
      void refresh();
    }
  });

  const download = useCallback(
    async (engine: EngineId) => {
      setError(null);
      const model = info?.engines.find((e) => e.engine === engine);
      setOperation({ kind: "download", engine });
      setProgress({ bytes: 0, total: model?.bytes ?? 0, eta_s: null });
      await downloadModel(engine);
    },
    [info],
  );

  const cancel = useCallback(async () => {
    if (operation?.kind === "download") await cancelDownload(operation.engine);
    setOperation(null);
    setProgress(null);
    await refresh();
  }, [operation, refresh]);

  const link = useCallback(async () => {
    setError(null);
    await linkExternalModels();
    await refresh();
  }, [refresh]);

  const copy = useCallback(async () => {
    setError(null);
    setOperation({ kind: "copy" });
    setProgress({ bytes: 0, total: info?.external?.bytes ?? 0, eta_s: null });
    await copyExternalModels();
  }, [info]);

  const engineInstalled = info?.engines.some((e) => e.installed) ?? false;

  return { info, operation, progress, error, engineInstalled, refresh, download, cancel, link, copy };
}
