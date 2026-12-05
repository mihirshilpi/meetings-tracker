//! `AppState` (BACKEND-SPEC 1.5.1). Bootstrap order (3.1): logging → paths → settings → index → recovery scan →
//! permissions → detection service → tray → HUD panel → shortcuts → autostart sync → deep-link →
//! `models://found_external` → ready.
//!
//! `bootstrap` builds the state (everything up to the detection service) inside Tauri `setup()`; [`post_setup`]
//! runs the native surfaces and background loops once the state is managed. The shared user actions (start, stop,
//! keep, switch, problem actions) live here so commands, the tray, the HUD and the shortcut behave identically.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Instant;

use mt_core::ids::MeetingId;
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
use crate::recording::processing::ProcessingRunner;
use crate::storage::StorageCache;
use crate::tray::TrayController;

/// GitHub repository for `report_issue`.
pub const ISSUE_REPO: &str = "mihirshilpi/meetings-tracker";
/// How long the tray's "recent meetings" list is cached.
const RECENT_CACHE_MS: u64 = 10_000;
/// Under `state/`: one record per running sidecar (`mt_capture::supervisor::registry`).
pub const SIDECAR_RECORDS_DIR: &str = "sidecars";
/// How long after launch the text of older meetings' snapshots starts being read.
pub const SNAPSHOT_BACKFILL_DELAY_S: u64 = 45;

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
    /// Reads the text off snapshots (`macos-frame-ocr`).
    pub frame_text: Arc<dyn crate::recording::snapshots::FrameTextBackend>,
    pub recording: Arc<RecordingController>,
    pub detection: Arc<DetectionService>,
    pub permissions: Arc<PermissionsService>,
    pub problems: Arc<Mutex<ProblemSet>>,
    pub hud: Arc<HudController>,
    pub tray: Arc<TrayController>,
    pub levels_subscribers: AtomicUsize,
    pub downloads: Arc<Mutex<Option<CancellationToken>>>,
    pub started_at: Instant,
    /// Post-recording processing (finalising → diarizing → indexing).
    pub processing: Arc<ProcessingRunner>,
    /// Kept audio: retention sweep, pin, delete, run again.
    pub audio: crate::audio_keep::AudioKeep,
    /// `get_storage` du cache.
    pub storage_cache: StorageCache,
    /// A running `copy_external_models` (`cancel_copy_external_models`).
    pub copy_cancel: Arc<Mutex<Option<CancellationToken>>>,
    /// Launched by autostart (`--background`): do not show `main`.
    pub background_launch: bool,
    /// The app is quitting (the exit handler must not ask twice).
    pub quitting: AtomicBool,
    recent_cache: Mutex<Option<(Instant, Vec<RecentMeeting>)>>,
    /// Vocabulary, people, marks, auto-export and the meeting-ended hook.
    pub extras: Arc<crate::extras::Extras>,
}

/// `(id, title, when)` of a tray "recent meetings" row.
pub type RecentMeeting = (MeetingId, String, String);

impl AppState {
    /// The tray's last three meetings `(id, title, when)` (cached for 10 s).
    pub fn recent_meetings(&self) -> Vec<RecentMeeting> {
        if let Some((at, v)) = self.recent_cache.lock().as_ref()
            && at.elapsed().as_millis() < u128::from(RECENT_CACHE_MS)
        {
            return v.clone();
        }
        let rows = self
            .index
            .lock()
            .list_meetings_in(
                mt_core::ipc::SidebarScope::All,
                chrono::Utc::now(),
                &chrono::Local,
            )
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "tray: recent meetings query failed");
                Vec::new()
            });
        let v: Vec<_> = rows
            .into_iter()
            .filter(|r| r.processing.is_none() && !r.unreadable)
            .take(3)
            .map(|r| {
                let when = r
                    .started_at
                    .with_timezone(&chrono::Local)
                    .format("%a %H:%M")
                    .to_string();
                (r.id, r.title.unwrap_or_else(|| "Meeting".to_owned()), when)
            })
            .collect();
        *self.recent_cache.lock() = Some((Instant::now(), v.clone()));
        v
    }

    /// Drops the recent-meetings cache (a meeting became ready or was deleted).
    pub fn invalidate_recent(&self) {
        *self.recent_cache.lock() = None;
        self.storage_cache.invalidate();
    }

    /// The tray status block for the current state (pure apart from reading the controller).
    pub fn tray_status(
        &self,
        snap: &mt_core::ipc::RecordingState,
        problem: Option<&mt_core::ipc::Problem>,
        detected: Option<&mt_core::ipc::DetectedCall>,
    ) -> crate::tray::TrayStatus {
        use crate::tray::TrayStatus;
        use mt_core::ipc::{ProblemCode, RecordingStateKind as K};
        let now = chrono::Utc::now();
        match snap.state {
            K::Recording | K::Grace => {
                let live = self.recording.live_status();
                let elapsed_ms = snap
                    .started_at
                    .map_or(0, |s| (now - s).num_milliseconds().max(0) as u64);
                TrayStatus::Recording {
                    app_label: match live.as_ref().map(|l| l.app) {
                        Some(mt_core::ipc::App::Teams) => "Teams",
                        Some(mt_core::ipc::App::Zoom) => "Zoom",
                        Some(mt_core::ipc::App::Meet) => "Meet",
                        Some(mt_core::ipc::App::Slack) => "Slack",
                        Some(mt_core::ipc::App::Manual) | None => "Manual",
                    },
                    elapsed_ms,
                    grace_left_ms: snap
                        .grace_ends_at
                        .map(|e| (e - now).num_milliseconds().max(0) as u64),
                    last_lines: live
                        .as_ref()
                        .map(|l| l.last_lines.clone())
                        .unwrap_or_default(),
                    speaking: live.as_ref().and_then(|l| l.speaking.clone()),
                    names_available: snap.streams.names,
                    snapshots: snap.streams.snapshots.then(|| {
                        live.as_ref()
                            .map_or((0, None), |l| (l.frames, l.last_frame_ago_ms))
                    }),
                }
            }
            K::Processing => {
                let stage = match self.recording.state() {
                    crate::recording::ControllerState::Processing { stage, .. } => stage,
                    _ => mt_core::ipc::ProcessingStage::Finalising,
                };
                let duration_ms = snap
                    .meeting_id
                    .as_ref()
                    .and_then(|id| self.index.lock().get_summary(id).ok())
                    .map_or(0, |s| s.duration_ms);
                TrayStatus::Processing { duration_ms, stage }
            }
            K::Idle | K::Detected => match (problem, detected) {
                (Some(p), _) if p.code != ProblemCode::DiarizationFailed => TrayStatus::Problem {
                    title: p.title.clone(),
                    body: p.body.clone(),
                    action: p.action.as_ref().map(|a| a.label.clone()),
                },
                (_, Some(call)) => TrayStatus::Detected {
                    title: call.title.clone(),
                    since_ms: (now - call.detected_at).num_milliseconds().max(0) as u64,
                },
                _ => TrayStatus::Idle,
            },
        }
    }

    /// Inputs of the tray menu.
    pub fn tray_context(
        &self,
        snap: &mt_core::ipc::RecordingState,
        problem: Option<&mt_core::ipc::Problem>,
        detected: Option<&mt_core::ipc::DetectedCall>,
        settings: &Settings,
    ) -> crate::tray::TrayContext {
        crate::tray::TrayContext {
            status: self.tray_status(snap, problem, detected),
            shortcut_label: crate::tray::shortcut_label(&settings.record_shortcut),
            recent: self.recent_meetings(),
        }
    }
}

