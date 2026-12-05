//! `RecordingController`: the session FSM of BACKEND-SPEC 4.3; owns `CaptureSession` + engine streams + writers.
//!
//! Lifecycle operations (`start`, `stop`, `keep`, grace, resume) are serialised by one async mutex around the live
//! meeting (`Live`); the 1 s [`RecordingController::tick`] only `try_lock`s it, so it never queues behind a
//! Finishing that is waiting on sidecars. A synchronous mirror (`state` + the live info) answers `snapshot()`,
//! `live_meeting()` and the tray without touching the async lock.
//!
//! The controller never touches Tauri: it emits through [`EventSink`] and calls [`UiHooks`]; capture, engine,
//! microphone and disk probe are injected ([`ControllerDeps`]) so the FSM tests run with scripted fakes.

pub mod capture;
pub mod pipeline;
pub mod processing;
pub mod recovery;
pub mod retranscribe;
pub mod snapshots;
pub mod speakers;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use camino::Utf8PathBuf;
use chrono::{DateTime, Utc};
use mt_capture::activity::Activity;
use mt_capture::auto_end::{AutoEndController, BeginArgs, StopReason};
use mt_capture::echo::EchoCancellation;
use mt_capture::mic::MicSource;
use mt_capture::screen_frames::ScreenFramesProtocol;
use mt_capture::session::{CaptureConfig, StreamKind};
use mt_core::ids::{CallId, MeetingId, SegmentId, SpeakerKey};
use mt_core::index::Index;
use mt_core::ipc::{self, App, PermissionKind, ProblemCode, ProcessingStage, Source};
use mt_core::paths::{AppPaths, SidecarPaths};
use mt_core::problem::{ProblemSet, ProblemVariant};
use mt_core::settings::Settings;
use mt_core::store::MeetingStore;
use mt_core::store::frames::FrameIndex;
use mt_core::store::journal::{ActivePointer, JournalState, ProcessingJournal, RecordingJournal};
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::transcript::{TranscriptLine, filter_range, next_seqs};
use mt_transcribe::engine::Engine;
use parking_lot::RwLock;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use self::capture::{CaptureFactory, SharedCapture};
use self::pipeline::{LiveMeta, Pipeline, PipelineCmd, PipelineContext, PipelineEvent, SharedMeta};
use self::processing::ProcessingRunner;
use crate::Result;
use crate::events::{self, EventSink};
use crate::hooks::{DetectionLink, PermissionView, UiHooks};
use crate::storage::{DiskLevel, disk_level};

pub enum StartArgs {
    Teams { call: ipc::DetectedCall },
    Manual,
    Test,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopCause {
    User,
    Switch,
    Grace,
    DiskFull,
    Quit,
    Fatal(String),
}

/// States of 4.3 (Ready is not a controller state).
#[derive(Clone, Debug, PartialEq)]
pub enum ControllerState {
    Idle,
    Starting,
    Recording {
        meeting_id: MeetingId,
    },
    Grace {
        meeting_id: MeetingId,
        ends_at: DateTime<Utc>,
        reason: StopReason,
    },
    Finishing {
        meeting_id: MeetingId,
        cause: StopCause,
    },
    Processing {
        meeting_id: MeetingId,
        stage: ipc::ProcessingStage,
    },
    Test,
}

impl StopCause {
    /// Stop-cause → `recording://finished` reason mapping of 4.3.
    pub fn reason(&self, grace_reason: Option<StopReason>) -> String {
        match self {
            StopCause::User | StopCause::Switch => "user".to_owned(),
            StopCause::Grace => grace_reason
                .map_or("silence", StopReason::as_str)
                .to_owned(),
            StopCause::DiskFull => "disk_full".to_owned(),
            StopCause::Quit => "quit".to_owned(),
            StopCause::Fatal(_) => "error".to_owned(),
        }
    }
}

/// Prefix of the `meeting.json` note written when a recording was stopped by the call ending. Finalising then
/// moves transcript lines that start after the meeting's end out of the transcript.
pub const CALL_OVER_NOTE: &str = "call ended:";

/// The transcript lines processing moved out of `transcript.jsonl` (echo of the call in the microphone, and what
/// was picked up after the call ended). Unreadable or missing files count as empty.
fn set_aside_lines(dir: &camino::Utf8Path) -> Vec<TranscriptLine> {
    [processing::MIC_ECHO_JSONL, processing::AFTER_CALL_JSONL]
        .iter()
        .filter_map(|name| std::fs::read_to_string(dir.join(name)).ok())
        .flat_map(|text| {
            text.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect::<Vec<TranscriptLine>>()
        })
        .collect()
}

/// How the recorder learned the call might be over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndSignal {
    /// The call detector: Teams released the microphone **and** its call window is gone (or Teams quit), and
    /// that held for `CALL_END_CONFIRM_MS`. The call is over.
    CallEnded,
    /// The audio-only rules (the microphone was released, or both sides were silent). Teams can be muted or
    /// quiet mid-call, so this is a guess and keeps the long grace.
    Guess,
}

/// How long the recording waits before stopping, by how sure the end-of-call signal is.
pub fn grace_for(signal: EndSignal, cfg: &ControllerConfig) -> u64 {
    if signal == EndSignal::CallEnded {
        cfg.grace_call_ended_ms.min(cfg.grace_ms)
    } else {
        cfg.grace_ms
    }
}

/// Timers of the FSM (4.1 constants by default; tests and the integration test scale them).
#[derive(Clone, Debug)]
pub struct ControllerConfig {
    /// Stop grace after a weak signal (long silence).
    pub grace_ms: u64,
    /// Stop grace after a direct end-of-call signal (see [`grace_for`]).
    pub grace_call_ended_ms: u64,
    /// Rejoin-after-finish window.
    pub resume_window_ms: u64,
    /// `.recording.json` heartbeat.
    pub heartbeat_ms: u64,
    /// Free-space check.
    pub disk_check_ms: u64,
    /// A tick gap above this is a sleep.
    pub sleep_gap_ms: u64,
    /// Onboarding test recording cap.
    pub test_recording_ms: u64,
    /// `engine.ensure_ready()` bound (the capture runs meanwhile; its audio is buffered).
    pub engine_ready_timeout_ms: u64,
    /// Period of the background ticker.
    pub tick_ms: u64,
    /// Excluded from screen capture.
    pub own_bundle_id: String,
}

impl Default for ControllerConfig {
    fn default() -> Self {
        use crate::consts::*;
        Self {
            grace_ms: GRACE_MS,
            grace_call_ended_ms: GRACE_CALL_ENDED_MS,
            resume_window_ms: RESUME_WINDOW_MS,
            heartbeat_ms: JOURNAL_HEARTBEAT_MS,
            disk_check_ms: DISK_CHECK_MS,
            sleep_gap_ms: SLEEP_GAP_DETECT_MS,
            test_recording_ms: TEST_RECORDING_MS,
            engine_ready_timeout_ms: SHERPA_READY_TIMEOUT_MS,
            tick_ms: 1_000,
            own_bundle_id: OWN_BUNDLE_ID.to_owned(),
        }
    }
}

/// Builds the transcription engine for the current settings (`None`: not installed).
pub type EngineFactory = Arc<dyn Fn(&Settings) -> Option<Arc<dyn Engine>> + Send + Sync>;
/// A fresh microphone source per recording.
pub type MicFactory = Arc<dyn Fn() -> Box<dyn MicSource> + Send + Sync>;
/// Free bytes on the storage volume (`None` when unknown).
pub type DiskProbe = Arc<dyn Fn(&AppPaths) -> Option<u64> + Send + Sync>;

/// Everything the controller works with; set once with [`RecordingController::configure`].
pub struct ControllerDeps {
    /// Storage root and folders.
    pub paths: Arc<RwLock<AppPaths>>,
    /// Snapshots, names, keep_audio, engine.
    pub settings: Arc<RwLock<Settings>>,
    /// The rw index.
    pub index: Arc<parking_lot::Mutex<Index>>,
    /// Problems raised during a recording.
    pub problems: Arc<parking_lot::Mutex<ProblemSet>>,
    /// Where the helpers live.
    pub sidecars: SidecarPaths,
    /// `AppState.engine`: built lazily by `engine_factory`, swapped by `set_active_engine`.
    pub engine_slot: Arc<RwLock<Option<Arc<dyn Engine>>>>,
    /// Builds the engine when the slot is empty.
    pub engine_factory: EngineFactory,
    /// Starts captures.
    pub capture: Arc<dyn CaptureFactory>,
    /// Microphone per recording.
    pub mic: MicFactory,
    /// TCC state.
    pub permissions: Arc<dyn PermissionView>,
    /// Post-recording processing.
    pub processing: Arc<ProcessingRunner>,
    /// HUD / tray.
    pub hooks: Arc<dyn UiHooks>,
    /// Free-space probe (default `AppPaths::free_bytes`).
    pub disk_probe: Option<DiskProbe>,
}

/// Tray view of the live meeting ([`RecordingController::live_status`]).
#[derive(Clone, Debug, PartialEq)]
pub struct LiveStatus {
    /// The meeting (`test` for the onboarding test).
    pub meeting_id: MeetingId,
    /// Teams or manual.
    pub app: App,
    /// The onboarding test recording.
    pub test: bool,
    /// AX active speaker now.
    pub speaking: Option<String>,
    /// Snapshots kept so far.
    pub frames: u32,
    /// Since the newest snapshot.
    pub last_frame_ago_ms: Option<u64>,
    /// Last two finals `(speaker, text)`, oldest first.
    pub last_lines: Vec<(String, String)>,
}

