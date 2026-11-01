//! Model manager: external discovery, link/copy install, capability probe (BACKEND-SPEC 1.3.8, 6.4).
//!
//! Layout under `<support_dir>/models/`:
//!
//! ```text
//! models/
//!   orukeet-v0.1.0/   tokens.txt encoder.int8.onnx decoder.int8.onnx joiner.int8.onnx   (dir or symlink)
//!   diarization/      sherpa-onnx-pyannote-segmentation-3-0/model.onnx, 3dspeaker_….onnx, [silero_vad.onnx]
//!   .models.json      install provenance per set ("orukeet", "diarization")
//! ```
//!
//! The capability record lives in `<support_dir>/state/engines.json` (BACKEND-SPEC 5.7).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::time::Instant;

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Utc};
use mt_core::ipc::{self, EngineKind};
use mt_core::paths::{
    AppPaths, CAMPPLUS_REL, DIARIZATION_DIR, ExternalModelSet, ModelPaths,
    OPENWHISPR_APP_DIARIZATION, OPENWHISPR_DIARIZATION_REL, OPENWHISPR_ORUKEET_REL, ORUKEET_DIR,
    ORUKEET_FILES, PYANNOTE_REL, SIDECAR_SHERPA_DIARIZE, SIDECAR_SHERPA_OFFLINE_WS,
    SIDECAR_SHERPA_ONLINE_WS, SILERO_REL, SidecarPaths,
};
use mt_core::store::atomic::atomic_write_json;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::constants::{
    CAPABILITY_REPROBE_DAYS, DIARIZE_MODEL_MIN_BYTES, MODEL_COPY_CHUNK_BYTES,
    ONLINE_MAX_CONSECUTIVE_FAILURES, OPENWHISPR_DEV_DIARIZATION, ORUKEET_EXPECTED_BYTES,
    PROGRESS_MIN_INTERVAL_MS, TOKENS_MIN_LINES, WHISPER_EXPECTED_BYTES,
};
use crate::sherpa::ServerKind;
use crate::{Error, Result};

/// Discovers, installs and probes the speech and diarization models.
pub struct ModelManager {
    paths: ModelPaths,
    support: AppPaths,
    sidecars: Option<SidecarPaths>,
    /// Serialises read-modify-write of `engines.json` and `.models.json`.
    state_lock: parking_lot::Mutex<()>,
}

/// How [`ModelManager::install_external`] brings external models into `models/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallMode {
    /// Directory symlink to the external folder (fast, zero bytes; breaks if the external cache is cleared).
    Symlink,
    /// File-by-file copy with progress.
    Copy,
}

/// `state/engines.json` (BACKEND-SPEC 5.7).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineCapabilities {
    /// When the static probe last ran.
    pub probed_at: Option<DateTime<Utc>>,
    /// App version of that probe (a change re-runs the start probe).
    pub app_version: Option<String>,
    /// `sherpa-onnx-online-ws` + Orukeet.
    #[serde(default)]
    pub online_ws: EngineProbe,
    /// `sherpa-onnx-ws` (offline fallback) + Orukeet.
    #[serde(default)]
    pub offline_ws: EngineProbe,
    /// `sherpa-onnx-diarize` + the two diarization models.
    #[serde(default)]
    pub diarize: EngineProbe,
    /// The ONNX Runtime the sherpa binaries load, when known.
    #[serde(default)]
    pub onnxruntime: Option<OnnxRuntimeInfo>,
}

/// Capability of one sherpa binary + model combination.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineProbe {
    /// The sidecar binary resolves.
    #[serde(default)]
    pub present: bool,
    /// All model files exist (and `tokens.txt` has >= 100 lines / diarization models are >= 1 MiB).
    #[serde(default)]
    pub model_ok: bool,
    /// Milliseconds the last successful start took to reach readiness.
    #[serde(default)]
    pub started_ms: Option<u64>,
    /// Why the last start failed (stderr tail), `None` after a success.
    #[serde(default)]
    pub last_failure: Option<String>,
    /// When the last start (successful or not) was recorded.
    #[serde(default)]
    pub checked_at: Option<DateTime<Utc>>,
    /// Start failures since the last success (4.6: the online server is skipped after 2 in a row).
    #[serde(default)]
    pub consecutive_failures: u32,
}

/// `onnxruntime` entry of `engines.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OnnxRuntimeInfo {
    /// Path of the dylib next to the sherpa binaries.
    pub path: String,
    /// Version string (from `.sherpa-onnx-darwin-arm64.json` or the versioned dylib name).
    pub version: String,
}

/// `.models.json` marker written next to installed models (install provenance; BACKEND-SPEC 7.2 `models` row).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelsMarker {
    /// When the set was installed.
    pub installed_at: DateTime<Utc>,
    /// "symlink" | "copy".
    pub mode: String,
    /// The external directory it came from.
    pub source: String,
    /// Bytes of the required files.
    #[serde(default)]
    pub bytes: u64,
}

/// File name of the install marker inside `models/`.
pub const MODELS_MARKER_FILE: &str = ".models.json";
/// File name of the capability record inside `state/`.
pub const ENGINES_JSON: &str = "engines.json";
/// Marker that `scripts/fetch-sherpa.sh` writes beside the sherpa binaries.
pub const SHERPA_MARKER_FILE: &str = ".sherpa-onnx-darwin-arm64.json";

impl ModelManager {
    /// `paths` is normally `support.model_paths()`.
    pub fn new(paths: ModelPaths, support: AppPaths) -> Self {
        Self {
            paths,
            support,
            sidecars: None,
            state_lock: parking_lot::Mutex::new(()),
        }
    }