/// Minutes east of UTC of the local zone right now. The index's today/week scopes take the zone itself
/// (`chrono::Local`) instead: an offset cannot say where midnight was before a DST change.
pub fn local_tz_minutes() -> i32 {
    chrono::Local::now().offset().local_minus_utc() / 60
}

#[cfg(feature = "desktop")]
pub use desktop::*;

#[cfg(feature = "desktop")]
mod desktop {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use mt_capture::adapters::{DetectorSet, watched_bundle_prefixes};
    use mt_capture::mic_listener::MicListenerShared;
    use mt_capture::observer::{MeetingObserverProtocol, ObserverClient};
    use mt_core::ids::CallId;
    use mt_core::ipc::{self, PermissionKind, ProblemCode};
    use mt_core::store::journal::scan_for_recovery;
    use mt_transcribe::diarize::DiarizeConfig;
    use mt_transcribe::sherpa::offline::SherpaOfflineWs;
    use mt_transcribe::sherpa::online::SherpaOnlineWs;
    use mt_transcribe::sherpa::{ServerKind, SherpaServerConfig};
    use tauri::{AppHandle, Manager};

    use super::*;
    use crate::detection::DetectionContext;
    use crate::events::{self, EventSink};
    use crate::hooks::{DetectionLink, PermissionView, UiHooks};
    use crate::permissions::{PermissionsFile, TccReading};
    use crate::recording::capture::SessionCaptureFactory;
    use crate::recording::processing::ProcessingDeps;
    use crate::recording::recovery;
    use crate::recording::{ControllerConfig, ControllerDeps, StartArgs, StopCause};

    /// [`UiHooks`] over the Tauri app: HUD variants, tray refresh.
    pub struct DesktopHooks {
        app: AppHandle,
    }

    impl DesktopHooks {
        fn state(&self) -> Option<tauri::State<'_, AppState>> {
            self.app.try_state::<AppState>()
        }

        fn show(&self, ev: ipc::HudShowEvent) {
            if let Some(s) = self.state() {
                s.hud.show(&self.app, ev);
            }
        }

