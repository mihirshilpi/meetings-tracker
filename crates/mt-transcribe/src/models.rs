//! Model manager: external discovery, link/copy install, capability probe (BACKEND-SPEC 1.3.8, 6.4).

use chrono::{DateTime, Utc};
use mt_core::ipc::{self, EngineKind};
use mt_core::paths::{AppPaths, ExternalModelSet, ModelPaths};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::Result;
use crate::sherpa::ServerKind;

pub struct ModelManager {
    paths: ModelPaths,
    support: AppPaths,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallMode {
    Symlink,
    Copy,
}

/// `state/engines.json` (BACKEND-SPEC 5.7).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineCapabilities {
    pub probed_at: Option<DateTime<Utc>>,
    pub app_version: Option<String>,
    pub online_ws: EngineProbe,
    pub offline_ws: EngineProbe,
    pub diarize: EngineProbe,
    pub onnxruntime: Option<OnnxRuntimeInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineProbe {
    pub present: bool,
    pub model_ok: bool,
    pub started_ms: Option<u64>,
    pub last_failure: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OnnxRuntimeInfo {
    pub path: String,
    pub version: String,
}

/// `.models.json` marker written next to installed models (install provenance; BACKEND-SPEC 7.2 `models` row).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelsMarker {
    pub installed_at: DateTime<Utc>,
    pub mode: String,
    pub source: String,
}

impl ModelManager {
    pub fn new(paths: ModelPaths, support: AppPaths) -> Self {
        Self { paths, support }
    }

    /// engines: [orukeet{installed, bytes, live:true}, whisper{installed:false, bytes:1_600_000_000}],
    /// speaker_models_installed, external, active_engine from Settings.
    pub fn status(&self, active_engine: EngineKind) -> ipc::Models {
        todo!()
    }

    /// BACKEND-SPEC 6.4 (OpenWhispr locations; `MT_MODELS_FROM` override in tests).
    pub fn find_external(&self) -> Option<ExternalModelSet> {
        todo!()
    }

    /// Links or copies Orukeet + diarization models. Copy streams with progress `(<=` 2 Hz) and writes to `<name>.part`
    /// then renames; verifies sizes only.
    pub async fn install_external(
        &self,
        mode: InstallMode,
        progress: mpsc::Sender<ipc::ModelsProgressEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        todo!()
    }

    /// v1: Orukeet has no public URL -> `Err(Error::NoDownloadUrl)`; whisper -> `Err(Error::Unsupported(..))`.
    pub async fn download(
        &self,
        engine: EngineKind,
        progress: mpsc::Sender<ipc::ModelsProgressEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        todo!()
    }

    /// Reads state/engines.json.
    pub fn probe_capabilities(&self) -> EngineCapabilities {
        todo!()
    }

    pub fn record_capability(&self, kind: ServerKind, ok: bool, note: &str) -> Result<()> {
        todo!()
    }

    pub fn model_paths(&self) -> &ModelPaths {
        &self.paths
    }
}

pub const ENV_MODELS_FROM: &str = "MT_MODELS_FROM";