    /// Lets the capability probe check which sherpa binaries resolve. Without it every `present` is false.
    pub fn with_sidecars(mut self, sidecars: SidecarPaths) -> Self {
        self.sidecars = Some(sidecars);
        self
    }

    /// engines: [orukeet{installed, bytes, live:true}, whisper{installed:false, bytes:1_600_000_000}],
    /// speaker_models_installed, external, active_engine from Settings.
    pub fn status(&self, active_engine: EngineKind) -> ipc::Models {
        let installed = self.paths.orukeet_installed();
        let external = self.find_external();
        let orukeet_bytes = if installed {
            files_len(&self.paths.orukeet_files())
        } else {
            external
                .as_ref()
                .and_then(|e| e.orukeet_dir.as_ref())
                .map(|d| files_len(&ModelPaths::orukeet_files_in(d)))
                .unwrap_or(ORUKEET_EXPECTED_BYTES)
        };
        let speaker_models_installed = self.paths.speaker_models_installed();
        // Only offer what would actually add something.
        let offered = external.filter(|e| {
            (!installed && e.orukeet_dir.is_some())
                || (!speaker_models_installed && e.diarization_dir.is_some())
        });
        ipc::Models {
            engines: vec![
                ipc::ModelInfo {
                    engine: EngineKind::Orukeet,
                    name: "Orukeet v0.1.0".into(),
                    live: true,
                    installed,
                    bytes: orukeet_bytes,
                    downloadable: false,
                    downloading: false,
                },
                ipc::ModelInfo {
                    engine: EngineKind::Whisper,
                    name: "Whisper large-v3-turbo".into(),
                    live: false,
                    installed: false,
                    bytes: WHISPER_EXPECTED_BYTES,
                    downloadable: false,
                    downloading: false,
                },
            ],
            speaker_models_installed,
            external: offered.map(|e| ipc::ExternalModels {
                path: e
                    .orukeet_dir
                    .as_ref()
                    .or(e.diarization_dir.as_ref())
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
                bytes: e.total_bytes,
            }),
            active_engine,
        }
    }