        fn refresh_tray_later(&self) {
            // Off the caller's stack: hooks are called from inside controller / pipeline code paths.
            let app = self.app.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(s) = app.try_state::<AppState>() {
                    s.tray.refresh(&app);
                }
            });
        }
    }

    impl UiHooks for DesktopHooks {
        fn call_prompt(&self, call: &ipc::DetectedCall, blocked: bool) {
            let v = if blocked {
                ipc::HudVariant::Blocked
            } else {
                ipc::HudVariant::Detected
            };
            if let Some(s) = self.state() {
                s.hud.hide_variants(
                    &self.app,
                    &[ipc::HudVariant::Detected, ipc::HudVariant::Blocked],
                );
            }
            self.show(HudController::event(v, Some(call.clone()), None, None));
            self.refresh_tray_later();
        }

        fn call_offer_switch(&self, call: &ipc::DetectedCall) {
            self.show(HudController::event(
                ipc::HudVariant::NewCall,
                Some(call.clone()),
                None,
                None,
            ));
        }

        fn call_gone(&self, call_id: &CallId) {
            if let Some(s) = self.state() {
                s.hud.hide_call(&self.app, call_id);
            }
            self.refresh_tray_later();
        }

        fn recording_started(&self, ev: &ipc::RecordingStartedEvent) {
            if let Some(s) = self.state() {
                s.hud.hide_variants(
                    &self.app,
                    &[
                        ipc::HudVariant::Detected,
                        ipc::HudVariant::Blocked,
                        ipc::HudVariant::NewCall,
                    ],
                );
                let meeting = s.recording.live_detail(&ev.meeting_id).map(|d| d.summary);
                s.hud.show(
                    &self.app,
                    HudController::event(ipc::HudVariant::Recording, None, meeting, None),
                );
            }
            self.refresh_tray_later();
        }

        fn grace_started(&self, meeting_id: &MeetingId, ends_at: chrono::DateTime<chrono::Utc>) {
            if let Some(s) = self.state() {
                let meeting = s.recording.live_detail(meeting_id).map(|d| d.summary);
                s.hud.show_grace(&self.app, meeting, ends_at);
            }
            self.refresh_tray_later();
        }

        fn grace_cancelled(&self, _meeting_id: &MeetingId) {
            if let Some(s) = self.state() {
                s.hud.hide_grace(&self.app);
            }
            self.refresh_tray_later();
        }

        fn recording_finished(&self, _meeting_id: &MeetingId) {
            if let Some(s) = self.state() {
                s.hud.hide_grace(&self.app);
                s.hud
                    .hide_variants(&self.app, &[ipc::HudVariant::Recording]);
            }
            self.refresh_tray_later();
        }

        fn meeting_ready(&self, summary: &ipc::MeetingSummary, disk_full: bool) {
            let Some(s) = self.state() else { return };
            s.invalidate_recent();
            let showing = crate::windows::main_frontmost(&self.app)
                && s.ui_state.read().selected_id.as_ref() == Some(&summary.id);
            // A disk-full stop always surfaces the HUD: the user must learn the recording was cut short.
            if crate::hud::announce_saved(summary.duration_ms, disk_full, showing) {
                tracing::info!(meeting_id = %summary.id, disk_full, "HUD C");
                let mut ev =
                    HudController::event(ipc::HudVariant::Saved, None, Some(summary.clone()), None);
                if disk_full {
                    ev.title = Some(crate::consts::HUD_SAVED_DISK_FULL_TITLE.to_owned());
                }
                s.hud.show(&self.app, ev);
            }
            self.refresh_tray_later();
        }

        fn problem_raised(&self, ev: &ipc::ProblemRaisedEvent, while_recording: bool) {
            if while_recording
                && crate::hud::problem_interrupts(ev.problem.code)
                && !crate::windows::main_frontmost(&self.app)
            {
                self.show(HudController::event(
                    ipc::HudVariant::Problem,
                    None,
                    None,
                    Some(ev.problem.clone()),
                ));
            }
            self.refresh_tray_later();
        }

        fn problem_cleared(&self, _code: ProblemCode) {
            // The page shows "Back to full recording" for 3 s on `problem://cleared`; the panel goes after that.
            let app = self.app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(crate::consts::HUD_D_CLEARED_MS)).await;
                if let Some(s) = app.try_state::<AppState>() {
                    s.hud.hide_variants(&app, &[ipc::HudVariant::Problem]);
                    s.tray.refresh(&app);
                }
            });
        }

        fn state_changed(&self) {
            self.refresh_tray_later();
        }
    }

    fn exe_dir() -> camino::Utf8PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .and_then(|p| camino::Utf8PathBuf::from_path_buf(p).ok())
            .unwrap_or_else(|| camino::Utf8PathBuf::from("."))
    }

    /// Opens (and migrates) the index; an unusable database is moved aside and rebuilt from the folders.
    pub fn open_index(paths: &AppPaths) -> crate::Result<Index> {
        match Index::open_rw(&paths.db_path).and_then(|mut i| i.migrate().map(|_| i)) {
            Ok(mut i) => {
                crate::groups::sync_mirror(&mut i, paths);
                Ok(i)
            }
            Err(e) => {
                // The folders are the truth: move the broken database aside and rebuild it (4.9 last row).
                tracing::error!(error = %e, db = %paths.db_path, "index unusable; rebuilding from the folders");
                let aside = paths
                    .db_path
                    .with_extension(format!("sqlite.bad-{}", chrono::Utc::now().timestamp()));
                if let Err(e) = std::fs::rename(&paths.db_path, &aside) {
                    tracing::warn!(error = %e, "could not move the broken index aside");
                }
                for ext in ["sqlite-wal", "sqlite-shm"] {
                    let _ = std::fs::remove_file(paths.db_path.with_extension(ext));
                }
                let mut index = Index::open_rw(&paths.db_path)?;
                index.migrate()?;
                let stats = index.rebuild(&paths.meetings_dir)?;
                tracing::info!(?stats, "index rebuilt");
                crate::groups::sync_mirror(&mut index, paths);
                Ok(index)
            }
        }
    }

    impl AppState {
        /// Runs the bootstrap order above inside Tauri `setup()`.
        pub fn bootstrap(app: &tauri::AppHandle) -> crate::Result<Self> {
            // Clients below spawn tokio tasks; setup() runs outside the runtime.
            let rt = tauri::async_runtime::handle();
            let _guard = rt.inner().enter();
            // Every event the windows get also feeds the live transcript feed (docs/LIVE-FEED.md).
            let events: Arc<dyn EventSink> = crate::live::install(app);
            let hooks: Arc<dyn UiHooks> = Arc::new(DesktopHooks { app: app.clone() });

            // paths → settings
            let base = AppPaths::discover()?;
            let settings = Settings::load_or_default(&base)?;
            let paths =
                base.with_storage_root(camino::Utf8PathBuf::from(&settings.storage_location));
            paths.ensure_dirs()?;
            // Sidecars of a previous run that crashed (own process groups, so nothing killed them), then record
            // ours so the same holds for this run.
            let sidecar_records = paths.state_dir.join(SIDECAR_RECORDS_DIR);
            let reaped = mt_capture::supervisor::registry::reap_orphans(&sidecar_records);
            if !reaped.is_empty() {
                tracing::warn!(?reaped, "killed sidecars left over from a previous run");
            }
            mt_capture::supervisor::registry::set_dir(Some(sidecar_records));
            match mt_core::store::journal::purge_stale_tmp_files(&paths, chrono::Utc::now()) {
                Ok(n) if n > 0 => tracing::info!(removed = n, "stale tmp files purged"),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "tmp purge failed"),
            }
            let ui_state = UiState::load_or_default(&paths).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "ui-state unreadable; defaults");
                UiState::default()
            });

            // index
            let index = Arc::new(Mutex::new(open_index(&paths)?));

            // models, engines, diarizer
            let sidecars = SidecarPaths::discover(&exe_dir());
            let model_paths = paths.model_paths();
            let models = Arc::new(
                ModelManager::new(model_paths.clone(), paths.clone())
                    .with_sidecars(sidecars.clone()),
            );
            let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
            let sherpa = Arc::new(
                SherpaServer::new(SherpaServerConfig {
                    kind: ServerKind::Online,
                    models: model_paths.clone(),
                    sidecars: sidecars.clone(),
                    cores,
                })
                .with_capability_store(models.clone()),
            );
            let diarizer = Arc::new(Diarizer::new(DiarizeConfig::new(
                model_paths,
                sidecars.clone(),
            )));

            let paths = Arc::new(RwLock::new(paths));
            let settings = Arc::new(RwLock::new(settings));
            let problems = Arc::new(Mutex::new(ProblemSet::new()));
            let engine: Arc<RwLock<Option<Arc<dyn Engine>>>> = Arc::new(RwLock::new(None));

            // permissions
            let perm_file = PermissionsFile::load(&paths.read());
            let permissions = Arc::new(PermissionsService::new(TccReading::now().screen_preflight));
            permissions.set_system_audio(perm_file.system_audio);
            if let Err(e) = permissions.to_file().save(&paths.read()) {
                tracing::warn!(error = %e, "permissions.json write failed");
            }

            // detection service
            let mic_listener = sidecars
                .resolve(mt_core::paths::SIDECAR_MIC_LISTENER)
                .is_ok()
                .then(|| MicListenerShared::start(sidecars.clone(), [std::process::id()]));
            let observer = sidecars
                .resolve(mt_core::paths::SIDECAR_MEETING_OBSERVER)
                .is_ok()
                .then(|| {
                    Arc::new(ObserverClient::start(
                        sidecars.clone(),
                        MeetingObserverProtocol {
                            bundle_prefixes: watched_bundle_prefixes(),
                            self_pid: std::process::id(),
                            ax: settings.read().read_speaker_names && permissions.accessibility(),
                            adapter_path: None,
                            // support dir, not the (movable) storage root: this is about the app, not a meeting.
                            diagnostics_dir: Some(paths.read().support_dir.join("diagnostics")),
                        },
                    ))
                });
            let detection = Arc::new(DetectionService::new(
                DetectorSet::new(),
                mic_listener.clone(),
                observer.clone(),
                events.clone(),
            ));
            detection.set_timeline_dir(paths.read().support_dir.join("diagnostics").as_std_path());

            // processing + recording
            let processing = Arc::new(ProcessingRunner::new());
            let recording = Arc::new(RecordingController::new(events.clone()));
            recording.set_calendar_source(Arc::new(crate::calendar::HelperCalendar::new(
                sidecars
                    .resolve(mt_core::paths::SIDECAR_CALENDAR_EVENTS)
                    .ok()
                    .map(|p| p.into_std_path_buf()),
            )));
            let extras = crate::extras::Extras::new(paths.clone(), index.clone(), events.clone());
            let frame_text: Arc<dyn crate::recording::snapshots::FrameTextBackend> = Arc::new(
                crate::recording::snapshots::VisionText::new(sidecars.clone()),
            );
            let engine_factory: crate::recording::EngineFactory = {
                let sherpa = sherpa.clone();
                let models = models.clone();
                let paths = paths.clone();
                let sidecars = sidecars.clone();
                Arc::new(move |s: &Settings| {
                    if s.effective_engine() != ipc::EngineKind::Orukeet {
                        return None;
                    }
                    let mp = paths.read().model_paths();
                    if !mp.orukeet_installed() {
                        return None;
                    }
                    let caps = models.probe_capabilities();
                    match ModelManager::select_server(&caps) {
                        Some(ServerKind::Offline) => {
                            let srv = Arc::new(
                                SherpaServer::new(SherpaServerConfig {
                                    kind: ServerKind::Offline,
                                    models: mp,
                                    sidecars: sidecars.clone(),
                                    cores,
                                })
                                .with_capability_store(models.clone()),
                            );
                            Some(Arc::new(SherpaOfflineWs::new(srv)) as Arc<dyn Engine>)
                        }
                        _ => Some(Arc::new(SherpaOnlineWs::new(sherpa.clone())) as Arc<dyn Engine>),
                    }
                })
            };
            processing.configure(ProcessingDeps {
                extras: Some(extras.clone()),
                frame_text: frame_text.clone(),
                paths: paths.clone(),
                settings: settings.clone(),
                index: index.clone(),
                problems: problems.clone(),
                events: events.clone(),
                hooks: hooks.clone(),
                diarizer: diarizer.clone(),
                on_stage: Some(recording.stage_callback()),
                encoder: mt_core::audio_codec::SystemEncoder::detect().map(|e| {
                    tracing::info!(encoder = e.name(), "kept audio encoder");
                    Arc::new(e) as Arc<dyn mt_core::kept_audio::AudioEncoder>
                }),
                engine: Some({
                    let slot = engine.clone();
                    let factory = engine_factory.clone();
                    let settings = settings.clone();
                    Arc::new(move || {
                        if let Some(e) = slot.read().clone() {
                            return Some(e);
                        }
                        let built = factory(&settings.read())?;
                        *slot.write() = Some(built.clone());
                        Some(built)
                    })
                }),
            });
            recording.configure(
                ControllerConfig::default(),
                ControllerDeps {
                    paths: paths.clone(),
                    settings: settings.clone(),
                    index: index.clone(),
                    problems: problems.clone(),
                    sidecars: sidecars.clone(),
                    engine_slot: engine.clone(),
                    engine_factory,
                    capture: Arc::new(SessionCaptureFactory::new(mic_listener, observer)),
                    mic: Arc::new(mt_capture::mic::default_mic),
                    permissions: permissions.clone(),
                    processing: processing.clone(),
                    hooks: hooks.clone(),
                    disk_probe: None,
                },
            );
            let link: Arc<dyn DetectionLink> = detection.clone();
            recording.set_detection_link(Arc::downgrade(&link));
            detection.attach(DetectionContext {
                settings: settings.clone(),
                permissions: permissions.clone(),
                hooks: hooks.clone(),
                controller: Arc::downgrade(&recording),
            });

            // recovery scan (3.4)
            {
                let p = paths.read().clone();
                let mut idx = index.lock();
                let items = scan_for_recovery(&p, &idx, &crate::platform::process::pid_alive)?;
                if !items.is_empty() {
                    tracing::info!(items = items.len(), "recovery");
                }
                let actions =
                    tauri::async_runtime::block_on(recovery::recover(&p, &mut idx, items))?;
                drop(idx);
                for action in &actions {
                    if let recovery::RecoveryAction::FinishedRecording { id } = action
                        && let Ok(m) =
                            mt_core::store::meeting_json::MeetingJson::read(&p.meeting_dir(id))
                    {
                        events::emit_meeting_recovered(
                            events.as_ref(),
                            &m.to_summary(Some(ipc::ProcessingStage::Finalising)),
                        );
                    }
                    if let Some(job) = recovery::processing_job(action)
                        && let Err(e) = processing.enqueue(job)
                    {
                        tracing::error!(error = %e, "recovered processing could not be queued");
                    }
                }
            }

            let args: Vec<String> = std::env::args().collect();
            let audio = crate::audio_keep::AudioKeep {
                paths: paths.clone(),
                settings: settings.clone(),
                index: index.clone(),
                events: events.clone(),
                processing: processing.clone(),
            };
            Ok(Self {
                extras,
                paths,
                settings,
                ui_state: Arc::new(RwLock::new(ui_state)),
                index,
                sidecars,
                models,
                engine,
                sherpa,
                diarizer,
                frame_text,
                recording,
                detection,
                permissions,
                problems,
                hud: Arc::new(HudController::new()),
                tray: Arc::new(TrayController::new()),
                levels_subscribers: AtomicUsize::new(0),
                downloads: Arc::new(Mutex::new(None)),
                started_at: Instant::now(),
                audio,
                processing,
                storage_cache: StorageCache::new(),
                copy_cancel: Arc::new(Mutex::new(None)),
                background_launch: crate::deeplink::is_background(&args),
                quitting: AtomicBool::new(false),
                recent_cache: Mutex::new(None),
            })
        }

        /// Starts a recording from the UI (`start_recording`, HUD A, tray, shortcut). Refused without Screen
        /// Recording; a `call_id` that is no longer the detected call records manually.
        pub async fn start_recording(&self, call_id: Option<CallId>) -> crate::Result<()> {
            if !self.permissions.screen_granted() {
                return Err(crate::Error::ScreenPermission);
            }
            let args = match (call_id, self.detection.current_call()) {
                (Some(id), Some(call)) if call.call_id == id => StartArgs::Teams { call },
                (Some(id), _) => {
                    tracing::info!(call_id = %id, "requested call is gone; recording manually");
                    StartArgs::Manual
                }
                (None, _) => StartArgs::Manual,
            };
            self.recording.start_and_link(args).await.map(|_| ())
        }

        /// Stop the live recording, then record `call_id` (HUD E / `switch_recording`).
        pub async fn switch_recording(&self, call_id: CallId) -> crate::Result<()> {
            self.recording.stop(StopCause::Switch).await?;
            self.start_recording(Some(call_id)).await
        }

        /// The record shortcut: idle → start (the detected call if any), recording → stop, grace → keep.
        pub async fn record_shortcut(&self, _app: &AppHandle) -> crate::Result<()> {
            use ipc::RecordingStateKind as K;
            match self.recording.snapshot().state {
                K::Recording => self.recording.stop(StopCause::User).await,
                K::Grace => self.recording.keep().await,
                K::Idle | K::Detected | K::Processing => {
                    let call = self.detection.current_call().map(|c| c.call_id);
                    self.start_recording(call).await
                }
            }
        }

        /// Tray primary item for the current status.
        pub async fn tray_primary(&self, app: &AppHandle) -> crate::Result<()> {
            use crate::tray::TrayStatus;
            let snap = self.recording.snapshot();
            let problem = self.problems.lock().current().cloned();
            let detected = self.detection.current_call();
            match self.tray_status(&snap, problem.as_ref(), detected.as_ref()) {
                TrayStatus::Idle => self.start_recording(None).await,
                TrayStatus::Detected { .. } => {
                    self.start_recording(detected.map(|c| c.call_id)).await
                }
                TrayStatus::Recording { grace_left_ms, .. } => {
                    if grace_left_ms.is_some() {
                        self.recording.keep().await
                    } else if crate::tray::click_raced_recording_start(
                        snap.started_at,
                        chrono::Utc::now(),
                    ) {
                        // The menu was opened while idle ("Record Now"); automatic recording began before the
                        // click landed, so the same click would now mean "Stop". Seen on 2026-11-17: a call was
                        // recorded for 0.13 s, stopped, and started again by a second click.
                        tracing::info!("tray: ignoring a click that raced the start of recording");
                        Ok(())
                    } else {
                        self.recording.stop(StopCause::User).await
                    }
                }
                TrayStatus::Processing { .. } => {
                    if let Some(id) = snap.meeting_id {
                        crate::windows::open_meeting(app, id, None);
                    }
                    Ok(())
                }
                TrayStatus::Problem { .. } => match problem.and_then(|p| p.action) {
                    Some(a) => run_problem_action(app, &a.command, None).await,
                    None => Ok(()),
                },
            }
        }

        /// Tray secondary item: "Not for This Call" while detected, "Stop Now" during the stop grace.
        pub async fn tray_secondary(&self, _app: &AppHandle) -> crate::Result<()> {
            use ipc::RecordingStateKind as K;
            let snap = self.recording.snapshot();
            match snap.state {
                K::Grace => self.recording.stop(StopCause::User).await,
                _ => {
                    if let Some(call) = self.detection.current_call() {
                        self.detection.ignore(&call.call_id);
                    }
                    Ok(())
                }
            }
        }
    }

    /// Runs a `Problem.action.command` ("verb" or "verb:arg").
    pub async fn run_problem_action(
        app: &AppHandle,
        command: &str,
        meeting: Option<MeetingId>,
    ) -> crate::Result<()> {
        let (verb, arg) = match command.split_once(':') {
            Some((v, a)) => (v, Some(a)),
            None => (command, None),
        };
        tracing::info!(verb, ?arg, "problem action");
        match verb {
            "open_privacy_pane" => {
                let kind = match arg {
                    Some("microphone") => PermissionKind::Microphone,
                    Some("accessibility") => PermissionKind::Accessibility,
                    _ => PermissionKind::Screen,
                };
                open_privacy_pane(app, kind)
            }
            "open_logs" => open_logs(app),
            "open_settings" => crate::windows::show_settings(app, arg),
            "rerun_diarization" => {
                let Some(state) = app.try_state::<AppState>() else {
                    return Ok(());
                };
                let id = meeting.or_else(|| {
                    state
                        .problems
                        .lock()
                        .all()
                        .into_iter()
                        .find(|(p, _)| p.code == ProblemCode::DiarizationFailed)
                        .and_then(|(_, m)| m.cloned())
                });
                match id {
                    Some(id) => {
                        let ev = state.problems.lock().clear(ProblemCode::DiarizationFailed);
                        if let Some(ev) = ev {
                            events::emit_problem_cleared(app, &ev);
                        }
                        state
                            .processing
                            .run(id, ipc::ProcessingStage::Diarizing, true)
                            .await
                    }
                    None => Ok(()),
                }
            }
            "report_issue" => {
                let code = arg
                    .and_then(|a| {
                        serde_json::from_value(serde_json::Value::String(a.to_owned())).ok()
                    })
                    .unwrap_or(ProblemCode::AxAdapter);
                report_issue(app, code)
            }
            other => {
                tracing::warn!(command = other, "unknown problem action");
                Ok(())
            }
        }
    }

    /// `x-apple.systempreferences:…Privacy_{Microphone|ScreenCapture|Accessibility}`.
    pub fn privacy_pane_url(kind: PermissionKind) -> &'static str {
        match kind {
            PermissionKind::Microphone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            PermissionKind::Screen => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            PermissionKind::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
        }
    }

    /// Opens System Settings at the privacy pane for `kind`.
    pub fn open_privacy_pane(app: &AppHandle, kind: PermissionKind) -> crate::Result<()> {
        use tauri_plugin_opener::OpenerExt;
        app.opener()
            .open_url(privacy_pane_url(kind), None::<&str>)
            .map_err(|e| crate::Error::Internal(format!("open privacy pane: {e}")))
    }

    /// Reveals the logs folder.
    pub fn open_logs(app: &AppHandle) -> crate::Result<()> {
        use tauri_plugin_opener::OpenerExt;
        let Some(state) = app.try_state::<AppState>() else {
            return Ok(());
        };
        let dir = state.paths.read().logs_dir.clone();
        std::fs::create_dir_all(&dir).map_err(|e| mt_core::Error::Io {
            path: dir.clone(),
            source: e,
        })?;
        app.opener()
            .open_path(dir.as_str(), None::<&str>)
            .map_err(|e| crate::Error::Internal(format!("open logs: {e}")))
    }

    /// Opens a prefilled GitHub issue (versions + the last 50 log lines, capped at 6 KB).
    pub fn report_issue(app: &AppHandle, code: ProblemCode) -> crate::Result<()> {
        use tauri_plugin_opener::OpenerExt;
        let logs_dir = app
            .try_state::<AppState>()
            .map(|s| s.paths.read().logs_dir.clone());
        let tail: Vec<String> = logs_dir
            .map(|d| crate::logging::tail_latest(&d, 50))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();
        let url = issue_url(&app.package_info().version.to_string(), code, &tail);
        app.opener()
            .open_url(url, None::<&str>)
            .map_err(|e| crate::Error::Internal(format!("report issue: {e}")))
    }

    /// Exit: confirm while recording, finish the recording (≤ 15 s, finalising only), stop helpers, exit.
    pub async fn quit(app: &AppHandle) {
        let Some(state) = app.try_state::<AppState>() else {
            app.exit(0);
            return;
        };
        if state.quitting.swap(true, Ordering::SeqCst) {
            return;
        }
        if state.recording.live_meeting().is_some() {
            if let Some(w) = app.get_webview_window(crate::windows::MAIN) {
                let ok = crate::platform::alert::confirm_sheet(
                    &w,
                    "Stop recording and quit?",
                    "The recording so far is saved; processing finishes the next time you open the app.",
                    "Stop and Quit",
                    true,
                )
                .await;
                if !ok {
                    state.quitting.store(false, Ordering::SeqCst);
                    return;
                }
            }
            let budget = Duration::from_millis(crate::consts::QUIT_FINISH_TIMEOUT_MS);
            match tokio::time::timeout(budget, state.recording.stop(StopCause::Quit)).await {
                Ok(Ok(())) => tracing::info!("recording finished for quit"),
                Ok(Err(e)) => tracing::error!(error = %e, "stop at quit failed"),
                Err(_) => {
                    tracing::error!("stop at quit exceeded 15 s; exiting (recovery resumes it)")
                }
            }
        } else if state.recording.state() == crate::recording::ControllerState::Test {
            let _ = state.recording.stop(StopCause::User).await;
        }
        state.recording.shutdown();
        state.detection.shutdown();
        state.sherpa.stop().await;
        // Whatever is still running (the diarizer of a background job, helpers mid-restart) must not outlive us:
        // `exit` runs no destructors. A job cut short resumes from `.processing.json` at the next launch.
        let killed = mt_capture::supervisor::registry::kill_all();
        if killed > 0 {
            tracing::info!(killed, "sidecars still running at exit were killed");
        }
        tracing::info!("exit");
        app.exit(0);
    }

    /// Native surfaces and background loops, after `bootstrap` and `manage`.
    /// `MT_SMOKE=1` (scripts/smoke-macos.sh, BACKEND-SPEC 6.5): record [`SMOKE_RECORD`] manually, stop, wait for
    /// processing and exit 0, or exit 1 on any failure. The script points `MT_FAKE_MIC_WAV` and `MT_SIDECAR_DIR` at
    /// the fakes.
    pub const ENV_SMOKE: &str = "MT_SMOKE";
    /// How long the smoke run records.
    pub const SMOKE_RECORD: Duration = Duration::from_secs(10);
    /// Upper bound for processing after the smoke recording stops.
    const SMOKE_PROCESSING_TIMEOUT: Duration = Duration::from_secs(90);

    async fn run_smoke(app: AppHandle) {
        let code = match smoke_once(&app).await {
            Ok(id) => {
                tracing::info!(meeting_id = %id, "smoke: meeting recorded and processed; exiting 0");
                0
            }
            Err(e) => {
                tracing::error!(error = %e, "smoke: failed; exiting 1");
                1
            }
        };
        app.exit(code);
    }

    async fn smoke_once(app: &AppHandle) -> crate::Result<mt_core::ids::MeetingId> {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(crate::Error::Internal("smoke: no app state".into()));
        };
        if std::env::var_os(mt_capture::mic::ENV_FAKE_MIC_WAV).is_none() {
            tracing::warn!("smoke: MT_FAKE_MIC_WAV is not set; the real microphone is used");
        }
        tracing::info!(secs = SMOKE_RECORD.as_secs(), "smoke: recording");
        let started = state.recording.start_and_link(StartArgs::Manual).await?;
        tokio::time::sleep(SMOKE_RECORD).await;
        state.recording.stop(StopCause::User).await?;
        tokio::time::timeout(
            SMOKE_PROCESSING_TIMEOUT,
            state.recording.wait_processing_idle(),
        )
        .await
        .map_err(|_| crate::Error::Internal("smoke: processing did not finish in time".into()))?;
        Ok(started.meeting_id)
    }

    /// Lets the webview load frame images (`convertFileSrc`) from the storage root. The static scope in
    /// `tauri.conf.json` covers the default location; a user-chosen location is added here at launch and on change.
    pub fn allow_asset_scope(app: &AppHandle, storage_root: &camino::Utf8Path) {
        match app
            .asset_protocol_scope()
            .allow_directory(storage_root, true)
        {
            Ok(()) => tracing::debug!(root = %storage_root, "asset scope allows the storage root"),
            Err(e) => {
                tracing::warn!(root = %storage_root, error = %e, "asset scope: storage root not allowed; frame images will not load")
            }
        }
    }

    pub fn post_setup(app: &AppHandle) -> crate::Result<()> {
        let state = app.state::<AppState>();
        let settings = state.settings.read().clone();
        let storage_root = state.paths.read().storage_root.clone();
        allow_asset_scope(app, &storage_root);

        // tray → HUD panel → shortcuts → autostart → windows
        if let Err(e) = state.tray.create(app) {
            tracing::error!(error = %e, "tray could not be created");
        }
        if let Err(e) = state.hud.create(app) {
            tracing::error!(error = %e, "HUD panel could not be created");
        }
        if let Err(e) = crate::shortcuts::register(app, &settings.record_shortcut) {
            tracing::warn!(error = %e, "record shortcut unavailable");
        }
        let mark_shortcut = state.extras.automation().mark_shortcut;
        if mark_shortcut == settings.record_shortcut {
            tracing::warn!("mark shortcut equals the record shortcut; not registered");
        } else if let Err(e) = crate::shortcuts::register_mark(app, &mark_shortcut) {
            tracing::warn!(error = %e, "mark shortcut unavailable");
        }
        sync_autostart(app, settings.launch_at_login);
        if let Some(main) = app.get_webview_window(crate::windows::MAIN) {
            crate::windows::install_close_to_hide(&main);
        }
        if !settings.onboarding_complete {
            if let Err(e) = crate::windows::show_onboarding(app) {
                tracing::error!(error = %e, "onboarding window failed");
            }
        } else if !state.background_launch
            && let Err(e) = crate::windows::show_main(app)
        {
            tracing::error!(error = %e, "main window failed");
        }
        // macOS lists the app under Privacy & Security only once it has asked. Onboarding asks; if the grant was
        // reset since (tccutil, a re-signed build), ask again on the next foreground launch.
        if settings.onboarding_complete
            && !state.background_launch
            && crate::platform::tcc::microphone_status()
                == crate::platform_api::MicStatus::NotDetermined
        {
            tracing::info!("microphone access not decided; asking at launch");
            let handle = app.clone();
            crate::platform::tcc::request_microphone(move |granted| {
                tracing::info!(granted, "microphone prompt answered (launch)");
                tauri::async_runtime::spawn(async move { refresh_permissions(&handle).await });
            });
        }

        // deep links delivered at launch / while running
        {
            use tauri_plugin_deep_link::DeepLinkExt;
            let handle = app.clone();
            app.deep_link().on_open_url(move |ev| {
                let urls: Vec<String> = ev.urls().iter().map(|u| u.to_string()).collect();
                crate::deeplink::handle_urls(&handle, &urls);
            });
            match app.deep_link().get_current() {
                Ok(Some(urls)) => {
                    let urls: Vec<String> = urls.iter().map(|u| u.to_string()).collect();
                    crate::deeplink::handle_urls(app, &urls);
                }
                Ok(None) => {}
                Err(e) => tracing::debug!(error = %e, "deep link: no launch url"),
            }
        }

        // models://found_external
        if !state.models.model_paths().orukeet_installed()
            && let Some(ext) = state.models.find_external()
        {
            let path = ext
                .orukeet_dir
                .as_ref()
                .or(ext.diarization_dir.as_ref())
                .map(ToString::to_string)
                .unwrap_or_default();
            events::emit_models_found_external(
                app,
                &ipc::ModelsFoundExternalEvent {
                    path,
                    bytes: ext.total_bytes,
                },
            );
        }

        // Background: detection, controller ticker, permission poll, sleep/wake, appearance, engine pre-warm.
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let Some(state) = handle.try_state::<AppState>() else {
                return;
            };
            state.detection.start();
            state.recording.start_ticker();
            // Kept audio past its retention goes at launch and every few hours after.
            let audio = state.audio.clone();
            tauri::async_runtime::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(
                    mt_core::kept_audio::SWEEP_INTERVAL_SECS,
                ));
                loop {
                    tick.tick().await;
                    let audio = audio.clone();
                    let _ = tokio::task::spawn_blocking(move || audio.sweep()).await;
                }
            });
            let warm = {
                let s = state.settings.read();
                s.effective_engine() == ipc::EngineKind::Orukeet
            } && state.models.model_paths().orukeet_installed();
            if warm {
                // Through the controller, so the server warmed is the one a recording will use. Warming
                // `state.sherpa` (the online server) was wasted wherever the offline server is the usable one: the
                // first meeting after launch then still waited for the models.
                let recording = state.recording.clone();
                tokio::spawn(async move {
                    if let Err(e) = recording.prewarm_engine().await {
                        tracing::warn!(error = %e, "engine pre-warm failed");
                    }
                });
            }
            tokio::spawn(permission_poll(handle.clone()));
            // Meetings recorded before snapshots were read get their text in the background. Nothing is
            // deleted here; removing repeated snapshots from old meetings is the Storage pane's button.
            if state.frame_text.available() {
                let paths = state.paths.read().clone();
                let index = state.index.clone();
                let frame_text = state.frame_text.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(SNAPSHOT_BACKFILL_DELAY_S))
                        .await;
                    crate::recording::snapshots::library_pass(
                        paths,
                        index,
                        frame_text,
                        crate::recording::snapshots::PassOptions::default(),
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await;
                });
            }
            if std::env::var(ENV_SMOKE).is_ok_and(|v| v == "1") {
                tokio::spawn(run_smoke(handle.clone()));
            }
        });

        // The wall clock as well: `Instant` does not advance while the Mac sleeps, so it would measure ~0.
        let sleep_at: Arc<Mutex<Option<std::time::SystemTime>>> = Arc::new(Mutex::new(None));
        let handle = app.clone();
        let observer = crate::platform::power::register(move |ev| match ev {
            crate::platform_api::PowerEvent::WillSleep => {
                *sleep_at.lock() = Some(std::time::SystemTime::now())
            }
            crate::platform_api::PowerEvent::DidWake => {
                let slept = sleep_at
                    .lock()
                    .take()
                    .and_then(|t| t.elapsed().ok())
                    .unwrap_or_default();
                let handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(s) = handle.try_state::<AppState>() {
                        s.recording.on_sleep_wake(slept).await;
                    }
                });
            }
        });
        // Registration lives as long as the app (the macOS observer unregisters on drop).
        #[cfg_attr(not(target_os = "macos"), allow(clippy::forget_non_drop))]
        std::mem::forget(observer);

        let handle = app.clone();
        crate::platform::appearance::watch(move |a| events::emit_system_appearance(&handle, &a));
        tracing::info!(
            elapsed_ms = state.started_at.elapsed().as_millis() as u64,
            "ready"
        );
        Ok(())
    }

    /// Keeps the login item in sync with `launch_at_login` (no-op in dev builds).
    pub fn sync_autostart(app: &AppHandle, on: bool) {
        use tauri_plugin_autostart::ManagerExt;
        if tauri::is_dev() {
            tracing::debug!(on, "autostart sync skipped in dev");
            return;
        }
        let al = app.autolaunch();
        let r = if on { al.enable() } else { al.disable() };
        if let Err(e) = r {
            tracing::warn!(on, error = %e, "autostart sync failed");
        }
    }

    /// Re-reads the permissions now; each change is persisted, emitted as `permission://changed` and fed to the
    /// recording controller and the detector.
    pub async fn refresh_permissions(app: &AppHandle) {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let changes = state.permissions.poll();
        if changes.is_empty() {
            return;
        }
        let paths = state.paths.read().clone();
        if let Err(e) = state.permissions.to_file().save(&paths) {
            tracing::warn!(error = %e, "permissions.json write failed");
        }
        for ev in changes {
            events::emit_permission_changed(app, &ev);
            state.recording.on_permission_changed(&ev).await;
            if ev.kind == PermissionKind::Screen && ev.granted {
                state.detection.screen_granted();
            }
        }
        state.tray.refresh(app);
    }

    async fn permission_poll(app: AppHandle) {
        loop {
            let wait = {
                let Some(state) = app.try_state::<AppState>() else {
                    return;
                };
                let active =
                    crate::windows::any_visible(&app) || state.recording.live_meeting().is_some();
                PermissionsService::poll_interval_ms(active)
            };
            refresh_permissions(&app).await;
            tokio::time::sleep(Duration::from_millis(wait)).await;
        }
    }
}