/// The synchronous mirror of the live meeting.
#[derive(Clone)]
struct LiveInfo {
    meeting_id: MeetingId,
    call_id: Option<CallId>,
    app: App,
    started_at: DateTime<Utc>,
    test: bool,
    meta: SharedMeta,
    cmd: Option<mpsc::Sender<PipelineCmd>>,
}

/// The last finished meeting (resume window).
#[derive(Clone, Debug)]
struct Finished {
    meeting_id: MeetingId,
    call_id: Option<CallId>,
    at: Instant,
}

struct Grace {
    /// When the grace began: for a direct end-of-call signal this is when the call was over.
    started_at: DateTime<Utc>,
    signal: EndSignal,
    deadline: Instant,
    /// The wall-clock end shown to the user. The monotonic `deadline` does not advance while the Mac sleeps
    /// (`Instant` excludes sleep on macOS and Linux), so a wake re-derives it from this.
    ends_at: DateTime<Utc>,
    reason: StopReason,
}

/// The per-meeting context `m` of 4.3.
struct Live {
    meeting_id: MeetingId,
    dir: Option<Utf8PathBuf>,
    started_at: DateTime<Utc>,
    test: bool,
    capture: SharedCapture,
    pipeline: Option<Pipeline>,
    pipe_events: mpsc::Receiver<PipelineEvent>,
    meta: SharedMeta,
    auto_end: AutoEndController,
    auto_end_on: bool,
    journal: Option<RecordingJournal>,
    grace: Option<Grace>,
    last_heartbeat: Instant,
    last_disk_check: Instant,
    disk: DiskLevel,
    last_tick: Instant,
    test_deadline: Option<Instant>,
    snapshots_configured: bool,
    ext_mic: Option<mt_capture::mic_listener::ExternalMicState>,
    activity: Activity,
    /// Keeps the Mac from idle-sleeping while this meeting records; released when `Live` drops.
    _no_idle_sleep: Option<crate::platform::power::SleepAssertion>,
}

/// What `launch` starts from (new meeting or resume).
struct Launch {
    meeting: MeetingJson,
    dir: Option<Utf8PathBuf>,
    t0: Instant,
    lines: Vec<TranscriptLine>,
    frames: FrameIndex,
    source_start_ms: u64,
    journal: Option<RecordingJournal>,
    resumed: bool,
    test: bool,
}

pub struct RecordingController {
    events: Arc<dyn EventSink>,
    state: parking_lot::Mutex<ControllerState>,
    deps: OnceLock<ControllerDeps>,
    cfg: RwLock<ControllerConfig>,
    live: tokio::sync::Mutex<Option<Live>>,
    info: parking_lot::Mutex<Option<LiveInfo>>,
    last_finished: parking_lot::Mutex<Option<Finished>>,
    detection: RwLock<Option<Weak<dyn DetectionLink>>>,
    /// Where calendar events come from (unset: meetings are not linked to the calendar).
    calendar: RwLock<Option<Arc<dyn crate::calendar::CalendarSource>>>,
    levels_subscribers: Arc<AtomicUsize>,
    adopt_pending: AtomicBool,
    ticker: CancellationToken,
}

impl RecordingController {
    pub fn new(events: Arc<dyn EventSink>) -> Self {
        Self {
            events,
            state: parking_lot::Mutex::new(ControllerState::Idle),
            deps: OnceLock::new(),
            cfg: RwLock::new(ControllerConfig::default()),
            live: tokio::sync::Mutex::new(None),
            info: parking_lot::Mutex::new(None),
            last_finished: parking_lot::Mutex::new(None),
            detection: RwLock::new(None),
            calendar: RwLock::new(None),
            levels_subscribers: Arc::new(AtomicUsize::new(0)),
            adopt_pending: AtomicBool::new(false),
            ticker: CancellationToken::new(),
        }
    }

    /// Wires the dependencies (once) and the timers. The processing runner's stage changes are mirrored into
    /// [`ControllerState::Processing`] while no recording is live.
    pub fn configure(self: &Arc<Self>, cfg: ControllerConfig, deps: ControllerDeps) {
        *self.cfg.write() = cfg;
        if self.deps.set(deps).is_err() {
            tracing::warn!("recording controller already configured");
        }
    }

    /// The callback to pass as `ProcessingDeps::on_stage`.
    pub fn stage_callback(self: &Arc<Self>) -> processing::StageCallback {
        let weak = Arc::downgrade(self);
        Arc::new(move |stage| {
            if let Some(c) = weak.upgrade() {
                c.on_processing_stage(stage);
            }
        })
    }

    /// [`RecordingController::start`], then the calendar lookup for the new meeting in the background (the start
    /// never waits for the calendar).
    pub async fn start_and_link(
        self: &Arc<Self>,
        args: StartArgs,
    ) -> Result<ipc::RecordingStartedEvent> {
        let ev = self.start(args).await?;
        let this = Arc::clone(self);
        let meeting_id = ev.meeting_id.clone();
        tokio::spawn(async move {
            this.link_calendar(&meeting_id).await;
        });
        Ok(ev)
    }

    /// Turns on calendar linking.
    pub fn set_calendar_source(&self, source: Arc<dyn crate::calendar::CalendarSource>) {
        *self.calendar.write() = Some(source);
    }

    /// The configured calendar, for callers that need a lookup of their own (the calendar-only preference).
    pub fn calendar_source(&self) -> Option<Arc<dyn crate::calendar::CalendarSource>> {
        self.calendar.read().clone()
    }

    /// The calendar event of a call that starts now, when the calendar can be read and has one.
    pub async fn calendar_match_for(
        &self,
        call: &ipc::DetectedCall,
    ) -> Option<mt_core::calendar::CalendarMatch> {
        let source = self.calendar_source()?;
        let now = Utc::now();
        let margin = chrono::Duration::minutes(crate::calendar::LOOKUP_MARGIN_MIN);
        match source.events(now - margin, now + margin, false).await {
            crate::calendar::CalendarLookup::Events(events) => {
                mt_core::calendar::best_match(&events, now, call.app, call.title.as_deref())
            }
            _ => None,
        }
    }

