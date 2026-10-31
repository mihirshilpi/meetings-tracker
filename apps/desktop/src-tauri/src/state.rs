//! `AppState` (BACKEND-SPEC 1.5.1). Bootstrap order (3.1): logging → paths → settings → index → recovery scan →
//! permissions → detection service → tray → HUD panel → shortcuts → autostart sync → deep-link →
//! `models://found_external` → ready.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use mt_core::index::Index;
use mt_core::paths::{AppPaths, SidecarPaths};
use mt_core::problem::ProblemSet;
use mt_core::settings::Settings;
use mt_core::ui_state::UiState;
use mt_transcribe::diarize::Diarizer;
use mt_transcribe::engine::Engine;
use mt_transcribe::models::ModelManager;
use mt_transcribe::sherpa::SherpaServer;
use parking_lot::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use crate::detection::DetectionService;
use crate::hud::HudController;
use crate::permissions::PermissionsService;
use crate::recording::RecordingController;
use crate::tray::TrayController;

pub struct AppState {
    pub paths: Arc<RwLock<AppPaths>>,
    pub settings: Arc<RwLock<Settings>>,
    pub ui_state: Arc<RwLock<UiState>>,
    /// rw connection; single writer
    pub index: Arc<Mutex<Index>>,
    pub sidecars: SidecarPaths,
    pub models: Arc<ModelManager>,
    /// Built lazily on first need; swapped by set_active_engine.
    pub engine: Arc<RwLock<Option<Arc<dyn Engine>>>>,
    pub sherpa: Arc<SherpaServer>,
    pub diarizer: Arc<Diarizer>,
    pub recording: Arc<RecordingController>,
    pub detection: Arc<DetectionService>,
    pub permissions: Arc<PermissionsService>,
    pub problems: Arc<Mutex<ProblemSet>>,
    pub hud: Arc<HudController>,
    pub tray: Arc<TrayController>,
    pub levels_subscribers: AtomicUsize,
    pub downloads: Arc<Mutex<Option<CancellationToken>>>,
    pub started_at: Instant,
}

impl AppState {
    /// Runs the bootstrap order above inside Tauri `setup()`.
    #[cfg(feature = "desktop")]
    pub fn bootstrap(app: &tauri::AppHandle) -> crate::Result<Self> {
        todo!()
    }
}