/// `https://github.com/<repo>/issues/new?title=<code>&body=<versions + log tail>` with the body capped at 6 KB.
pub fn issue_url(
    app_version: &str,
    code: mt_core::ipc::ProblemCode,
    log_tail: &[String],
) -> String {
    let code_s = serde_json::to_value(code)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{code:?}"));
    let mut body = format!(
        "Problem: {code_s}\nApp: {app_version}\nOS: {} {}\n\nLast log lines:\n```\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let budget = crate::consts::REPORT_ISSUE_MAX_BYTES.saturating_sub(body.len() + 4);
    let mut lines: Vec<&str> = Vec::new();
    let mut used = 0;
    for l in log_tail.iter().rev() {
        if used + l.len() + 1 > budget {
            break;
        }
        used += l.len() + 1;
        lines.push(l);
    }
    lines.reverse();
    for l in lines {
        body.push_str(l);
        body.push('\n');
    }
    body.push_str("```\n");
    format!(
        "https://github.com/{ISSUE_REPO}/issues/new?title={}&body={}",
        urlencoding::encode(&code_s),
        urlencoding::encode(&body)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_url_is_capped_and_encoded() {
        let lines: Vec<String> = (0..500)
            .map(|i| format!("line {i} {}", "x".repeat(40)))
            .collect();
        let url = issue_url("0.1.0", mt_core::ipc::ProblemCode::AudioTap, &lines);
        assert!(url.starts_with(
            "https://github.com/mihirshilpi/meetings-tracker/issues/new?title=audio_tap&body="
        ));
        let body = url.split("&body=").nth(1).expect("body");
        let decoded = urlencoding::decode(body).expect("decode");
        assert!(decoded.len() <= crate::consts::REPORT_ISSUE_MAX_BYTES);
        assert!(decoded.contains("line 499"), "the newest lines are kept");
        assert!(!decoded.contains("line 0 "), "the oldest lines are dropped");
    }
}