    /// BACKEND-SPEC 6.4 (OpenWhispr locations; `MT_MODELS_FROM` override in tests).
    pub fn find_external(&self) -> Option<ExternalModelSet> {
        let from = std::env::var(ENV_MODELS_FROM)
            .ok()
            .filter(|s| !s.is_empty())
            .map(Utf8PathBuf::from);
        let home = std::env::var("HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(Utf8PathBuf::from);
        self.find_external_with(from.as_deref(), home.as_deref())
    }

    /// [`ModelManager::find_external`] with the environment passed explicitly (testable without env mutation).
    ///
    /// Order: `models_from` (its `orukeet-v0.1.0/`, `diarization/`, `diarization-models/` or itself), the OpenWhispr
    /// caches under `home`, the installed OpenWhispr.app, then the development checkout. Directories that resolve to
    /// this app's own `models/` entries are skipped, so an installed symlink is never offered back.
    pub fn find_external_with(
        &self,
        models_from: Option<&Utf8Path>,
        home: Option<&Utf8Path>,
    ) -> Option<ExternalModelSet> {
        let mut oru = Vec::new();
        let mut dia = Vec::new();
        if let Some(from) = models_from {
            oru.push(from.join(ORUKEET_DIR));
            oru.push(from.to_owned());
            dia.push(from.join(DIARIZATION_DIR));
            dia.push(from.join("diarization-models"));
            dia.push(from.to_owned());
        }
        if let Some(home) = home {
            oru.push(home.join(OPENWHISPR_ORUKEET_REL));
            dia.push(home.join(OPENWHISPR_DIARIZATION_REL));
        }
        dia.push(Utf8PathBuf::from(OPENWHISPR_APP_DIARIZATION));
        dia.push(Utf8PathBuf::from(OPENWHISPR_DEV_DIARIZATION));

        let own_oru = canonical(&self.paths.orukeet_dir());
        let own_dia = canonical(&self.paths.root.join(DIARIZATION_DIR));
        oru.retain(|d| own_oru.is_none() || canonical(d) != own_oru);
        dia.retain(|d| own_dia.is_none() || canonical(d) != own_dia);
        ModelPaths::find_external_in(&oru, &dia)
    }

    /// Links or copies Orukeet + diarization models. Copy streams with progress `(<=` 2 Hz) and writes to `<name>.part`
    /// then renames; verifies sizes only.
    ///
    /// Copy stages everything under `models/.tmp-<id>/` and swaps each set into place only after every file is
    /// complete and fsynced. Cancellation removes the partial copy and ends with a `done` event whose `error` is
    /// `"cancelled"` (frontend-gaps "Backend needs": `cancel_copy_external_models`).
    pub async fn install_external(
        &self,
        mode: InstallMode,
        progress: mpsc::Sender<ipc::ModelsProgressEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let Some(ext) = self.find_external() else {
            let err = Error::ModelMissing("no external model folders found".into());
            send_final(&progress, 0, 0, Some(err.to_string())).await;
            return Err(err);
        };
        self.install_from(&ext, mode, progress, cancel).await
    }

    /// Installs an explicit external set (the onboarding "Choose folder…" picker and tests).
    pub async fn install_from(
        &self,
        ext: &ExternalModelSet,
        mode: InstallMode,
        progress: mpsc::Sender<ipc::ModelsProgressEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let plan = InstallPlan::new(ext);
        if plan.sets.is_empty() {
            let err = Error::ModelMissing("external model set is empty".into());
            send_final(&progress, 0, 0, Some(err.to_string())).await;
            return Err(err);
        }
        let models_dir = self.paths.root.clone();
        tokio::fs::create_dir_all(&models_dir)
            .await
            .map_err(|e| io_err(&models_dir, e))?;
        tracing::info!(
            ?mode,
            total_bytes = plan.total_bytes,
            sets = plan.sets.len(),
            "models: install start"
        );
        let res = match mode {
            InstallMode::Symlink => self.install_symlinks(&plan).await,
            InstallMode::Copy => self.install_copy(&plan, &progress, &cancel).await,
        };
        match res {
            Ok(()) => {
                if let Err(e) = self.write_markers(&plan, mode) {
                    tracing::warn!(error = %e, "models: could not write install marker");
                }
                tracing::info!(?mode, "models: install done");
                send_final(&progress, plan.total_bytes, plan.total_bytes, None).await;
                Ok(())
            }
            Err(Error::Cancelled) => {
                tracing::info!("models: install cancelled");
                send_final(&progress, 0, plan.total_bytes, Some("cancelled".into())).await;
                Err(Error::Cancelled)
            }
            Err(e) => {
                tracing::error!(error = %e, "models: install failed");
                send_final(&progress, 0, plan.total_bytes, Some(e.to_string())).await;
                Err(e)
            }
        }
    }

    /// v1: Orukeet has no public URL -> `Err(Error::NoDownloadUrl)`; whisper -> `Err(Error::Unsupported(..))`.
    pub async fn download(
        &self,
        engine: EngineKind,
        progress: mpsc::Sender<ipc::ModelsProgressEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let _ = cancel;
        let err = match engine {
            EngineKind::Orukeet => Error::NoDownloadUrl(engine),
            EngineKind::Whisper => Error::Unsupported("whisper engine is not in v1"),
        };
        let total = match engine {
            EngineKind::Orukeet => ORUKEET_EXPECTED_BYTES,
            EngineKind::Whisper => WHISPER_EXPECTED_BYTES,
        };
        let ev = ipc::ModelsProgressEvent {
            engine,
            bytes: 0,
            total,
            eta_s: None,
            done: true,
            error: Some(err.to_string()),
        };
        let _ = progress.send(ev).await;
        Err(err)
    }

    /// Reads state/engines.json.
    ///
    /// The static fields (`present`, `model_ok`, `onnxruntime`) are refreshed from disk on every call and written
    /// back best-effort; start results (`started_ms`, `last_failure`) are kept from the file and only change through
    /// [`ModelManager::record_capability`] / [`ModelManager::record_start`]. A missing or corrupt file is a fresh
    /// record, never an error; without sidecar paths every `present` is false.
    pub fn probe_capabilities(&self) -> EngineCapabilities {
        let _g = self.state_lock.lock();
        let mut caps = self.read_engines();
        let resolves = |name: &str| {
            self.sidecars
                .as_ref()
                .is_some_and(|s| s.resolve(name).is_ok())
        };
        let oru_ok = orukeet_model_ok(&self.paths);
        caps.online_ws.present = resolves(SIDECAR_SHERPA_ONLINE_WS);
        caps.online_ws.model_ok = oru_ok;
        caps.offline_ws.present = resolves(SIDECAR_SHERPA_OFFLINE_WS);
        caps.offline_ws.model_ok = oru_ok;
        caps.diarize.present = resolves(SIDECAR_SHERPA_DIARIZE);
        caps.diarize.model_ok = [self.paths.pyannote(), self.paths.campplus()]
            .iter()
            .all(|p| file_len(p).is_some_and(|n| n >= DIARIZE_MODEL_MIN_BYTES));
        caps.onnxruntime = self.sidecars.as_ref().and_then(detect_onnxruntime);
        caps.probed_at = Some(Utc::now());
        caps.app_version = Some(env!("CARGO_PKG_VERSION").to_owned());
        if let Err(e) = self.write_engines(&caps) {
            tracing::warn!(error = %e, "models: could not write engines.json");
        }
        caps
    }

    /// Records the outcome of a server start (or the restart budget running out) in `engines.json`.
    ///
    /// `ok = true` clears `last_failure` and the failure streak; `ok = false` stores `note` (stderr tail) as
    /// `last_failure` and extends the streak.
    pub fn record_capability(&self, kind: ServerKind, ok: bool, note: &str) -> Result<()> {
        self.update_probe(kind, |p| {
            p.checked_at = Some(Utc::now());
            if ok {
                p.present = true;
                p.model_ok = true;
                p.last_failure = None;
                p.consecutive_failures = 0;
            } else {
                p.last_failure = Some(truncate_note(note));
                p.consecutive_failures = if is_model_incompatible(note) {
                    // The model itself cannot run on this server (e.g. Orukeet, a NeMo transducer, on the online
                    // server: "'window_size' does not exist in the metadata"). Retrying will never help, so demote
                    // this server at once instead of paying two failed starts in a meeting.
                    p.consecutive_failures.max(ONLINE_MAX_CONSECUTIVE_FAILURES)
                } else {
                    p.consecutive_failures.saturating_add(1)
                };
            }
        })
    }

    /// Records a successful start that took `started_ms` to reach readiness.
    pub fn record_start(&self, kind: ServerKind, started_ms: u64) -> Result<()> {
        self.update_probe(kind, |p| {
            p.checked_at = Some(Utc::now());
            p.present = true;
            p.model_ok = true;
            p.started_ms = Some(started_ms);
            p.last_failure = None;
            p.consecutive_failures = 0;
        })
    }

    /// The server a meeting should use (6.4/4.6): online when present, models ok and it has not failed to start
    /// twice in a row; else offline under the same rule; else `None` (Problem `model_missing`).
    // Revision R3: 6.4 says "online if last_failure == null", 4.6 says "offline first if the online one failed twice in
    // a row"; this follows 4.6 so one transient failure does not demote the primary engine.
    pub fn select_server(caps: &EngineCapabilities) -> Option<ServerKind> {
        let usable = |p: &EngineProbe| {
            p.present && p.model_ok && p.consecutive_failures < ONLINE_MAX_CONSECUTIVE_FAILURES
        };
        if usable(&caps.online_ws) {
            Some(ServerKind::Online)
        } else if usable(&caps.offline_ws) {
            Some(ServerKind::Offline)
        } else {
            None
        }
    }

    /// Whether the start probe of 6.4 should actually start `kind` once: binary and models are there and the last
    /// recorded start is missing, failed, older than 7 days, or from another app version.
    pub fn needs_start_probe(caps: &EngineCapabilities, kind: ServerKind) -> bool {
        let p = match kind {
            ServerKind::Online => &caps.online_ws,
            ServerKind::Offline => &caps.offline_ws,
        };
        if !(p.present && p.model_ok) {
            return false;
        }
        let stale = p
            .checked_at
            .is_none_or(|t| Utc::now() - t > chrono::Duration::days(CAPABILITY_REPROBE_DAYS));
        let version_changed = caps.app_version.as_deref() != Some(env!("CARGO_PKG_VERSION"));
        p.started_ms.is_none() || p.last_failure.is_some() || stale || version_changed
    }

    /// The install markers of `.models.json` (empty when absent or unreadable).
    pub fn markers(&self) -> BTreeMap<String, ModelsMarker> {
        let path = self.paths.root.join(MODELS_MARKER_FILE);
        match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                tracing::warn!(%path, error = %e, "models: unreadable marker; ignoring");
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        }
    }