    /// Looks the live meeting up in the calendar and stores the link: the event, its series and its invitees, and
    /// with a confident match the event's title (unless the user set one). Runs off the recording path: call it
    /// after a start and again when the call's window title changes. Returns the stored confidence.
    pub async fn link_calendar(
        &self,
        meeting_id: &MeetingId,
    ) -> Option<mt_core::calendar::Confidence> {
        use crate::calendar::CalendarLookup;
        let source = self.calendar_source()?;
        let info = self
            .info
            .lock()
            .clone()
            .filter(|i| &i.meeting_id == meeting_id && !i.test)?;
        let (started_at, app, window_title) = {
            let meta = info.meta.lock();
            let m = &meta.meeting;
            // Only a title read from the window is evidence; a calendar or user title is not.
            let observed = (m.title_source == mt_core::store::meeting_json::TitleSource::AxWindow)
                .then(|| m.title.clone())
                .flatten();
            (m.started_at, m.app, observed)
        };
        let margin = chrono::Duration::minutes(crate::calendar::LOOKUP_MARGIN_MIN);
        let events = match source
            .events(started_at - margin, started_at + margin, false)
            .await
        {
            CalendarLookup::Events(e) => e,
            CalendarLookup::Unauthorized(status) => {
                tracing::info!(meeting_id = %meeting_id, %status, "calendar: no access; meeting not linked");
                return None;
            }
            CalendarLookup::Unavailable(why) => {
                tracing::info!(meeting_id = %meeting_id, %why, "calendar: unavailable; meeting not linked");
                return None;
            }
        };
        let Some(found) =
            mt_core::calendar::best_match(&events, started_at, app, window_title.as_deref())
        else {
            tracing::info!(meeting_id = %meeting_id, candidates = events.len(), "calendar: no event for this call");
            return None;
        };
        tracing::info!(
            meeting_id = %meeting_id,
            candidates = events.len(),
            event = %found.event.title,
            confidence = ?found.confidence,
            matched_by = ?found.matched_by,
            "calendar: event matched"
        );
        // The meeting may have ended while the helper ran; only a still-live meeting is updated here.
        let info = self
            .info
            .lock()
            .clone()
            .filter(|i| &i.meeting_id == meeting_id)?;
        let summary = {
            let mut meta = info.meta.lock();
            if !meta
                .meeting
                .apply_calendar(mt_core::calendar::CalendarLink::from(&found))
            {
                return Some(found.confidence);
            }
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json calendar write failed");
            }
            meta.meeting.to_summary(None)
        };
        self.upsert_live_row(&info);
        events::emit_meeting_updated(self.events.as_ref(), &summary);
        Some(found.confidence)
    }

    /// [`RecordingController::link_calendar`] for whatever is being recorded for `call_id`.
    pub async fn link_calendar_for_call(&self, call_id: &CallId) {
        let live = self
            .live_meeting()
            .filter(|(_, id)| id.as_ref() == Some(call_id));
        if let Some((meeting_id, _)) = live {
            self.link_calendar(&meeting_id).await;
        }
    }

    /// Tells the detector about recordings (RecordingStarted / RecordingEnded) and asks it on wake.
    pub fn set_detection_link(&self, link: Weak<dyn DetectionLink>) {
        *self.detection.write() = Some(link);
    }

    /// Spawns the background ticker (`tick` every `ControllerConfig::tick_ms`).
    pub fn start_ticker(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let cancel = self.ticker.clone();
        let period = Duration::from_millis(self.cfg.read().tick_ms.max(10));
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(period);
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = iv.tick() => {
                        let Some(c) = weak.upgrade() else { break };
                        c.tick(Instant::now()).await;
                    }
                }
            }
        });
    }

    /// Stops the background ticker (app exit).
    pub fn shutdown(&self) {
        self.ticker.cancel();
    }

    /// The `recording://levels` subscriber count shared with the pipeline.
    pub fn set_levels_subscribers(&self, n: usize) {
        self.levels_subscribers.store(n, Ordering::Relaxed);
    }

    fn deps(&self) -> Result<&ControllerDeps> {
        self.deps
            .get()
            .ok_or_else(|| crate::Error::Internal("recording controller not configured".into()))
    }

    fn detection_link(&self) -> Option<Arc<dyn DetectionLink>> {
        self.detection.read().as_ref().and_then(Weak::upgrade)
    }

    fn set_state(&self, s: ControllerState) {
        tracing::debug!(state = ?s, "recording state");
        *self.state.lock() = s;
        if let Some(d) = self.deps.get() {
            d.hooks.state_changed();
        }
    }

    fn on_processing_stage(&self, stage: Option<(MeetingId, ProcessingStage)>) {
        let mut st = self.state.lock();
        match (&*st, stage) {
            (
                ControllerState::Idle | ControllerState::Processing { .. },
                Some((meeting_id, stage)),
            ) => {
                *st = ControllerState::Processing { meeting_id, stage };
            }
            (ControllerState::Processing { .. }, None) => *st = ControllerState::Idle,
            _ => return,
        }
        drop(st);
        if let Some(d) = self.deps.get() {
            d.hooks.state_changed();
        }
    }

    fn raise(&self, code: ProblemCode, variant: ProblemVariant, meeting: Option<MeetingId>) {
        let Some(d) = self.deps.get() else { return };
        let ev = d.problems.lock().raise_variant(code, variant, meeting);
        if let Some(ev) = ev {
            events::emit_problem_raised(self.events.as_ref(), &ev);
            d.hooks.problem_raised(&ev, true);
        }
    }

    fn clear_problem(&self, code: ProblemCode) {
        let Some(d) = self.deps.get() else { return };
        let ev = d.problems.lock().clear(code);
        if let Some(ev) = ev {
            events::emit_problem_cleared(self.events.as_ref(), &ev);
            d.hooks.problem_cleared(code);
        }
    }

    // ---------------------------------------------------------------------------------------------------------
    // start
    // ---------------------------------------------------------------------------------------------------------

    pub async fn start(&self, args: StartArgs) -> Result<ipc::RecordingStartedEvent> {
        let deps = self.deps()?;
        let mut guard = self.live.lock().await;
        if guard.is_some() {
            return Err(crate::Error::Recording);
        }
        self.set_state(ControllerState::Starting);
        let r = match args {
            StartArgs::Test => self.begin_test(deps, &mut guard).await,
            StartArgs::Teams { call } => {
                self.begin_new(deps, &mut guard, App::Teams, Some(call))
                    .await
            }
            StartArgs::Manual => self.begin_new(deps, &mut guard, App::Manual, None).await,
        };
        if let Err(e) = &r {
            tracing::error!(error = %e, "recording failed to start");
            self.set_state(ControllerState::Idle);
        }
        r
    }

    async fn begin_new(
        &self,
        deps: &ControllerDeps,
        slot: &mut Option<Live>,
        app: App,
        call: Option<ipc::DetectedCall>,
    ) -> Result<ipc::RecordingStartedEvent> {
        let started_at = Utc::now();
        let t0 = Instant::now();
        let id = MeetingId::new(started_at);
        let paths = deps.paths.read().clone();
        let engine_kind = deps.settings.read().effective_engine();
        let call_id = call.as_ref().map(|c| c.call_id.clone());
        let mut meeting =
            MeetingJson::new(id.clone(), app, started_at, call_id.clone(), engine_kind);
        if let Some(title) = call.as_ref().and_then(|c| c.title.as_deref()) {
            meeting.apply_observed_title(title);
        }
        let dir = MeetingStore::new(paths.clone()).create(&meeting)?;
        let journal =
            RecordingJournal::start(id.clone(), std::process::id(), started_at, app, call_id);
        if let Err(e) = journal
            .write(&dir)
            .map_err(crate::Error::from)
            .and_then(|()| {
                ActivePointer {
                    meeting_id: id.clone(),
                    pid: std::process::id(),
                    started_at,
                }
                .write(&paths)
                .map_err(Into::into)
            })
        {
            remove_new_folder(deps, &id, &dir);
            return Err(e);
        }
        if let Err(e) = deps.index.lock().upsert_meeting(&meeting, &dir, false) {
            tracing::warn!(error = %e, "index: initial upsert failed");
        }
        let frames = FrameIndex::new(id.clone(), started_at.timestamp_millis());
        let launch = Launch {
            meeting,
            dir: Some(dir.clone()),
            t0,
            lines: Vec::new(),
            frames,
            source_start_ms: 0,
            journal: Some(journal),
            resumed: false,
            test: false,
        };
        match self.launch(deps, slot, launch).await {
            Ok(ev) => Ok(ev),
            Err(e) => {
                let _ = RecordingJournal::remove(&dir);
                let _ = ActivePointer::clear(&paths);
                remove_new_folder(deps, &id, &dir);
                Err(e)
            }
        }
    }

    async fn begin_test(
        &self,
        deps: &ControllerDeps,
        slot: &mut Option<Live>,
    ) -> Result<ipc::RecordingStartedEvent> {
        let started_at = Utc::now();
        let id = MeetingId::parse(MeetingId::TEST)?;
        let meeting = MeetingJson::new(
            id,
            App::Manual,
            started_at,
            None,
            deps.settings.read().effective_engine(),
        );
        let launch = Launch {
            meeting,
            dir: None,
            t0: Instant::now(),
            lines: Vec::new(),
            frames: FrameIndex::new(
                MeetingId::parse(MeetingId::TEST)?,
                started_at.timestamp_millis(),
            ),
            source_start_ms: 0,
            journal: None,
            resumed: false,
            test: true,
        };
        self.launch(deps, slot, launch).await
    }

    async fn engine(
        &self,
        deps: &ControllerDeps,
        meeting_id: &MeetingId,
    ) -> Option<Arc<dyn Engine>> {
        let existing = deps.engine_slot.read().clone();
        let engine = match existing {
            Some(e) => e,
            None => {
                let settings = deps.settings.read().clone();
                match (deps.engine_factory)(&settings) {
                    Some(e) => {
                        *deps.engine_slot.write() = Some(e.clone());
                        e
                    }
                    None => {
                        tracing::warn!("no transcription engine installed; transcription skipped");
                        self.raise(
                            ProblemCode::ModelMissing,
                            ProblemVariant::Default,
                            Some(meeting_id.clone()),
                        );
                        return None;
                    }
                }
            }
        };
        // Readiness is not awaited here: the capture starts at once and the pipeline buffers its audio until the
        // engine's streams open (the server can take up to a minute to load its models).
        Some(engine)
    }

    /// Builds the engine a recording would use and loads its models now, so the first meeting after launch does
    /// not wait for them. Uses the same slot and factory as `Self::engine`; raises no problem when there is no
    /// engine (a recording does that).
    pub async fn prewarm_engine(&self) -> Result<()> {
        let deps = self.deps()?;
        let existing = deps.engine_slot.read().clone();
        let engine = match existing {
            Some(e) => e,
            None => {
                let settings = deps.settings.read().clone();
                let Some(e) = (deps.engine_factory)(&settings) else {
                    return Ok(());
                };
                // A recording that started meanwhile may have filled the slot: keep its engine.
                deps.engine_slot.write().get_or_insert(e).clone()
            }
        };
        engine.ensure_ready().await.map_err(crate::Error::from)
    }

    /// Problem variant for an engine that does not become ready: crashed when the models are installed.
    fn engine_unready_variant(deps: &ControllerDeps) -> ProblemVariant {
        if deps.paths.read().model_paths().orukeet_installed() {
            ProblemVariant::EngineCrashed
        } else {
            ProblemVariant::Default
        }
    }

    /// Steps 5–8 of Starting (engine, capture, pipeline, auto-end, events).
    async fn launch(
        &self,
        deps: &ControllerDeps,
        slot: &mut Option<Live>,
        l: Launch,
    ) -> Result<ipc::RecordingStartedEvent> {
        let cfg = self.cfg.read().clone();
        let settings = deps.settings.read().clone();
        let meeting_id = l.meeting.id.clone();
        let started_at = l.meeting.started_at;
        let app = l.meeting.app;
        let call_id = l.meeting.call_id.clone();
        let screen = deps.permissions.screen();
        // A fake mic (MT_FAKE_MIC_WAV: smoke test, CI) reads a wav file and needs no Microphone grant.
        let mic = deps.permissions.microphone() || mt_capture::mic::fake_mic_configured();

        let engine = self.engine(deps, &meeting_id).await;

        let snapshots = match (&l.dir, l.test) {
            (Some(dir), false) if settings.snapshots_enabled && screen => {
                let interval = settings.snapshot_interval_s.as_ms();
                Some(ScreenFramesProtocol::for_meeting(
                    dir.join(mt_core::store::layout::FRAMES_DIR),
                    started_at.timestamp_millis(),
                    interval,
                    mt_core::settings::sensitivity_to_threshold(settings.snapshot_sensitivity),
                    &cfg.own_bundle_id,
                ))
            }
            _ => None,
        };
        let snapshots_configured = snapshots.is_some();
        let names = !l.test && settings.read_speaker_names && deps.permissions.accessibility();
        let system_audio = !l.test && screen;
        let capture_dir = match &l.dir {
            Some(d) => d.clone(),
            None => {
                let tmp = deps
                    .paths
                    .read()
                    .tmp_dir
                    .join(format!("test-{}", mt_core::ids::shortid()));
                std::fs::create_dir_all(&tmp).map_err(|e| mt_core::Error::Io {
                    path: tmp.clone(),
                    source: e,
                })?;
                tmp
            }
        };
        let cap_cfg = CaptureConfig {
            meeting_dir: capture_dir.clone(),
            meeting_id: meeting_id.clone(),
            started_at,
            t0: l.t0,
            sidecars: deps.sidecars.clone(),
            snapshots,
            names,
            mic: (mic || l.test).then(|| (deps.mic)()),
            system_audio,
            keep_mic_wav: settings.keep_audio,
            own_bundle_id: cfg.own_bundle_id.clone(),
            // The onboarding microphone test has no remote side to cancel.
            echo_cancellation: if l.test {
                EchoCancellation::Off
            } else {
                EchoCancellation::from_env()
            },
        };
        let (handle, capture_rx) = deps.capture.start(cap_cfg).await?;
        if l.test {
            // The test recording only borrowed the folder for the capture's frames dir (none are written).
            let _ = std::fs::remove_dir_all(&capture_dir);
        }
        let levels = handle.levels();
        let capture: SharedCapture = Arc::new(tokio::sync::Mutex::new(Some(handle)));

        let (mut mic_seq, mut sys_seq) = next_seqs(&l.lines);
        if let Some(dir) = l.dir.as_ref().filter(|_| l.resumed) {
            // Lines an earlier processing run set aside keep their ids; a resumed recording must not reuse them.
            let (mic, sys) = next_seqs(&set_aside_lines(dir));
            mic_seq = mic_seq.max(mic);
            sys_seq = sys_seq.max(sys);
        }
        let mut meta = LiveMeta::new(l.meeting, l.dir.clone(), l.lines, l.frames);
        meta.streams = ipc::Streams {
            mic: mic || l.test,
            system: system_audio,
            snapshots: snapshots_configured,
            names,
        };
        let meta: SharedMeta = Arc::new(parking_lot::Mutex::new(meta));
        let ctx = PipelineContext {
            events: self.events.clone(),
            hooks: deps.hooks.clone(),
            index: (!l.test).then(|| deps.index.clone()),
            problems: deps.problems.clone(),
            meta: meta.clone(),
            capture: capture.clone(),
            levels: Some(levels),
            levels_subscribers: self.levels_subscribers.clone(),
            engine,
            source_start_ms: l.source_start_ms,
            engine_ready_timeout: Duration::from_millis(cfg.engine_ready_timeout_ms),
            engine_unready_variant: Self::engine_unready_variant(deps),
            next_seqs: (mic_seq, sys_seq),
            write_system_wav: !l.test,
            write_mic_wav: !l.test && settings.keep_audio,
            t0: l.t0,
        };
        let (pipeline, pipe_events) = match Pipeline::start(ctx, capture_rx).await {
            Ok(p) => p,
            Err(e) => {
                if let Some(c) = capture.lock().await.take() {
                    let _ = c.stop().await;
                }
                return Err(e);
            }
        };

        let now = Instant::now();
        let mut auto_end = AutoEndController::new();
        let auto_end_on = !l.test && app == App::Teams;
        if auto_end_on {
            auto_end.begin_session(
                now,
                BeginArgs {
                    reliable: false,
                    external_mic_active: false,
                    mic_active: false,
                    system_active: false,
                },
            );
        }
        let streams = meta.lock().streams;
        *self.info.lock() = Some(LiveInfo {
            meeting_id: meeting_id.clone(),
            call_id: call_id.clone(),
            app,
            started_at,
            test: l.test,
            meta: meta.clone(),
            cmd: pipeline.commands(),
        });
        *slot = Some(Live {
            meeting_id: meeting_id.clone(),
            dir: l.dir,
            started_at,
            test: l.test,
            capture,
            pipeline: Some(pipeline),
            pipe_events,
            meta,
            auto_end,
            auto_end_on,
            journal: l.journal,
            grace: None,
            last_heartbeat: now,
            last_disk_check: now
                .checked_sub(Duration::from_millis(cfg.disk_check_ms))
                .unwrap_or(now),
            disk: DiskLevel::Ok,
            last_tick: now,
            test_deadline: l
                .test
                .then(|| now + Duration::from_millis(cfg.test_recording_ms)),
            snapshots_configured,
            ext_mic: None,
            activity: Activity {
                mic_active: false,
                system_active: false,
            },
            _no_idle_sleep: if l.test {
                None
            } else {
                crate::platform::power::prevent_idle_sleep("Meetings Tracker is recording a meeting")
                    .map_err(|e| tracing::warn!(error = %e, "idle sleep stays allowed during this recording"))
                    .ok()
            },
        });
        let ev = ipc::RecordingStartedEvent {
            meeting_id: meeting_id.clone(),
            started_at,
            app,
            call_id: call_id.clone(),
            streams,
        };
        if l.test {
            self.set_state(ControllerState::Test);
            tracing::info!("test recording started");
            return Ok(ev);
        }
        self.set_state(ControllerState::Recording {
            meeting_id: meeting_id.clone(),
        });
        if l.resumed {
            events::emit_recording_resumed(
                self.events.as_ref(),
                &ipc::RecordingResumedEvent {
                    meeting_id: meeting_id.clone(),
                },
            );
        } else {
            events::emit_recording_started(self.events.as_ref(), &ev);
        }
        deps.hooks.recording_started(&ev);
        if let Some(d) = self.detection_link() {
            d.recording_started(call_id.as_ref());
        }
        tracing::info!(meeting_id = %meeting_id, ?app, resumed = l.resumed, ?streams, "recording started");
        Ok(ev)
    }

    // ---------------------------------------------------------------------------------------------------------
    // stop / grace / keep
    // ---------------------------------------------------------------------------------------------------------

    /// Recording|Grace -> Finishing.
    pub async fn stop(&self, cause: StopCause) -> Result<()> {
        let deps = self.deps()?;
        let mut guard = self.live.lock().await;
        let Some(mut live) = guard.take() else {
            tracing::debug!(?cause, "stop: nothing is recording");
            return Ok(());
        };
        if live.test {
            self.finish_test(live).await;
            return Ok(());
        }
        let grace_reason = live.grace.as_ref().map(|g| g.reason);
        let grace_ends_at = live.grace.as_ref().map(|g| g.ends_at);
        // A grace begun by a direct signal ran after the call was over: the meeting ends where the grace began.
        let call_over_at = live
            .grace
            .as_ref()
            .filter(|g| g.signal == EndSignal::CallEnded)
            .map(|g| g.started_at);
        let id = live.meeting_id.clone();
        tracing::info!(meeting_id = %id, ?cause, reason = %cause.reason(grace_reason), "recording stopping");
        self.set_state(ControllerState::Finishing {
            meeting_id: id.clone(),
            cause: cause.clone(),
        });
        if let (Some(j), Some(dir)) = (live.journal.as_mut(), live.dir.as_ref()) {
            j.state = JournalState::Finishing;
            if let Err(e) = j.write(dir) {
                tracing::warn!(error = %e, "journal write failed");
            }
        }
        // 1. capture
        let handle = live.capture.lock().await.take();
        let stats = match handle {
            Some(h) => match h.stop().await {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::warn!(error = %e, "capture stop failed");
                    None
                }
            },
            None => None,
        };
        // 2. engines + wavs
        let pstats = match live.pipeline.take() {
            Some(p) => p.finish().await.unwrap_or_default(),
            None => Default::default(),
        };
        // 3. meeting.json. A grace that ran out while the Mac slept ends the meeting at the end of the grace, not
        // at the wake hours later (the lid was closed after the call).
        let ended_at = match (&cause, grace_ends_at, call_over_at) {
            (StopCause::Grace, ends, Some(over)) => {
                ends.map_or(over, |e| over.min(e)).max(live.started_at)
            }
            (StopCause::Grace, Some(ends), None) => Utc::now().min(ends.max(live.started_at)),
            _ => Utc::now(),
        };
        let trimmed_tail = matches!(cause, StopCause::Grace) && call_over_at.is_some();
        let duration_ms =
            u64::try_from((ended_at - live.started_at).num_milliseconds()).unwrap_or(0);
        // A call that ended by itself before `min_call_seconds` (a mis-dial, a ring nobody answered, a join left at
        // once) is not kept. Never when the user stopped it, and never a meeting that already has an earlier part.
        let min_ms = u64::from(deps.settings.read().min_call_seconds) * 1000;
        let too_short = matches!(cause, StopCause::Grace)
            && call_over_at.is_some()
            && min_ms > 0
            && duration_ms < min_ms
            && live.meta.lock().meeting.resumed_count == 0;
        if too_short {
            tracing::info!(meeting_id = %id, duration_ms, min_ms, "call shorter than the minimum; recording discarded");
            *self.info.lock() = None;
            events::emit_recording_finished(
                self.events.as_ref(),
                &ipc::RecordingFinishedEvent {
                    meeting_id: id.clone(),
                    ended_at,
                    duration_ms,
                },
            );
            deps.hooks.recording_finished(&id);
            if let Some(d) = self.detection_link() {
                d.recording_ended();
            }
            let cleared = deps.problems.lock().clear_meeting(&id);
            for ev in cleared {
                events::emit_problem_cleared(self.events.as_ref(), &ev);
                deps.hooks.problem_cleared(ev.code);
            }
            if let Some(dir) = &live.dir {
                let paths = deps.paths.read().clone();
                if let Err(e) = ActivePointer::clear(&paths) {
                    tracing::warn!(error = %e, "active pointer clear failed");
                }
                remove_new_folder(deps, &id, dir);
            }
            events::emit_meeting_deleted(
                self.events.as_ref(),
                &ipc::MeetingDeletedEvent {
                    meeting_id: id.clone(),
                },
            );
            *self.last_finished.lock() = None;
            self.set_state(ControllerState::Idle);
            drop(guard);
            return Ok(());
        }
        let (summary, info_call) = {
            let mut meta = live.meta.lock();
            meta.meeting.ended_at = Some(ended_at);
            meta.meeting.duration_ms = duration_ms;
            if let Some(s) = &stats {
                let seen = &mut meta.meeting.streams;
                seen.mic |= s.streams_seen.mic;
                seen.system |= s.streams_seen.system;
                seen.snapshots |= s.streams_seen.snapshots;
                seen.names |= s.streams_seen.names;
            }
            meta.meeting.frame_count = meta.frames.len() as u32;
            let truncated = meta.truncated || pstats.truncated;
            meta.meeting.truncated |= truncated;
            if trimmed_tail {
                meta.meeting
                    .notes
                    .retain(|n| !n.starts_with(CALL_OVER_NOTE));
                meta.meeting.notes.push(format!(
                    "{CALL_OVER_NOTE} what was picked up after it is not part of the meeting"
                ));
            }
            if let StopCause::Fatal(why) = &cause {
                meta.meeting
                    .notes
                    .push(format!("stopped by an error: {why}"));
            }
            if let Err(e) = meta.write_meeting_json() {
                tracing::error!(error = %e, "meeting.json write at finish failed");
            }
            (
                meta.meeting.to_summary(Some(ProcessingStage::Finalising)),
                meta.meeting.call_id.clone(),
            )
        };
        // 4. events
        *self.info.lock() = None;
        events::emit_recording_finished(
            self.events.as_ref(),
            &ipc::RecordingFinishedEvent {
                meeting_id: id.clone(),
                ended_at,
                duration_ms,
            },
        );
        deps.hooks.recording_finished(&id);
        if let Some(d) = self.detection_link() {
            d.recording_ended();
        }
        let cleared = deps.problems.lock().clear_meeting(&id);
        for ev in cleared {
            events::emit_problem_cleared(self.events.as_ref(), &ev);
            deps.hooks.problem_cleared(ev.code);
        }
        // 5. journals → processing
        if let Some(dir) = &live.dir {
            let paths = deps.paths.read().clone();
            if let Err(e) = (ProcessingJournal {
                stage: ProcessingStage::Finalising,
                started_at: Utc::now(),
                attempt: 1,
            })
            .write(dir)
            {
                tracing::error!(error = %e, ".processing.json write failed");
            }
            if let Err(e) = RecordingJournal::remove(dir) {
                tracing::warn!(error = %e, ".recording.json remove failed");
            }
            if let Err(e) = ActivePointer::clear(&paths) {
                tracing::warn!(error = %e, "active pointer clear failed");
            }
            let mut index = deps.index.lock();
            let meeting = live.meta.lock().meeting.clone();
            if let Err(e) = index
                .upsert_meeting(&meeting, dir, false)
                .and_then(|()| index.mark_processing(&id, Some(ProcessingStage::Finalising)))
            {
                tracing::warn!(error = %e, "index: finish upsert failed");
            }
        }
        events::emit_meeting_updated(self.events.as_ref(), &summary);
        *self.last_finished.lock() = Some(Finished {
            meeting_id: id.clone(),
            call_id: info_call,
            at: Instant::now(),
        });
        self.set_state(ControllerState::Idle);
        if cause == StopCause::DiskFull {
            deps.processing.mark_disk_full(&id);
        }
        if cause == StopCause::Quit {
            if let Err(e) = deps.processing.finalise_only(&id).await {
                tracing::error!(error = %e, "finalising at quit failed");
            }
        } else if let Err(e) = deps
            .processing
            .run(id.clone(), ProcessingStage::Finalising, false)
            .await
        {
            tracing::error!(error = %e, "processing could not be queued");
        }
        drop(guard);
        tracing::info!(meeting_id = %id, duration_ms, segments = pstats.segments, "recording finished");
        Ok(())
    }

    async fn finish_test(&self, mut live: Live) {
        if let Some(h) = live.capture.lock().await.take()
            && let Err(e) = h.stop().await
        {
            tracing::warn!(error = %e, "test capture stop failed");
        }
        if let Some(p) = live.pipeline.take()
            && let Err(e) = p.finish().await
        {
            tracing::warn!(error = %e, "test pipeline finish failed");
        }
        let segments: Vec<ipc::Segment> = live
            .meta
            .lock()
            .lines
            .iter()
            .map(TranscriptLine::to_ipc)
            .collect();
        *self.info.lock() = None;
        self.set_state(ControllerState::Idle);
        tracing::info!(segments = segments.len(), "test recording done");
        events::emit_test_done(self.events.as_ref(), &ipc::TestDoneEvent { segments });
    }

    /// Grace -> Recording.
    pub async fn keep(&self) -> Result<()> {
        let mut guard = self.live.lock().await;
        if let Some(live) = guard.as_mut()
            && live.grace.is_some()
        {
            self.cancel_grace(live, false);
        }
        Ok(())
    }

    fn enter_grace(&self, live: &mut Live, reason: StopReason, signal: EndSignal) {
        if live.grace.is_some() || live.test {
            return;
        }
        let grace_ms = grace_for(signal, &self.cfg.read());
        let started_at = Utc::now();
        let ends_at = started_at + chrono::Duration::milliseconds(grace_ms as i64);
        live.grace = Some(Grace {
            started_at,
            signal,
            deadline: Instant::now() + Duration::from_millis(grace_ms),
            ends_at,
            reason,
        });
        if let (Some(j), Some(dir)) = (live.journal.as_mut(), live.dir.as_ref()) {
            j.state = JournalState::Grace;
            if let Err(e) = j.write(dir) {
                tracing::warn!(error = %e, "journal write failed");
            }
        }
        tracing::info!(meeting_id = %live.meeting_id, reason = reason.as_str(), ?signal, grace_ms, %ends_at, "grace started");
        self.set_state(ControllerState::Grace {
            meeting_id: live.meeting_id.clone(),
            ends_at,
            reason,
        });
        if grace_ms == 0 {
            // Stopping at once: there is no countdown to show.
            return;
        }
        events::emit_recording_grace(
            self.events.as_ref(),
            &ipc::RecordingGraceEvent {
                meeting_id: live.meeting_id.clone(),
                ends_at,
            },
        );
        if let Some(d) = self.deps.get() {
            d.hooks.grace_started(&live.meeting_id, ends_at);
        }
    }

    fn cancel_grace(&self, live: &mut Live, rejoined: bool) {
        if live.grace.take().is_none() {
            return;
        }
        live.auto_end.resume_after_keep(Instant::now());
        if let (Some(j), Some(dir)) = (live.journal.as_mut(), live.dir.as_ref()) {
            j.state = JournalState::Recording;
            if let Err(e) = j.write(dir) {
                tracing::warn!(error = %e, "journal write failed");
            }
        }
        if rejoined {
            let mut meta = live.meta.lock();
            meta.meeting.notes.push("rejoined".to_owned());
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json write failed");
            }
        }
        tracing::info!(meeting_id = %live.meeting_id, rejoined, "grace cancelled");
        self.set_state(ControllerState::Recording {
            meeting_id: live.meeting_id.clone(),
        });
        events::emit_recording_grace_cancelled(
            self.events.as_ref(),
            &ipc::RecordingGraceCancelledEvent {
                meeting_id: live.meeting_id.clone(),
            },
        );
        if let Some(d) = self.deps.get() {
            d.hooks.grace_cancelled(&live.meeting_id);
        }
    }

    /// Recording -> Grace (if call matches).
    pub async fn on_call_ended(&self, call_id: &CallId, reason: StopReason) {
        let mut guard = self.live.lock().await;
        let Some(live) = guard.as_mut() else { return };
        let live_call = self.info.lock().as_ref().and_then(|i| i.call_id.clone());
        if live_call.as_ref() == Some(call_id) {
            self.enter_grace(live, reason, EndSignal::CallEnded);
            let stop_now = live
                .grace
                .as_ref()
                .is_some_and(|g| g.deadline <= Instant::now());
            drop(guard);
            if stop_now {
                // No countdown after a definite end: finish now instead of on the next 1 s tick.
                self.tick(Instant::now()).await;
            }
        } else {
            tracing::info!(call_id = %call_id, live_call = ?live_call, "call ended is not the recorded call; ignored");
        }
    }

    /// Grace -> Recording; or Processing/Ready within RESUME_WINDOW -> Recording (resume).
    pub async fn on_call_rejoined(&self, call_id: &CallId) {
        let resumed = self.try_rejoin(call_id).await;
        tracing::info!(call_id = %call_id, resumed, "call rejoined");
    }

    /// [`RecordingController::on_call_rejoined`] reporting whether the rejoin was taken (grace cancelled or the
    /// last meeting resumed). `false` means the detector should treat it as a new call.
    pub async fn try_rejoin(&self, call_id: &CallId) -> bool {
        let Ok(deps) = self.deps() else { return false };
        let last = {
            let mut guard = self.live.lock().await;
            if let Some(rejoined) = self.rejoin_live(&mut guard, call_id) {
                return rejoined;
            }
            match self.resumable(call_id) {
                Some(last) => last,
                None => return false,
            }
        };
        // Cancelling the meeting's processing can take seconds (a diarizer being killed). The live lock is not held
        // meanwhile, so a stop, a start or the ticker are not queued behind it.
        deps.processing.cancel_and_wait(&last.meeting_id).await;
        let mut guard = self.live.lock().await;
        if let Some(rejoined) = self.rejoin_live(&mut guard, call_id) {
            // Something started (or another rejoin resumed this meeting) while processing was being cancelled.
            return rejoined;
        }
        if self
            .resumable(call_id)
            .is_none_or(|l| l.meeting_id != last.meeting_id)
        {
            return false;
        }
        match self.resume(deps, &mut guard, &last.meeting_id).await {
            Ok(()) => {
                *self.last_finished.lock() = None;
                true
            }
            Err(e) => {
                tracing::warn!(meeting_id = %last.meeting_id, error = %e, "resume failed");
                self.set_state(ControllerState::Idle);
                false
            }
        }
    }

    /// The rejoin of a live recording: `Some(true)` when it is (or was in grace for) `call_id`, `Some(false)` for
    /// another live recording, `None` when nothing is live.
    fn rejoin_live(&self, slot: &mut Option<Live>, call_id: &CallId) -> Option<bool> {
        let live = slot.as_mut()?;
        let live_call = self.info.lock().as_ref().and_then(|i| i.call_id.clone());
        if live.grace.is_some() && live_call.as_ref() == Some(call_id) {
            self.cancel_grace(live, true);
            return Some(true);
        }
        Some(live_call.as_ref() == Some(call_id))
    }

    /// The last finished meeting, when it was `call_id` and is still inside the resume window.
    fn resumable(&self, call_id: &CallId) -> Option<Finished> {
        let window = Duration::from_millis(self.cfg.read().resume_window_ms);
        self.last_finished
            .lock()
            .clone()
            .filter(|f| f.call_id.as_ref() == Some(call_id) && f.at.elapsed() < window)
    }

    async fn resume(
        &self,
        deps: &ControllerDeps,
        slot: &mut Option<Live>,
        id: &MeetingId,
    ) -> Result<()> {
        // The caller cancelled the meeting's processing (without holding the live lock); this only makes sure.
        deps.processing.cancel(id);
        self.set_state(ControllerState::Starting);
        let paths = deps.paths.read().clone();
        let store = MeetingStore::new(paths.clone());
        let loaded = store.open(id)?;
        let mut meeting = loaded.meeting;
        meeting.ended_at = None;
        meeting.resumed_count = meeting.resumed_count.saturating_add(1);
        // The call came back, so the previous stop no longer says where the meeting ends; left in place, the note
        // would make finalising drop what the resumed part adds after that point.
        meeting.notes.retain(|n| !n.starts_with(CALL_OVER_NOTE));
        meeting
            .notes
            .push(format!("resumed at {}", Utc::now().to_rfc3339()));
        meeting.write(&loaded.dir)?;
        let _ = ProcessingJournal::remove(&loaded.dir);
        let started_at = meeting.started_at;
        let journal = RecordingJournal::start(
            id.clone(),
            std::process::id(),
            started_at,
            meeting.app,
            meeting.call_id.clone(),
        );
        journal.write(&loaded.dir)?;
        ActivePointer {
            meeting_id: id.clone(),
            pid: std::process::id(),
            started_at,
        }
        .write(&paths)?;
        {
            let mut index = deps.index.lock();
            if let Err(e) = index
                .upsert_meeting(&meeting, &loaded.dir, false)
                .and_then(|()| index.mark_processing(id, None))
            {
                tracing::warn!(error = %e, "index: resume upsert failed");
            }
        }
        // The resumed part's offsets start after everything already on disk: normally the wall-clock gap since
        // `started_at` is larger, but a capture clock that ran ahead of the wall (a burst after a stall, or a clock
        // change) must not let new segments land before old ones.
        let wall_gap = (Utc::now() - started_at).to_std().unwrap_or_default();
        let last_end_ms = loaded
            .lines
            .iter()
            .map(|l| l.offset_ms.saturating_add(l.duration_ms))
            .chain(loaded.frames.frames.iter().map(|f| f.offset_ms))
            .max()
            .map_or(0, |ms| ms.saturating_add(1));
        let gap = wall_gap.max(Duration::from_millis(last_end_ms));
        let t0 = Instant::now().checked_sub(gap).unwrap_or_else(Instant::now);
        let offset = t0.elapsed().as_millis() as u64;
        let launch = Launch {
            meeting,
            dir: Some(loaded.dir.clone()),
            t0,
            lines: loaded.lines,
            frames: loaded.frames,
            source_start_ms: offset,
            journal: Some(journal),
            resumed: true,
            test: false,
        };
        tracing::info!(meeting_id = %id, offset_ms = offset, "resuming meeting");
        self.launch(deps, slot, launch).await.map(|_| ())
    }

    // ---------------------------------------------------------------------------------------------------------
    // queries
    // ---------------------------------------------------------------------------------------------------------

    pub fn snapshot(&self) -> ipc::RecordingState {
        let st = self.state();
        let info = self.info.lock().clone();
        let (streams, health) = info
            .as_ref()
            .map(|i| {
                let meta = i.meta.lock();
                (meta.streams, meta.health_status.clone())
            })
            .unwrap_or_default();
        let mut out = ipc::RecordingState {
            state: ipc::RecordingStateKind::Idle,
            call: None,
            meeting_id: None,
            started_at: None,
            grace_ends_at: None,
            streams,
            problem: None,
            health,
        };
        match st {
            ControllerState::Idle | ControllerState::Starting => {}
            ControllerState::Recording { meeting_id } => {
                out.state = ipc::RecordingStateKind::Recording;
                out.meeting_id = Some(meeting_id);
                out.started_at = info.map(|i| i.started_at);
            }
            ControllerState::Test => {
                out.state = ipc::RecordingStateKind::Recording;
                out.meeting_id = info.as_ref().map(|i| i.meeting_id.clone());
                out.started_at = info.map(|i| i.started_at);
            }
            ControllerState::Grace {
                meeting_id,
                ends_at,
                ..
            } => {
                out.state = ipc::RecordingStateKind::Grace;
                out.meeting_id = Some(meeting_id);
                out.started_at = info.map(|i| i.started_at);
                out.grace_ends_at = Some(ends_at);
            }
            ControllerState::Finishing { meeting_id, .. }
            | ControllerState::Processing { meeting_id, .. } => {
                out.state = ipc::RecordingStateKind::Processing;
                out.meeting_id = Some(meeting_id);
            }
        }
        out
    }

    /// Low disk (3.6): stops the snapshots helper, or restarts it once space is back. Audio is untouched.
    pub async fn set_snapshots_paused(&self, paused: bool) {
        let guard = self.live.lock().await;
        let Some(live) = guard.as_ref() else { return };
        let mut capture = live.capture.lock().await;
        let Some(c) = capture.as_mut() else { return };
        let r = if paused {
            c.pause_snapshots().await
        } else {
            c.resume_stream(StreamKind::Snapshots).await
        };
        match r {
            Ok(()) => tracing::info!(
                paused,
                "snapshots {}",
                if paused {
                    "paused for low disk"
                } else {
                    "resumed"
                }
            ),
            Err(e) => tracing::warn!(paused, error = %e, "snapshots pause/resume failed"),
        }
    }

    /// Permission re-granted.
    pub async fn resume_stream(&self, kind: StreamKind) {
        let guard = self.live.lock().await;
        let Some(live) = guard.as_ref() else { return };
        if let Some(c) = live.capture.lock().await.as_mut()
            && let Err(e) = c.resume_stream(kind).await
        {
            tracing::warn!(?kind, error = %e, "resume_stream failed");
            return;
        }
        let source = match kind {
            StreamKind::Mic => Some(Source::Mic),
            StreamKind::System => Some(Source::System),
            _ => None,
        };
        if let (Some(source), Some(cmd)) = (
            source,
            self.info.lock().as_ref().and_then(|i| i.cmd.clone()),
        ) && cmd.try_send(PipelineCmd::OpenStream(source)).is_err()
        {
            tracing::warn!(?source, "pipeline busy; engine stream not reopened");
        }
    }

    /// `permission://changed` while recording (BACKEND-SPEC 3.5).
    pub async fn on_permission_changed(&self, ev: &ipc::PermissionChangedEvent) {
        let (meeting_id, snapshots) = {
            let guard = self.live.lock().await;
            match guard.as_ref() {
                Some(l) if !l.test => (l.meeting_id.clone(), l.snapshots_configured),
                _ => return,
            }
        };
        let meta = self.info.lock().as_ref().map(|i| i.meta.clone());
        match (ev.kind, ev.granted) {
            (PermissionKind::Screen, false) => {
                if let Some(m) = &meta {
                    let mut m = m.lock();
                    m.streams.system = false;
                    m.streams.snapshots = false;
                }
                self.raise(
                    ProblemCode::ScreenRevoked,
                    ProblemVariant::Default,
                    Some(meeting_id),
                );
            }
            (PermissionKind::Screen, true) if !ev.needs_relaunch => {
                self.resume_stream(StreamKind::System).await;
                if snapshots {
                    self.resume_stream(StreamKind::Snapshots).await;
                }
                self.clear_problem(ProblemCode::ScreenRevoked);
            }
            (PermissionKind::Microphone, false) => {
                if let Some(m) = &meta {
                    m.lock().streams.mic = false;
                }
                self.raise(
                    ProblemCode::MicRevoked,
                    ProblemVariant::Default,
                    Some(meeting_id),
                );
            }
            (PermissionKind::Microphone, true) => {
                self.resume_stream(StreamKind::Mic).await;
                self.clear_problem(ProblemCode::MicRevoked);
            }
            _ => {}
        }
        if let Some(d) = self.deps.get() {
            d.hooks.state_changed();
        }
    }

    /// UI-SPEC row 13.
    pub async fn on_sleep_wake(&self, slept_for: Duration) {
        let evidence = self.detection_link().is_none_or(|d| d.episode_evidence());
        let mut guard = self.live.lock().await;
        let Some(live) = guard.as_mut() else { return };
        if live.test {
            return;
        }
        tracing::info!(meeting_id = %live.meeting_id, slept_ms = slept_for.as_millis() as u64, evidence, "wake from sleep");
        if let Some(g) = live.grace.as_mut() {
            // The monotonic deadline stood still during the sleep: the grace ends when the wall clock says so.
            let left = (g.ends_at - Utc::now()).to_std().unwrap_or_default();
            let now = Instant::now();
            g.deadline = g.deadline.min(now + left);
            if g.deadline <= now {
                // The next tick finishes the meeting; nothing to re-prime.
                tracing::info!(meeting_id = %live.meeting_id, "grace ran out during sleep");
                return;
            }
        }
        if !evidence {
            self.enter_grace(live, StopReason::Silence, EndSignal::Guess);
            return;
        }
        {
            let mut meta = live.meta.lock();
            meta.meeting.notes.push(format!(
                "asleep for {}",
                mt_core::time::format_mm_ss(slept_for.as_millis() as u64)
            ));
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json write failed");
            }
        }
        let mut kinds = vec![StreamKind::System];
        if live.snapshots_configured {
            kinds.push(StreamKind::Snapshots);
        }
        if let Some(c) = live.capture.lock().await.as_mut() {
            for k in kinds {
                if let Err(e) = c.resume_stream(k).await {
                    tracing::warn!(kind = ?k, error = %e, "re-prime after wake failed");
                }
            }
        }
        if let Some(cmd) = self.info.lock().as_ref().and_then(|i| i.cmd.clone()) {
            let _ = cmd.try_send(PipelineCmd::Slept(slept_for));
            for s in [Source::Mic, Source::System] {
                let _ = cmd.try_send(PipelineCmd::OpenStream(s));
            }
        }
    }

    pub fn recent_segments(&self, n: usize) -> Vec<ipc::Segment> {
        let Some(info) = self.info.lock().clone() else {
            return Vec::new();
        };
        let meta = info.meta.lock();
        let start = meta.lines.len().saturating_sub(n);
        meta.lines[start..]
            .iter()
            .map(TranscriptLine::to_ipc)
            .collect()
    }

    /// The live meeting's lines in `[from, to)` (`get_transcript` without a disk race); `None` when `id` is not live.
    pub fn live_transcript(
        &self,
        id: &MeetingId,
        from_ms: Option<u64>,
        to_ms: Option<u64>,
    ) -> Option<Vec<ipc::Segment>> {
        let info = self.info.lock().clone().filter(|i| &i.meeting_id == id)?;
        let meta = info.meta.lock();
        let mut lines: Vec<&TranscriptLine> = filter_range(&meta.lines, from_ms, to_ms);
        lines.sort_by_key(|l| (l.offset_ms, l.id.as_str().to_owned()));
        Some(lines.into_iter().map(TranscriptLine::to_ipc).collect())
    }

    /// The live meeting's detail (speakers from the in-memory table); `None` when `id` is not live.
    pub fn live_detail(&self, id: &MeetingId) -> Option<ipc::MeetingDetail> {
        let info = self
            .info
            .lock()
            .clone()
            .filter(|i| &i.meeting_id == id && !i.test)?;
        let meta = info.meta.lock();
        let dir = meta.dir.clone()?;
        Some(ipc::MeetingDetail {
            summary: meta.meeting.to_summary(None),
            speakers: meta.speakers_ipc(),
            folder_path: dir.to_string(),
            has_audio: mt_core::store::has_audio(&dir),
            health: meta.meeting.health.report(),
            audio: mt_core::kept_audio::detail_block(&dir, None),
            has_backup: false,
            calendar: meta.meeting.calendar.clone(),
            series_meetings: 0,
        })
    }

    /// The live meeting.json (title, roster) for suggestions; `None` when `id` is not live.
    pub fn live_meeting_json(
        &self,
        id: &MeetingId,
    ) -> Option<(MeetingJson, mt_core::store::speakers::SpeakerTable)> {
        let info = self.info.lock().clone().filter(|i| &i.meeting_id == id)?;
        let meta = info.meta.lock();
        Some((meta.meeting.clone(), meta.speakers.clone()))
    }

    /// Renames on the live meeting through the pipeline (the writer is reopened after the rewrite). `None` when
    /// `id` is not the live meeting.
    pub async fn rename_live(
        &self,
        id: &MeetingId,
        key: &SpeakerKey,
        name: &str,
        segment_ids: &[SegmentId],
    ) -> Option<Result<(Vec<ipc::Speaker>, Vec<ipc::Relabel>)>> {
        let cmd = self
            .info
            .lock()
            .clone()
            .filter(|i| &i.meeting_id == id && !i.test)?
            .cmd?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = cmd
            .send(PipelineCmd::Rename {
                key: key.clone(),
                name: name.to_owned(),
                segment_ids: segment_ids.to_vec(),
                reply: tx,
            })
            .await;
        if sent.is_err() {
            return Some(Err(crate::Error::Busy("the recording is finishing".into())));
        }
        Some(match rx.await {
            Ok(r) => r,
            Err(_) => Err(crate::Error::Busy("the recording is finishing".into())),
        })
    }

    /// Sets a user title on the live meeting; `None` when `id` is not live.
    pub fn set_live_title(
        &self,
        id: &MeetingId,
        title: Option<String>,
    ) -> Option<Result<ipc::MeetingSummary>> {
        let info = self
            .info
            .lock()
            .clone()
            .filter(|i| &i.meeting_id == id && !i.test)?;
        let mut meta = info.meta.lock();
        meta.meeting.title = title
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|t| !t.is_empty());
        meta.meeting.title_source = mt_core::store::meeting_json::TitleSource::User;
        Some(
            meta.write_meeting_json()
                .map(|()| meta.meeting.to_summary(None)),
        )
    }

    /// Puts the live meeting in a group by the user's hand; `None` when `id` is not live.
    pub fn set_live_group(
        &self,
        id: &MeetingId,
        group_id: Option<String>,
    ) -> Option<Result<ipc::MeetingSummary>> {
        let info = self
            .info
            .lock()
            .clone()
            .filter(|i| &i.meeting_id == id && !i.test)?;
        let mut meta = info.meta.lock();
        meta.meeting.group_id = group_id;
        meta.meeting.group_source = mt_core::groups::GroupSource::User;
        Some(
            meta.write_meeting_json()
                .map(|()| meta.meeting.to_summary(None)),
        )
    }

    /// Releases the live meeting from `group_id` when that group is deleted. Returns whether it was in it.
    pub fn release_live_group(&self, group_id: &str) -> bool {
        let Some(info) = self.info.lock().clone().filter(|i| !i.test) else {
            return false;
        };
        let mut meta = info.meta.lock();
        if meta.meeting.group_id.as_deref() != Some(group_id) {
            return false;
        }
        meta.meeting.group_id = None;
        meta.meeting.group_source = mt_core::groups::GroupSource::None;
        if let Err(e) = meta.write_meeting_json() {
            tracing::warn!(error = %e, "live meeting.json not written after its group was deleted");
        }
        true
    }

    /// What the tray's status block shows about the live meeting (`None` while idle).
    pub fn live_status(&self) -> Option<LiveStatus> {
        let info = self.info.lock().clone()?;
        let meta = info.meta.lock();
        let now_ms = u64::try_from((Utc::now() - info.started_at).num_milliseconds()).unwrap_or(0);
        let start = meta.lines.len().saturating_sub(2);
        Some(LiveStatus {
            meeting_id: info.meeting_id.clone(),
            app: info.app,
            test: info.test,
            speaking: meta.resolver.name_at(now_ms).map(str::to_owned),
            frames: meta.frames.len() as u32,
            last_frame_ago_ms: meta
                .frames
                .frames
                .iter()
                .map(|f| f.offset_ms)
                .max()
                .map(|o| now_ms.saturating_sub(o)),
            last_lines: meta.lines[start..]
                .iter()
                .map(|l| (meta.speakers.display_name(&l.speaker_key), l.text.clone()))
                .collect(),
        })
    }

    /// The live meeting, its folder and how far into it we are now, for a mark (`None` while idle or during the
    /// test recording).
    pub fn live_position(&self) -> Option<(MeetingId, u64)> {
        let info = self.info.lock().clone().filter(|i| !i.test)?;
        let now_ms = u64::try_from((Utc::now() - info.started_at).num_milliseconds()).unwrap_or(0);
        Some((info.meeting_id.clone(), now_ms))
    }

    /// The live meeting and its call (`None` while idle or during the test recording).
    pub fn live_meeting(&self) -> Option<(MeetingId, Option<CallId>)> {
        self.info
            .lock()
            .as_ref()
            .filter(|i| !i.test)
            .map(|i| (i.meeting_id.clone(), i.call_id.clone()))
    }

    /// Detector `CallTitleUpdated` for the recorded call: observed title (unless the user set one).
    pub fn on_call_title(&self, call_id: &CallId, title: &str, participant_count: Option<u32>) {
        let Some(info) = self.info.lock().clone() else {
            return;
        };
        if info.call_id.as_ref() != Some(call_id) {
            return;
        }
        let summary = {
            let mut meta = info.meta.lock();
            if !meta.meeting.apply_observed_title(title) {
                return;
            }
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json title write failed");
            }
            meta.meeting.to_summary(None)
        };
        tracing::debug!(call_id = %call_id, ?participant_count, "live title updated");
        self.upsert_live_row(&info);
        events::emit_meeting_updated(self.events.as_ref(), &summary);
    }

    fn upsert_live_row(&self, info: &LiveInfo) {
        let Some(d) = self.deps.get() else { return };
        let (meeting, dir) = {
            let m = info.meta.lock();
            (m.meeting.clone(), m.dir.clone())
        };
        if let Some(dir) = dir
            && let Err(e) = d.index.lock().upsert_meeting(&meeting, &dir, false)
        {
            tracing::warn!(error = %e, "index: live upsert failed");
        }
    }

    /// Manual recording + a call starts: the recording takes the call's app and title.
    pub fn adopt_call(&self, call: &ipc::DetectedCall) {
        let summary = {
            let mut guard = self.info.lock();
            let Some(info) = guard.as_mut().filter(|i| !i.test && i.call_id.is_none()) else {
                return;
            };
            info.call_id = Some(call.call_id.clone());
            info.app = call.app;
            let mut meta = info.meta.lock();
            meta.meeting.app = call.app;
            meta.meeting.call_id = Some(call.call_id.clone());
            if let Some(t) = &call.title {
                meta.meeting.apply_observed_title(t);
            }
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json write failed");
            }
            meta.meeting.to_summary(None)
        };
        self.adopt_pending.store(true, Ordering::SeqCst);
        if let Some(info) = self.info.lock().clone() {
            self.upsert_live_row(&info);
        }
        tracing::info!(call_id = %call.call_id, "manual recording adopted a call");
        events::emit_meeting_updated(self.events.as_ref(), &summary);
    }

    /// The 1 s tick: grace expiry, journal heartbeat, disk check, sleep-gap detection.
    pub async fn tick(&self, now: Instant) {
        let Ok(deps) = self.deps() else { return };
        let Ok(mut guard) = self.live.try_lock() else {
            return;
        };
        let Some(live) = guard.as_mut() else { return };
        let cfg = self.cfg.read().clone();
        let gap = now.saturating_duration_since(live.last_tick);
        live.last_tick = now;
        let mut stop: Option<StopCause> = None;
        let mut grace_reason: Option<StopReason> = None;
        let mut restart_stream: Option<StreamKind> = None;

        while let Ok(ev) = live.pipe_events.try_recv() {
            match ev {
                PipelineEvent::DiskFull => stop = Some(StopCause::DiskFull),
                PipelineEvent::StreamLost(source) => {
                    tracing::warn!(meeting_id = %live.meeting_id, ?source, "stream lost for the rest of the meeting");
                }
                PipelineEvent::RestartStream(kind) => restart_stream = Some(kind),
                PipelineEvent::Activity(a) => {
                    live.activity = a;
                    if live.auto_end_on {
                        grace_reason = grace_reason.or(live.auto_end.handle_audio_activity(now, a));
                    }
                }
                PipelineEvent::ExternalMic(s) => {
                    if live.auto_end_on {
                        grace_reason = grace_reason.or(live.auto_end.handle_external_mic_state(
                            now,
                            s.reliable,
                            s.external_active,
                        ));
                    }
                    live.ext_mic = Some(s);
                }
            }
        }
        if self.adopt_pending.swap(false, Ordering::SeqCst) && !live.auto_end_on && !live.test {
            live.auto_end_on = true;
            let (reliable, external) = live
                .ext_mic
                .as_ref()
                .map_or((false, false), |s| (s.reliable, s.external_active));
            grace_reason = grace_reason.or(live.auto_end.begin_session(
                now,
                BeginArgs {
                    reliable,
                    external_mic_active: external,
                    mic_active: live.activity.mic_active,
                    system_active: live.activity.system_active,
                },
            ));
        }

        let mut wake: Option<Duration> = None;
        let mut snapshots_paused: Option<bool> = None;
        if live.test {
            if live.test_deadline.is_some_and(|d| now >= d) {
                stop = Some(StopCause::User);
            }
        } else {
            if live.auto_end_on && live.grace.is_none() {
                grace_reason = grace_reason.or(live.auto_end.tick(now));
            }
            if let Some(r) = grace_reason
                && live.grace.is_none()
            {
                self.enter_grace(live, r, EndSignal::Guess);
            }
            if live.grace.as_ref().is_some_and(|g| now >= g.deadline) && stop.is_none() {
                stop = Some(StopCause::Grace);
            }
            if now.saturating_duration_since(live.last_heartbeat)
                >= Duration::from_millis(cfg.heartbeat_ms)
            {
                live.last_heartbeat = now;
                self.heartbeat(live);
            }
            if now.saturating_duration_since(live.last_disk_check)
                >= Duration::from_millis(cfg.disk_check_ms)
            {
                live.last_disk_check = now;
                let paths = deps.paths.read().clone();
                let free = match &deps.disk_probe {
                    Some(p) => p(&paths),
                    None => paths.free_bytes().ok(),
                };
                if let Some(free) = free {
                    let level = disk_level(free, live.disk);
                    if level != live.disk {
                        tracing::warn!(free, ?level, "disk level changed");
                        if let Some(cmd) = self.info.lock().as_ref().and_then(|i| i.cmd.clone()) {
                            let _ = cmd.try_send(PipelineCmd::Disk {
                                low: level != DiskLevel::Ok,
                                full: level == DiskLevel::Full,
                            });
                        }
                    }
                    match (live.disk, level) {
                        (_, DiskLevel::Full) => stop = stop.or(Some(StopCause::DiskFull)),
                        (DiskLevel::Ok, DiskLevel::Low) => {
                            // 3.6: snapshots pause (after the live lock is released, below); audio continues.
                            snapshots_paused = Some(true);
                            self.raise(
                                ProblemCode::DiskLow,
                                ProblemVariant::Default,
                                Some(live.meeting_id.clone()),
                            );
                        }
                        (DiskLevel::Low | DiskLevel::Full, DiskLevel::Ok) => {
                            snapshots_paused = Some(false);
                            self.clear_problem(ProblemCode::DiskLow)
                        }
                        _ => {}
                    }
                    live.disk = level;
                }
            }
            if gap > Duration::from_millis(cfg.sleep_gap_ms) {
                wake = Some(gap);
            }
        }
        drop(guard);
        if let Some(cause) = stop {
            if let Err(e) = self.stop(cause).await {
                tracing::error!(error = %e, "stop from tick failed");
            }
            return;
        }
        if let Some(paused) = snapshots_paused {
            self.set_snapshots_paused(paused).await;
        }
        if let Some(kind) = restart_stream {
            self.resume_stream(kind).await;
        }
        if let Some(gap) = wake {
            self.on_sleep_wake(gap).await;
        }
    }

    fn heartbeat(&self, live: &mut Live) {
        let (Some(j), Some(dir)) = (live.journal.as_mut(), live.dir.as_ref()) else {
            return;
        };
        let info = self.info.lock().clone();
        {
            let meta = live.meta.lock();
            j.last_heartbeat = Utc::now();
            j.last_segment_offset_ms = meta.last_segment_end_ms;
            j.system_wav_bytes = meta.system_wav_bytes;
            j.mic_wav_bytes = meta.mic_wav_bytes;
            j.streams = meta.meeting.streams;
        }
        if let Some(i) = info {
            j.app = i.app;
            j.call_id = i.call_id;
        }
        if let Err(e) = j.write_heartbeat(dir) {
            tracing::warn!(error = %e, "journal heartbeat failed");
        }
    }

    pub fn state(&self) -> ControllerState {
        self.state.lock().clone()
    }

    pub fn is_idle(&self) -> bool {
        matches!(
            *self.state.lock(),
            ControllerState::Idle | ControllerState::Processing { .. }
        )
    }

    /// Waits for background processing to drain (tests, quit).
    pub async fn wait_processing_idle(&self) {
        if let Some(d) = self.deps.get() {
            d.processing.wait_idle().await;
        }
    }
}

/// Starting failed for a brand-new meeting: drop its skeleton folder and index row.
fn remove_new_folder(deps: &ControllerDeps, id: &MeetingId, dir: &camino::Utf8Path) {
    if let Err(e) = std::fs::remove_dir_all(dir) {
        tracing::warn!(%dir, error = %e, "could not remove the folder of a failed start");
    }
    if let Err(e) = deps.index.lock().delete_meeting(id) {
        tracing::debug!(error = %e, "index row of a failed start");
    }
}

#[cfg(test)]
mod tests;