    /// The model locations this manager installs into.
    pub fn model_paths(&self) -> &ModelPaths {
        &self.paths
    }

    fn engines_path(&self) -> Utf8PathBuf {
        self.support.state_dir.join(ENGINES_JSON)
    }

    fn read_engines(&self) -> EngineCapabilities {
        let path = self.engines_path();
        match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                tracing::warn!(%path, error = %e, "models: corrupt engines.json; starting fresh");
                EngineCapabilities::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => EngineCapabilities::default(),
            Err(e) => {
                tracing::warn!(%path, error = %e, "models: cannot read engines.json");
                EngineCapabilities::default()
            }
        }
    }

    fn write_engines(&self, caps: &EngineCapabilities) -> Result<()> {
        let path = self.engines_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
        }
        atomic_write_json(&path, caps)?;
        Ok(())
    }

    fn update_probe(&self, kind: ServerKind, f: impl FnOnce(&mut EngineProbe)) -> Result<()> {
        let _g = self.state_lock.lock();
        let mut caps = self.read_engines();
        f(match kind {
            ServerKind::Online => &mut caps.online_ws,
            ServerKind::Offline => &mut caps.offline_ws,
        });
        self.write_engines(&caps)
    }

    fn write_markers(&self, plan: &InstallPlan, mode: InstallMode) -> Result<()> {
        let _g = self.state_lock.lock();
        let mut markers = self.markers();
        for set in &plan.sets {
            markers.insert(
                set.key.to_owned(),
                ModelsMarker {
                    installed_at: Utc::now(),
                    mode: match mode {
                        InstallMode::Symlink => "symlink",
                        InstallMode::Copy => "copy",
                    }
                    .into(),
                    source: set.src_dir.to_string(),
                    bytes: set.bytes(),
                },
            );
        }
        atomic_write_json(&self.paths.root.join(MODELS_MARKER_FILE), &markers)?;
        Ok(())
    }

    async fn install_symlinks(&self, plan: &InstallPlan) -> Result<()> {
        for set in &plan.sets {
            let dest = self.paths.root.join(set.dir_name);
            let link = self.paths.root.join(format!(
                ".link-{}-{}",
                set.dir_name,
                mt_core::ids::shortid()
            ));
            symlink_dir(&set.src_dir, &link)?;
            if let Err(e) = replace_into(&link, &dest).await {
                let _ = tokio::fs::remove_file(&link).await;
                return Err(e);
            }
            tracing::info!(src = %set.src_dir, %dest, "models: linked");
        }
        fsync_dir_best_effort(&self.paths.root);
        Ok(())
    }

    async fn install_copy(
        &self,
        plan: &InstallPlan,
        progress: &mpsc::Sender<ipc::ModelsProgressEvent>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let tmp_root = self
            .paths
            .root
            .join(format!(".tmp-{}", mt_core::ids::shortid()));
        let res = self
            .copy_into_staging(plan, &tmp_root, progress, cancel)
            .await;
        if let Err(e) = res {
            if let Err(rm) = tokio::fs::remove_dir_all(&tmp_root).await
                && rm.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(path = %tmp_root, error = %rm, "models: could not remove partial copy");
            }
            return Err(e);
        }
        for set in &plan.sets {
            let staged = tmp_root.join(set.dir_name);
            let dest = self.paths.root.join(set.dir_name);
            replace_into(&staged, &dest).await?;
        }
        if let Err(e) = tokio::fs::remove_dir_all(&tmp_root).await {
            tracing::warn!(path = %tmp_root, error = %e, "models: could not remove staging dir");
        }
        fsync_dir_best_effort(&self.paths.root);
        Ok(())
    }

    async fn copy_into_staging(
        &self,
        plan: &InstallPlan,
        tmp_root: &Utf8Path,
        progress: &mpsc::Sender<ipc::ModelsProgressEvent>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let mut meter = ProgressMeter::new(plan.total_bytes);
        meter.emit(progress, true);
        for set in &plan.sets {
            for (rel, len) in &set.files {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let src = set.src_dir.join(rel);
                let dst = tmp_root.join(set.dir_name).join(rel);
                copy_file(&src, &dst, *len, &mut meter, progress, cancel).await?;
            }
        }
        Ok(())
    }
}

/// Overrides the external model search with one folder (tests and CI).
pub const ENV_MODELS_FROM: &str = "MT_MODELS_FROM";

/// One model set to install (Orukeet or diarization).
struct SetPlan {
    key: &'static str,
    dir_name: &'static str,
    src_dir: Utf8PathBuf,
    /// (relative path, size)
    files: Vec<(String, u64)>,
}

impl SetPlan {
    fn bytes(&self) -> u64 {
        self.files.iter().map(|(_, n)| n).sum()
    }
}

struct InstallPlan {
    sets: Vec<SetPlan>,
    total_bytes: u64,
}

impl InstallPlan {
    fn new(ext: &ExternalModelSet) -> Self {
        let mut sets = Vec::new();
        if let Some(dir) = &ext.orukeet_dir {
            let files = ORUKEET_FILES
                .iter()
                .map(|f| ((*f).to_owned(), file_len(&dir.join(f)).unwrap_or(0)))
                .collect();
            sets.push(SetPlan {
                key: "orukeet",
                dir_name: ORUKEET_DIR,
                src_dir: dir.clone(),
                files,
            });
        }
        if let Some(dir) = &ext.diarization_dir {
            let mut files: Vec<(String, u64)> = [PYANNOTE_REL, CAMPPLUS_REL]
                .iter()
                .map(|f| ((*f).to_owned(), file_len(&dir.join(f)).unwrap_or(0)))
                .collect();
            if let Some(n) = file_len(&dir.join(SILERO_REL)) {
                files.push((SILERO_REL.to_owned(), n));
            }
            sets.push(SetPlan {
                key: "diarization",
                dir_name: DIARIZATION_DIR,
                src_dir: dir.clone(),
                files,
            });
        }
        let total_bytes = sets.iter().map(SetPlan::bytes).sum();
        Self { sets, total_bytes }
    }
}

/// Throttled progress reporting (<= 2 Hz) with an ETA.
struct ProgressMeter {
    total: u64,
    done: u64,
    started: Instant,
    last_emit: Option<Instant>,
}

impl ProgressMeter {
    fn new(total: u64) -> Self {
        Self {
            total,
            done: 0,
            started: Instant::now(),
            last_emit: None,
        }
    }

    fn add(&mut self, n: u64) {
        self.done = self.done.saturating_add(n);
    }

    fn emit(&mut self, tx: &mpsc::Sender<ipc::ModelsProgressEvent>, force: bool) {
        let now = Instant::now();
        let due = self
            .last_emit
            .is_none_or(|t| now.duration_since(t).as_millis() as u64 >= PROGRESS_MIN_INTERVAL_MS);
        if !(force || due) {
            return;
        }
        self.last_emit = Some(now);
        let secs = self.started.elapsed().as_secs_f64();
        let eta_s = (self.done > 0 && secs > 0.0).then(|| {
            let rate = self.done as f64 / secs;
            (self.total.saturating_sub(self.done) as f64 / rate).ceil() as u64
        });
        // Intermediate events may be dropped when the consumer is slow; the final event is awaited.
        let _ = tx.try_send(ipc::ModelsProgressEvent {
            engine: EngineKind::Orukeet,
            bytes: self.done,
            total: self.total,
            eta_s,
            done: false,
            error: None,
        });
    }
}

async fn send_final(
    tx: &mpsc::Sender<ipc::ModelsProgressEvent>,
    bytes: u64,
    total: u64,
    error: Option<String>,
) {
    let _ = tx
        .send(ipc::ModelsProgressEvent {
            engine: EngineKind::Orukeet,
            bytes,
            total,
            eta_s: None,
            done: true,
            error,
        })
        .await;
}

/// Copies `src` to `<dst>.part`, fsyncs, verifies the size and renames to `dst`.
async fn copy_file(
    src: &Utf8Path,
    dst: &Utf8Path,
    expected: u64,
    meter: &mut ProgressMeter,
    progress: &mpsc::Sender<ipc::ModelsProgressEvent>,
    cancel: &CancellationToken,
) -> Result<()> {
    if let Some(dir) = dst.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| io_err(dir, e))?;
    }
    let part = Utf8PathBuf::from(format!("{dst}.part"));
    let mut input = tokio::fs::File::open(src)
        .await
        .map_err(|e| io_err(src, e))?;
    let mut output = tokio::fs::File::create(&part)
        .await
        .map_err(|e| io_err(&part, e))?;
    let mut buf = vec![0u8; MODEL_COPY_CHUNK_BYTES];
    let mut copied = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let n = input.read(&mut buf).await.map_err(|e| io_err(src, e))?;
        if n == 0 {
            break;
        }
        output
            .write_all(&buf[..n])
            .await
            .map_err(|e| io_err(&part, e))?;
        copied += n as u64;
        meter.add(n as u64);
        meter.emit(progress, false);
    }
    output.flush().await.map_err(|e| io_err(&part, e))?;
    output.sync_all().await.map_err(|e| io_err(&part, e))?;
    drop(output);
    if copied != expected {
        return Err(Error::ModelMissing(format!(
            "{src}: copied {copied} bytes, expected {expected} (file changed during copy?)"
        )));
    }
    tokio::fs::rename(&part, dst)
        .await
        .map_err(|e| io_err(dst, e))?;
    Ok(())
}

/// Moves `src` (a staged dir or a fresh symlink) to `dest`, replacing whatever is there: an existing symlink is
/// overwritten by the rename; an existing real directory is moved aside first and deleted afterwards.
async fn replace_into(src: &Utf8Path, dest: &Utf8Path) -> Result<()> {
    let mut aside = None;
    match tokio::fs::symlink_metadata(dest).await {
        Ok(m) if m.file_type().is_symlink() || m.is_file() => {
            tokio::fs::remove_file(dest)
                .await
                .map_err(|e| io_err(dest, e))?;
        }
        Ok(_) => {
            let old = Utf8PathBuf::from(format!("{dest}.old-{}", mt_core::ids::shortid()));
            tokio::fs::rename(dest, &old)
                .await
                .map_err(|e| io_err(dest, e))?;
            aside = Some(old);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_err(dest, e)),
    }
    if let Err(e) = tokio::fs::rename(src, dest).await {
        // Put the previous install back so a failed swap never leaves nothing.
        if let Some(old) = &aside {
            let _ = tokio::fs::rename(old, dest).await;
        }
        return Err(io_err(dest, e));
    }
    if let Some(old) = aside
        && let Err(e) = tokio::fs::remove_dir_all(&old).await
    {
        tracing::warn!(path = %old, error = %e, "models: could not remove previous install");
    }
    Ok(())
}

#[cfg(unix)]
fn symlink_dir(target: &Utf8Path, link: &Utf8Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).map_err(|e| io_err(link, e))
}

#[cfg(not(unix))]
fn symlink_dir(_target: &Utf8Path, _link: &Utf8Path) -> Result<()> {
    Err(Error::Unsupported(
        "directory symlinks need a unix platform",
    ))
}

fn fsync_dir_best_effort(dir: &Utf8Path) {
    if let Err(e) = mt_core::store::atomic::fsync_dir(dir) {
        tracing::warn!(%dir, error = %e, "models: fsync of models dir failed");
    }
}

/// `model_ok` for the speech servers: the four files exist and `tokens.txt` has >= 100 lines.
pub fn orukeet_model_ok(paths: &ModelPaths) -> bool {
    if !paths.orukeet_installed() {
        return false;
    }
    let tokens = paths.orukeet_dir().join("tokens.txt");
    match std::fs::File::open(&tokens) {
        Ok(f) => BufReader::new(f).lines().take(TOKENS_MIN_LINES).count() >= TOKENS_MIN_LINES,
        Err(_) => false,
    }
}

fn detect_onnxruntime(sidecars: &SidecarPaths) -> Option<OnnxRuntimeInfo> {
    let dir = sidecars.dylib_dir();
    let lib = ["libonnxruntime.dylib", "libonnxruntime.so"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.exists())?;
    #[derive(Deserialize)]
    struct Marker {
        #[serde(default, alias = "onnxruntime_version", alias = "ort_version")]
        version: Option<String>,
    }
    let from_marker = std::fs::read(dir.join(SHERPA_MARKER_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Marker>(&b).ok())
        .and_then(|m| m.version);
    let from_name = || {
        let rd = std::fs::read_dir(&dir).ok()?;
        rd.filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .find_map(|n| {
                n.strip_prefix("libonnxruntime.")
                    .and_then(|r| r.strip_suffix(".dylib").or_else(|| r.strip_suffix(".so")))
                    .filter(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit()))
                    .map(str::to_owned)
            })
    };
    let version = from_marker.or_else(from_name)?;
    Some(OnnxRuntimeInfo {
        path: lib.to_string(),
        version,
    })
}

fn canonical(p: &Utf8Path) -> Option<std::path::PathBuf> {
    std::fs::canonicalize(p).ok()
}

fn file_len(p: &Utf8Path) -> Option<u64> {
    std::fs::metadata(p)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
}

fn files_len(files: &[Utf8PathBuf]) -> u64 {
    files.iter().filter_map(|f| file_len(f)).sum()
}

fn truncate_note(note: &str) -> String {
    const MAX: usize = 2_000;
    if note.len() <= MAX {
        return note.to_owned();
    }
    let mut start = note.len() - MAX;
    while !note.is_char_boundary(start) {
        start += 1;
    }
    note[start..].to_owned()
}

pub(crate) fn io_err(path: &Utf8Path, source: std::io::Error) -> Error {
    Error::Core(mt_core::Error::Io {
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> (tempfile::TempDir, Utf8PathBuf) {
        let d = tempfile::tempdir().expect("tempdir");
        let p = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, p)
    }

    fn manager(root: &Utf8Path) -> ModelManager {
        let support = AppPaths::for_root(&root.join("support"));
        support.ensure_dirs().expect("dirs");
        ModelManager::new(support.model_paths(), support)
    }

    fn write(p: &Utf8Path, bytes: &[u8]) {
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, bytes).expect("write");
    }

    /// External OpenWhispr-like tree: orukeet (tokens with 150 lines) + diarization (+ silero).
    fn external(root: &Utf8Path) -> Utf8PathBuf {
        let from = root.join("from");
        let oru = from.join(ORUKEET_DIR);
        for f in ORUKEET_FILES {
            if f == "tokens.txt" {
                let t: String = (0..150).map(|i| format!("tok{i} {i}\n")).collect();
                write(&oru.join(f), t.as_bytes());
            } else {
                write(&oru.join(f), &vec![7u8; 3_000]);
            }
        }
        let dia = from.join(DIARIZATION_DIR);
        write(&dia.join(PYANNOTE_REL), &vec![1u8; 2_000]);
        write(&dia.join(CAMPPLUS_REL), &vec![2u8; 2_500]);
        write(&dia.join(SILERO_REL), &[3u8; 100]);
        from
    }

    #[test]
    fn discovery_with_models_from_and_home() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let from = external(&root);
        let set = m.find_external_with(Some(&from), None).expect("found");
        assert_eq!(
            set.orukeet_dir.as_deref(),
            Some(from.join(ORUKEET_DIR).as_path())
        );
        assert_eq!(
            set.diarization_dir.as_deref(),
            Some(from.join(DIARIZATION_DIR).as_path())
        );
        assert_eq!(
            set.total_bytes,
            3 * 3_000 + files_len(&[from.join(ORUKEET_DIR).join("tokens.txt")]) + 4_600
        );

        // The same layout under a fake $HOME's OpenWhispr cache.
        let home = root.join("home");
        let cache = home.join(OPENWHISPR_ORUKEET_REL);
        std::fs::create_dir_all(cache.parent().expect("p")).expect("mkdir");
        std::fs::rename(from.join(ORUKEET_DIR), &cache).expect("mv");
        let set = m.find_external_with(None, Some(&home)).expect("home");
        assert_eq!(set.orukeet_dir.as_deref(), Some(cache.as_path()));
    }

    #[test]
    fn incomplete_external_dir_is_rejected() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let from = external(&root);
        std::fs::write(from.join(ORUKEET_DIR).join("joiner.int8.onnx"), b"").expect("empty");
        let set = m
            .find_external_with(Some(&from), None)
            .expect("diarization still found");
        assert!(set.orukeet_dir.is_none());
    }

    #[tokio::test]
    async fn symlink_install_and_marker() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let from = external(&root);
        let set = m.find_external_with(Some(&from), None).expect("set");
        let (tx, mut rx) = mpsc::channel(64);
        m.install_from(&set, InstallMode::Symlink, tx, CancellationToken::new())
            .await
            .expect("install");
        let dir = m.model_paths().orukeet_dir();
        assert!(
            std::fs::symlink_metadata(&dir)
                .expect("meta")
                .file_type()
                .is_symlink()
        );
        assert!(m.model_paths().orukeet_installed());
        assert!(m.model_paths().speaker_models_installed());
        let markers = m.markers();
        assert_eq!(markers["orukeet"].mode, "symlink");
        assert_eq!(
            markers["diarization"].source,
            from.join(DIARIZATION_DIR).as_str()
        );
        let mut last = None;
        while let Ok(ev) = rx.try_recv() {
            last = Some(ev);
        }
        let last = last.expect("final event");
        assert!(last.done && last.error.is_none());
        // Installed sets are no longer offered as external.
        assert!(m.status(EngineKind::Orukeet).external.is_none());
        // The installed symlink resolves to the external dir but is never offered back from `models/`.
        // (A real OpenWhispr install on the test machine may still be offered; only `models/` itself must not be.)
        let offered = m.find_external_with(Some(&m.model_paths().root), None);
        let root = m.model_paths().root.clone();
        assert!(offered.as_ref().is_none_or(|e| {
            e.orukeet_dir.is_none()
                && e.diarization_dir
                    .as_ref()
                    .is_none_or(|d| !d.starts_with(&root))
        }));
    }

    #[tokio::test]
    async fn copy_install_replaces_symlink_and_reports_progress() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let from = external(&root);
        let set = m.find_external_with(Some(&from), None).expect("set");
        let (tx, _rx) = mpsc::channel(64);
        m.install_from(&set, InstallMode::Symlink, tx, CancellationToken::new())
            .await
            .expect("link");
        let (tx, mut rx) = mpsc::channel(64);
        m.install_from(&set, InstallMode::Copy, tx, CancellationToken::new())
            .await
            .expect("copy");
        let dir = m.model_paths().orukeet_dir();
        let meta = std::fs::symlink_metadata(&dir).expect("meta");
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        assert!(m.model_paths().orukeet_installed());
        assert!(
            m.model_paths().silero().exists(),
            "silero copied when present"
        );
        assert_eq!(m.markers()["orukeet"].mode, "copy");
        let evs: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(evs.len() >= 2);
        let last = evs.last().expect("last");
        assert!(last.done);
        assert_eq!(last.bytes, last.total);
        assert_eq!(last.total, set.total_bytes);
        // No staging or .part leftovers.
        let leftovers: Vec<_> = std::fs::read_dir(&m.model_paths().root)
            .expect("rd")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".tmp-") || n.contains(".old-") || n.starts_with(".link-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[tokio::test]
    async fn cancelled_copy_leaves_nothing_and_reports_cancelled() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let from = external(&root);
        let set = m.find_external_with(Some(&from), None).expect("set");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (tx, mut rx) = mpsc::channel(64);
        let err = m
            .install_from(&set, InstallMode::Copy, tx, cancel)
            .await
            .expect_err("cancelled");
        assert!(matches!(err, Error::Cancelled));
        assert!(!m.model_paths().orukeet_dir().exists());
        let evs: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let last = evs.last().expect("event");
        assert_eq!(last.error.as_deref(), Some("cancelled"));
        let names: Vec<_> = std::fs::read_dir(&m.model_paths().root)
            .expect("rd")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".tmp-"))
            .collect();
        assert!(names.is_empty());
    }

    #[test]
    fn probe_without_sidecars_is_present_false_not_error() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let caps = m.probe_capabilities();
        assert!(!caps.online_ws.present && !caps.offline_ws.present && !caps.diarize.present);
        assert!(!caps.online_ws.model_ok);
        assert!(caps.probed_at.is_some());
        assert!(root.join("support/state").join(ENGINES_JSON).exists());
        assert_eq!(ModelManager::select_server(&caps), None);
    }

    #[test]
    fn probe_with_sidecars_and_models() {
        let (_d, root) = tmp();
        let sc = root.join("bin");
        for name in [SIDECAR_SHERPA_ONLINE_WS, SIDECAR_SHERPA_DIARIZE] {
            write(&sc.join(name), b"#!/bin/sh\n");
        }
        let m = manager(&root).with_sidecars(SidecarPaths {
            dir: sc,
            host_suffix: "",
        });
        let from = external(&root);
        let oru = m.model_paths().orukeet_dir();
        std::fs::create_dir_all(m.model_paths().root.as_std_path()).expect("mkdir");
        symlink_dir(&from.join(ORUKEET_DIR), &oru).expect("link");
        let caps = m.probe_capabilities();
        assert!(caps.online_ws.present && caps.online_ws.model_ok);
        assert!(!caps.offline_ws.present && caps.offline_ws.model_ok);
        assert!(
            caps.diarize.present && !caps.diarize.model_ok,
            "models < 1 MiB and not installed"
        );
        assert_eq!(ModelManager::select_server(&caps), Some(ServerKind::Online));
        assert!(ModelManager::needs_start_probe(&caps, ServerKind::Online));
        assert!(!ModelManager::needs_start_probe(&caps, ServerKind::Offline));
    }

    #[test]
    fn short_tokens_file_is_not_model_ok() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let oru = m.model_paths().orukeet_dir();
        for f in ORUKEET_FILES {
            write(&oru.join(f), b"a 1\nb 2\n");
        }
        assert!(m.model_paths().orukeet_installed());
        assert!(!orukeet_model_ok(m.model_paths()));
    }

    #[test]
    fn capability_records_and_failure_streak() {
        let (_d, root) = tmp();
        let m = manager(&root);
        m.record_start(ServerKind::Online, 8_120).expect("record");
        let caps = m.probe_capabilities();
        assert_eq!(caps.online_ws.started_ms, Some(8_120));
        // probe recomputes present/model_ok from disk (no sidecars here) but keeps start results.
        assert!(caps.online_ws.last_failure.is_none());

        let mut caps = EngineCapabilities::default();
        caps.online_ws = EngineProbe {
            present: true,
            model_ok: true,
            ..Default::default()
        };
        caps.offline_ws = caps.online_ws.clone();
        m.record_capability(ServerKind::Online, false, "Failed to load model")
            .expect("rec");
        m.record_capability(ServerKind::Online, false, "Failed again")
            .expect("rec");
        let on_disk = m.read_engines();
        assert_eq!(on_disk.online_ws.consecutive_failures, 2);
        assert_eq!(
            on_disk.online_ws.last_failure.as_deref(),
            Some("Failed again")
        );
        caps.online_ws.consecutive_failures = on_disk.online_ws.consecutive_failures;
        assert_eq!(
            ModelManager::select_server(&caps),
            Some(ServerKind::Offline)
        );
        m.record_capability(ServerKind::Online, true, "")
            .expect("rec");
        assert_eq!(m.read_engines().online_ws.consecutive_failures, 0);
    }

    #[test]
    fn corrupt_engines_json_is_fresh_record() {
        let (_d, root) = tmp();
        let m = manager(&root);
        std::fs::write(m.engines_path(), b"{not json").expect("write");
        let caps = m.probe_capabilities();
        assert!(caps.probed_at.is_some());
    }

    #[tokio::test]
    async fn download_is_not_available_in_v1() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let (tx, mut rx) = mpsc::channel(4);
        let e = m
            .download(EngineKind::Orukeet, tx.clone(), CancellationToken::new())
            .await
            .expect_err("no url");
        assert!(matches!(e, Error::NoDownloadUrl(EngineKind::Orukeet)));
        let e = m
            .download(EngineKind::Whisper, tx, CancellationToken::new())
            .await
            .expect_err("unsupported");
        assert!(matches!(e, Error::Unsupported(_)));
        assert!(rx.recv().await.expect("event").done);
    }

    #[test]
    fn status_shapes_engines() {
        let (_d, root) = tmp();
        let m = manager(&root);
        let s = m.status(EngineKind::Orukeet);
        assert_eq!(s.engines.len(), 2);
        assert_eq!(s.engines[0].engine, EngineKind::Orukeet);
        assert!(s.engines[0].live && !s.engines[0].installed);
        assert_eq!(s.engines[1].bytes, WHISPER_EXPECTED_BYTES);
        assert!(!s.engines[1].installed);
        assert!(!s.speaker_models_installed);
    }

    #[test]
    fn onnxruntime_detection_from_versioned_name() {
        let (_d, root) = tmp();
        let sc = root.join("bin");
        write(&sc.join("libonnxruntime.dylib"), b"x");
        write(&sc.join("libonnxruntime.1.28.2.dylib"), b"x");
        let info = detect_onnxruntime(&SidecarPaths {
            dir: sc.clone(),
            host_suffix: "",
        })
        .expect("info");
        assert_eq!(info.version, "1.28.2");
        write(
            &sc.join(SHERPA_MARKER_FILE),
            br#"{"onnxruntime_version":"9.9.9"}"#,
        );
        let info = detect_onnxruntime(&SidecarPaths {
            dir: sc,
            host_suffix: "",
        })
        .expect("info");
        assert_eq!(info.version, "9.9.9");
    }
}

/// Whether a server's stderr says the model is structurally incompatible with that server (not a transient failure).
pub(crate) fn is_model_incompatible(note: &str) -> bool {
    let n = note.to_ascii_lowercase();
    n.contains("does not exist in the metadata") || n.contains("unsupported model type")
}

#[cfg(test)]
mod incompatible_tests {
    use super::is_model_incompatible;

    #[test]
    fn online_server_metadata_error_is_incompatible() {
        assert!(is_model_incompatible(
            "'window_size' does not exist in the metadata"
        ));
        assert!(!is_model_incompatible("bind: address already in use"));
    }
}
