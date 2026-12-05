//! `ProcessingRunner`: finalising → diarizing → indexing with `.processing.json`, retries (BACKEND-SPEC 4.3).
//!
//! Jobs run one at a time in FIFO order on a background task (one job per meeting: queuing a meeting that is
//! already queued replaces its job). Every stage first writes `.processing.json{stage, attempt}` so a crash resumes
//! at that stage on the next launch; a stage whose attempt count reached [`crate::consts::PROCESSING_MAX_ATTEMPTS`]
//! is skipped and noted in meeting.json (a diarizer that crashes the app can never block indexing). Cancellation
//! (resume within the resume window) takes effect at the next stage boundary.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chrono::Utc;
use futures::future::BoxFuture;
use mt_core::health::FindingCode;
use mt_core::ids::MeetingId;
use mt_core::index::Index;
use mt_core::ipc::{self, ProblemCode, ProcessingStage};
use mt_core::kept_audio::{AudioEncoder, AudioStream};
use mt_core::paths::AppPaths;
use mt_core::problem::ProblemSet;
use mt_core::settings::Settings;
use mt_core::store::journal::ProcessingJournal;
use mt_core::store::layout::AUDIO_DIR;
use mt_core::store::meeting_json::DiarizationStatus;
use mt_core::store::transcript::{rewrite_transcript, sort_lines};
use mt_core::store::{LoadedMeeting, MeetingStore};
use mt_transcribe::attribution::{drop_non_person_speakers, tidy_attribution};
use mt_transcribe::diarize::{DiarizeOutcome, Diarizer};
use mt_transcribe::engine::Engine;
use mt_transcribe::merge::{
    MergeOptions, cap_speaker_clusters, merge_clusters, mic_echo_lines, prune_unused_speakers,
    reconcile_ax_names,
};
use parking_lot::{Mutex, RwLock};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::events::{self, EventSink};
use crate::hooks::UiHooks;

/// Mic lines set aside as echo of the system audio (one JSON line each, same shape as `transcript.jsonl`).
pub const MIC_ECHO_JSONL: &str = "transcript.echo.jsonl";
/// Transcript lines that began after the call was over.
pub const AFTER_CALL_JSONL: &str = "transcript.after-call.jsonl";
/// A line may begin this long after the recorded end and still belong to the call (clock and chunking slack).
pub const AFTER_CALL_SLACK_MS: u64 = 1_000;

/// Whether a line starting at `offset_ms` began after a call that ended at `end_ms`.
pub fn starts_after_call(offset_ms: u64, end_ms: u64) -> bool {
    offset_ms > end_ms + AFTER_CALL_SLACK_MS
}

fn note_sole_speaker(notes: &mut Vec<String>, name: &str) {
    notes.retain(|n| !n.starts_with("speakers:"));
    notes.push(format!(
        "speakers: all Teams audio is attributed to {name}, the only participant Teams showed speaking"
    ));
}

/// Voice clusters as the diarizer returned them, kept next to the transcript (`{threshold, clusters:[{start_ms,
/// end_ms, speaker}]}`): the only record of what the clustering did once the audio is deleted.
pub const DIARIZATION_JSON: &str = "diarization.json";

/// Removes window labels that were read as people ("Shared content view") from the roster and from the speakers.
/// Their lines become unnamed, for the clusters and [`tidy_speakers`] to place. Returns whether any line changed.
fn drop_non_people(loaded: &mut LoadedMeeting) -> bool {
    loaded
        .meeting
        .roster
        .retain(|n| !mt_core::store::speakers::is_non_person_name(n));
    let (moved, labels) = drop_non_person_speakers(&mut loaded.lines, &mut loaded.speakers);
    if moved > 0 {
        tracing::info!(meeting_id = %loaded.id, moved, ?labels, "window labels removed from the speakers");
    }
    prune_unused_speakers(&loaded.lines, &mut loaded.speakers);
    moved > 0
}

/// The speaker rules that need the whole meeting ([`tidy_attribution`]): the one-remote-person rule, short unnamed
/// stretches inside one person's turn, one record for the leftovers, removal of unused records. `clusters_ran`
/// says whether voice clusters were applied first. Returns whether any line changed.
fn tidy_speakers(loaded: &mut LoadedMeeting, clusters_ran: bool) -> bool {
    loaded
        .meeting
        .roster
        .retain(|n| !mt_core::store::speakers::is_non_person_name(n));
    let roster = loaded.meeting.roster.clone();
    let report = tidy_attribution(
        &mut loaded.lines,
        &mut loaded.speakers,
        &roster,
        clusters_ran,
    );
    if let Some(name) = &report.sole {
        note_sole_speaker(&mut loaded.meeting.notes, name);
    }
    if report != Default::default() {
        tracing::info!(meeting_id = %loaded.id, ?report, clusters_ran, "speakers tidied");
    }
    report.changed_lines()
}

/// Minimum system audio for diarization (BACKEND-SPEC 4.3 "system.wav duration ≥ 20 s").
pub const DIARIZE_MIN_WAV_MS: u64 = 20_000;
/// `meeting://processing{progress}` is emitted at most this often.
const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(500);

/// The diarizer as the runner sees it (the app uses [`Diarizer`]; tests script clusters).
pub trait DiarizeBackend: Send + Sync + 'static {
    /// Binary and models present.
    fn available(&self) -> bool;
    /// Runs on a 16 kHz mono wav; progress in 0..=1 goes to `progress`.
    fn run<'a>(
        &'a self,
        wav: &'a camino::Utf8Path,
        progress: mpsc::Sender<f32>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, mt_transcribe::Result<DiarizeOutcome>>;
}

impl DiarizeBackend for Diarizer {
    fn available(&self) -> bool {
        Diarizer::available(self)
    }

    fn run<'a>(
        &'a self,
        wav: &'a camino::Utf8Path,
        progress: mpsc::Sender<f32>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, mt_transcribe::Result<DiarizeOutcome>> {
        Box::pin(Diarizer::run(self, wav, progress, cancel))
    }
}

/// Called with `Some((meeting, stage))` when a stage starts and `None` when the runner goes idle.
pub type StageCallback = Arc<dyn Fn(Option<(MeetingId, ProcessingStage)>) + Send + Sync>;

/// What the runner needs; set once with [`ProcessingRunner::configure`].
pub struct ProcessingDeps {
    /// Meeting folders.
    pub paths: Arc<RwLock<AppPaths>>,
    /// `diarize`, `keep_audio`.
    pub settings: Arc<RwLock<Settings>>,
    /// The rw index.
    pub index: Arc<Mutex<Index>>,
    /// `diarization_failed`.
    pub problems: Arc<Mutex<ProblemSet>>,
    /// `meeting://processing|speakers_updated|ready`, `storage://changed`.
    pub events: Arc<dyn EventSink>,
    /// HUD C.
    pub hooks: Arc<dyn UiHooks>,
    /// The diarizer.
    pub diarizer: Arc<dyn DiarizeBackend>,
    /// Reads the text off snapshots (`recording::snapshots`).
    pub frame_text: Arc<dyn super::snapshots::FrameTextBackend>,
    /// Stage changes (the controller mirrors them into `ControllerState::Processing`).
    pub on_stage: Option<StageCallback>,
    /// Compresses kept audio when processing ends; `None` leaves it as WAV.
    pub encoder: Option<Arc<dyn AudioEncoder>>,
    /// The transcription engine for "Transcribe Again"; `None` when re-transcription is not wired.
    pub engine: Option<EngineProvider>,
    /// Vocabulary pass, people, auto-export and the meeting-ended hook; `None` in tests that do not need them.
    pub extras: Option<Arc<crate::extras::Extras>>,
}

/// Hands out the transcription engine (`None`: model not installed).
pub type EngineProvider = Arc<dyn Fn() -> Option<Arc<dyn Engine>> + Send + Sync>;

pub struct ProcessingRunner {
    inner: Arc<RunnerInner>,
}

struct RunnerInner {
    queue: Mutex<VecDeque<ProcessingJob>>,
    deps: OnceLock<ProcessingDeps>,
    worker: Mutex<bool>,
    running: Mutex<Option<(MeetingId, CancellationToken)>>,
    idle: Notify,
    disk_full: Mutex<HashSet<MeetingId>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessingJob {
    pub meeting_id: MeetingId,
    pub from: ProcessingStage,
    /// `rerun_diarization`
    pub force: bool,
    pub attempt: u32,
}

/// What to do with a stage given its attempt count (`attempt ≥ 3` ⇒ skip and note it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageDecision {
    Run,
    Skip,
}

impl ProcessingRunner {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RunnerInner {
                queue: Mutex::new(VecDeque::new()),
                deps: OnceLock::new(),
                worker: Mutex::new(false),
                running: Mutex::new(None),
                idle: Notify::new(),
                disk_full: Mutex::new(HashSet::new()),
            }),
        }
    }

    /// Wires the runner. A second call is ignored (logged).
    pub fn configure(&self, deps: ProcessingDeps) {
        if self.inner.deps.set(deps).is_err() {
            tracing::warn!("processing: already configured");
        }
    }

    /// Queues (FIFO, one job per meeting) and runs in a background task.
    pub async fn run(
        &self,
        meeting_id: MeetingId,
        from: ProcessingStage,
        force: bool,
    ) -> crate::Result<()> {
        self.enqueue(ProcessingJob {
            meeting_id,
            from,
            force,
            attempt: 1,
        })
    }

    /// Queues a job with an explicit attempt count (recovery: `attempt + 1`).
    pub fn enqueue(&self, job: ProcessingJob) -> crate::Result<()> {
        if self.inner.deps.get().is_none() {
            return Err(crate::Error::Internal(
                "processing runner not configured".into(),
            ));
        }
        {
            let mut q = self.inner.queue.lock();
            q.retain(|j| j.meeting_id != job.meeting_id);
            tracing::info!(meeting_id = %job.meeting_id, from = ?job.from, force = job.force, attempt = job.attempt, "processing queued");
            q.push_back(job);
        }
        let mut worker = self.inner.worker.lock();
        if !*worker {
            *worker = true;
            let inner = Arc::clone(&self.inner);
            tokio::spawn(async move { inner.work().await });
        }
        Ok(())
    }

    /// Cancels at the next stage boundary (resume within RESUME_WINDOW).
    pub fn cancel(&self, meeting_id: &MeetingId) -> bool {
        let mut found = false;
        {
            let mut q = self.inner.queue.lock();
            let before = q.len();
            q.retain(|j| &j.meeting_id != meeting_id);
            found |= q.len() != before;
        }
        if let Some((id, token)) = self.inner.running.lock().as_ref()
            && id == meeting_id
        {
            token.cancel();
            found = true;
        }
        if found {
            tracing::info!(meeting_id = %meeting_id, "processing cancelled");
        }
        found
    }

    /// [`ProcessingRunner::cancel`], then waits until the job is no longer running.
    pub async fn cancel_and_wait(&self, meeting_id: &MeetingId) -> bool {
        let found = self.cancel(meeting_id);
        loop {
            let notified = self.inner.idle.notified();
            if !self.is_running(meeting_id) {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_millis(200), notified).await;
        }
        found
    }

    /// Whether `meeting_id` is the job being processed right now.
    pub fn is_running(&self, meeting_id: &MeetingId) -> bool {
        self.inner
            .running
            .lock()
            .as_ref()
            .is_some_and(|(id, _)| id == meeting_id)
    }

    /// The meeting and stage being processed, if any (for `get_recording_state` when no recording is live).
    pub fn busy(&self) -> bool {
        *self.inner.worker.lock()
    }

    /// Waits until the queue is empty and nothing runs (tests, quit).
    pub async fn wait_idle(&self) {
        loop {
            let notified = self.inner.idle.notified();
            if !*self.inner.worker.lock() {
                return;
            }
            let _ = tokio::time::timeout(Duration::from_millis(200), notified).await;
        }
    }

    /// Remembers that `meeting_id` stopped on a full disk (HUD C "Saved what fit").
    pub fn mark_disk_full(&self, meeting_id: &MeetingId) {
        self.inner.disk_full.lock().insert(meeting_id.clone());
    }

    /// App exit: runs `finalising` now and leaves `.processing.json{diarizing}` so the next launch continues.
    pub async fn finalise_only(&self, meeting_id: &MeetingId) -> crate::Result<()> {
        let deps = self.inner.deps()?;
        let ctx = StageCtx::new(deps, meeting_id.clone(), false, CancellationToken::new());
        ctx.journal(ProcessingStage::Finalising, 1)?;
        ctx.finalise()?;
        ctx.journal(ProcessingStage::Diarizing, 1)?;
        if let Err(e) = deps
            .index
            .lock()
            .mark_processing(meeting_id, Some(ProcessingStage::Diarizing))
        {
            tracing::warn!(error = %e, "index: mark_processing failed");
        }
        Ok(())
    }
}

impl RunnerInner {
    fn deps(&self) -> crate::Result<&ProcessingDeps> {
        self.deps
            .get()
            .ok_or_else(|| crate::Error::Internal("processing runner not configured".into()))
    }

    async fn work(self: Arc<Self>) {
        loop {
            let job = {
                let mut q = self.queue.lock();
                match q.pop_front() {
                    Some(j) => j,
                    None => {
                        // Under the queue lock so a concurrent `enqueue` either sees the worker or spawns one.
                        *self.worker.lock() = false;
                        drop(q);
                        if let Some(cb) = self.deps.get().and_then(|d| d.on_stage.clone()) {
                            cb(None);
                        }
                        self.idle.notify_waiters();
                        return;
                    }
                }
            };
            let token = CancellationToken::new();
            *self.running.lock() = Some((job.meeting_id.clone(), token.clone()));
            let id = job.meeting_id.clone();
            match self.process(&job, token).await {
                Ok(true) => tracing::info!(meeting_id = %id, "processing done"),
                Ok(false) => tracing::info!(meeting_id = %id, "processing stopped (cancelled)"),
                Err(e) => tracing::error!(meeting_id = %id, error = %e, "processing failed"),
            }
            *self.running.lock() = None;
            self.idle.notify_waiters();
        }
    }

    /// Runs the stages of `job`. `Ok(false)` when cancelled.
    async fn process(&self, job: &ProcessingJob, cancel: CancellationToken) -> crate::Result<bool> {
        let deps = self.deps()?;
        let ctx = StageCtx::new(deps, job.meeting_id.clone(), job.force, cancel);
        let mut stage = job.from;
        let mut attempt = job.attempt.max(1);
        loop {
            if ctx.cancel.is_cancelled() {
                return Ok(false);
            }
            ctx.journal(stage, attempt)?;
            if let Err(e) = deps
                .index
                .lock()
                .mark_processing(&job.meeting_id, Some(stage))
            {
                tracing::debug!(error = %e, "index: mark_processing (row may not exist yet)");
            }
            events::emit_meeting_processing(
                deps.events.as_ref(),
                &ipc::MeetingProcessingEvent {
                    meeting_id: job.meeting_id.clone(),
                    stage,
                    progress: None,
                },
            );
            if let Some(cb) = &deps.on_stage {
                cb(Some((job.meeting_id.clone(), stage)));
            }
            tracing::info!(meeting_id = %job.meeting_id, ?stage, attempt, "processing stage");
            match stage_decision(attempt) {
                StageDecision::Skip => ctx.skip(stage, attempt)?,
                StageDecision::Run => match stage {
                    ProcessingStage::Transcribing => ctx.transcribe().await?,
                    ProcessingStage::Finalising => ctx.finalise()?,
                    ProcessingStage::Diarizing => ctx.diarize().await?,
                    ProcessingStage::Indexing => {
                        let disk_full = self.disk_full.lock().remove(&job.meeting_id);
                        ctx.read_snapshots().await;
                        ctx.index(disk_full)?;
                    }
                },
            }
            match next_stage(stage) {
                Some(next) => {
                    stage = next;
                    attempt = 1;
                }
                None => return Ok(true),
            }
        }
    }
}

impl Default for ProcessingRunner {
    fn default() -> Self {
        Self::new()
    }
}

/// One job's stage implementations.
struct StageCtx<'a> {
    deps: &'a ProcessingDeps,
    id: MeetingId,
    store: MeetingStore,
    force: bool,
    cancel: CancellationToken,
}

impl<'a> StageCtx<'a> {
    fn new(
        deps: &'a ProcessingDeps,
        id: MeetingId,
        force: bool,
        cancel: CancellationToken,
    ) -> Self {
        let paths = deps.paths.read().clone();
        Self {
            deps,
            id,
            store: MeetingStore::new(paths),
            force,
            cancel,
        }
    }

    fn dir(&self) -> camino::Utf8PathBuf {
        self.store.meeting_dir(&self.id)
    }

    fn journal(&self, stage: ProcessingStage, attempt: u32) -> crate::Result<()> {
        ProcessingJournal {
            stage,
            started_at: Utc::now(),
            attempt,
        }
        .write(&self.dir())?;
        Ok(())
    }

    fn open(&self) -> crate::Result<LoadedMeeting> {
        Ok(self.store.open(&self.id)?)
    }

    fn save(&self, loaded: &mut LoadedMeeting) -> crate::Result<()> {
        let stats = loaded.stats();
        let dir = loaded.dir.clone();
        self.store
            .save_meeting_json(&dir, &mut loaded.meeting, &loaded.speakers, &stats)?;
        Ok(())
    }

    fn skip(&self, stage: ProcessingStage, attempt: u32) -> crate::Result<()> {
        tracing::warn!(meeting_id = %self.id, ?stage, attempt, "processing stage skipped after repeated failures");
        let mut loaded = self.open()?;
        loaded.meeting.notes.push(
            format!("{stage:?} skipped after {} failed attempts", attempt - 1).to_lowercase(),
        );
        if stage == ProcessingStage::Diarizing {
            loaded.meeting.diarization.status = DiarizationStatus::Failed;
            self.tidy_without_clusters(&mut loaded)?;
        }
        self.save(&mut loaded)
    }

    /// The speaker rules for a meeting that got no voice clusters (diarization off, skipped or failed).
    fn tidy_without_clusters(&self, loaded: &mut LoadedMeeting) -> crate::Result<()> {
        if tidy_speakers(loaded, false) {
            rewrite_transcript(&loaded.dir, &loaded.lines)?;
        }
        Ok(())
    }

    /// Moves mic lines that are the other side's voice (speakers, no headphones) out of the transcript into
    /// `transcript.echo.jsonl` in the meeting folder. Nothing is discarded: the file keeps every moved line.
    fn set_aside_mic_echo(&self, loaded: &mut LoadedMeeting) -> crate::Result<()> {
        let echo = mic_echo_lines(&loaded.lines);
        if echo.is_empty() {
            return Ok(());
        }
        let (moved, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut loaded.lines)
            .into_iter()
            .partition(|l| echo.contains(&l.id));
        let mut out = String::new();
        for l in &moved {
            out.push_str(
                &serde_json::to_string(l).map_err(|e| crate::Error::Internal(e.to_string()))?,
            );
            out.push('\n');
        }
        use std::io::Write as _;
        let path = loaded.dir.join(MIC_ECHO_JSONL);
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(out.as_bytes()))?;
        loaded.lines = kept;
        rewrite_transcript(&loaded.dir, &loaded.lines)?;
        tracing::info!(meeting_id = %self.id, moved = moved.len(), "mic echo of system audio set aside");
        loaded.meeting.notes.retain(|n| !n.starts_with("mic echo:"));
        loaded.meeting.notes.push(format!(
            "mic echo: {} microphone segments repeated the other side's audio and were moved to {MIC_ECHO_JSONL}",
            moved.len()
        ));
        Ok(())
    }

    /// After a recording stopped because the call ended, the meeting ends where the call did; the few seconds the
    /// microphone kept running are not part of it. Lines that start after the end move to
    /// `transcript.after-call.jsonl` (kept, not shown).
    fn set_aside_after_call(&self, loaded: &mut LoadedMeeting) -> crate::Result<()> {
        let stopped_by_call_end = loaded
            .meeting
            .notes
            .iter()
            .any(|n| n.starts_with(super::CALL_OVER_NOTE));
        let end_ms = loaded.meeting.duration_ms;
        if !stopped_by_call_end || end_ms == 0 || loaded.meeting.ended_at.is_none() {
            return Ok(());
        }
        let (moved, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut loaded.lines)
            .into_iter()
            .partition(|l| starts_after_call(l.offset_ms, end_ms));
        if moved.is_empty() {
            loaded.lines = kept;
            return Ok(());
        }
        let mut out = String::new();
        for l in &moved {
            out.push_str(
                &serde_json::to_string(l).map_err(|e| crate::Error::Internal(e.to_string()))?,
            );
            out.push('\n');
        }
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(loaded.dir.join(AFTER_CALL_JSONL))
            .and_then(|mut f| f.write_all(out.as_bytes()))?;
        loaded.lines = kept;
        rewrite_transcript(&loaded.dir, &loaded.lines)?;
        tracing::info!(meeting_id = %self.id, moved = moved.len(), "lines after the call ended set aside");
        Ok(())
    }

    /// transcript.md, mic.wav (unless keep_audio), participants, index rows.
    fn finalise(&self) -> crate::Result<()> {
        // The vocabulary pass runs first, so transcript.md and the index below are built from corrected text. A
        // failure here costs the corrections, not the meeting.
        if let Some(extras) = &self.deps.extras
            && let Err(e) = extras.apply_vocabulary(&self.id)
        {
            tracing::warn!(meeting_id = %self.id, error = %e, "vocabulary pass failed");
        }
        let mut loaded = self.open()?;
        let sorted = loaded
            .lines
            .windows(2)
            .all(|p| (p[0].offset_ms, p[0].source as u8) <= (p[1].offset_ms, p[1].source as u8));
        if loaded.torn_tail || !sorted {
            sort_lines(&mut loaded.lines);
            rewrite_transcript(&loaded.dir, &loaded.lines)?;
        }
        self.set_aside_after_call(&mut loaded)?;
        self.set_aside_mic_echo(&mut loaded)?;
        // The rules that need the whole meeting run in the diarizing stage, after the voice clusters (or once it
        // is known there are none). Here only what is never a person goes.
        if drop_non_people(&mut loaded) {
            rewrite_transcript(&loaded.dir, &loaded.lines)?;
        }
        // After a crash meeting.json can lag frames.json (frames are saved as they arrive); the folder is the truth.
        loaded.meeting.frame_count = u32::try_from(loaded.frames.len()).unwrap_or(u32::MAX);
        self.save(&mut loaded)?;
        // `save` re-derives the participants the rules look at, so file the meeting after it.
        if crate::groups::apply_rules_to(&mut loaded.meeting, self.store.paths()) {
            loaded.meeting.write(&loaded.dir)?;
        }
        self.store.render_markdown(&loaded)?;
        if !self.keeps_audio(&loaded) {
            remove_file_logged(&loaded.dir.join(AUDIO_DIR).join("mic.wav"));
        }
        let mut index = self.deps.index.lock();
        index.upsert_meeting(&loaded.meeting, &loaded.dir, false)?;
        index.replace_segments(&self.id, &loaded.lines, &loaded.speakers)?;
        index.replace_frames(&self.id, &loaded.frames)?;
        index.set_folder_bytes(&self.id, mt_core::store::dir_size(&loaded.dir))?;
        Ok(())
    }

    async fn diarize(&self) -> crate::Result<()> {
        let mut loaded = self.open()?;
        let wav = loaded.dir.join(AUDIO_DIR).join("system.wav");
        // A re-run on an older meeting starts from the kept file.
        if let Err(e) = mt_core::kept_audio::ensure_working_wav(&loaded.dir, AudioStream::System) {
            tracing::warn!(meeting_id = %self.id, error = %e, "kept system audio could not be decoded");
        }
        let enabled = self.force || self.deps.settings.read().diarize;
        let wav_ms = mt_core::audio::wav_duration_ms(&wav).unwrap_or(0);
        let skip_reason = if !enabled {
            Some("diarization is turned off".to_owned())
        } else if !loaded.meeting.streams.system && wav_ms == 0 {
            Some("no system audio was recorded".to_owned())
        } else if wav_ms < DIARIZE_MIN_WAV_MS {
            Some(format!("{} s of system audio is too short", wav_ms / 1000))
        } else if !self.deps.diarizer.available() {
            Some("the diarization models are not installed".to_owned())
        } else {
            None
        };
        if let Some(reason) = skip_reason {
            tracing::info!(meeting_id = %self.id, %reason, "diarization skipped");
            loaded.meeting.diarization.status = DiarizationStatus::Skipped;
            // Missing models are a setup fault worth reporting; "off" and "too short" are not.
            if enabled && !self.deps.diarizer.available() && wav_ms >= DIARIZE_MIN_WAV_MS {
                let at = loaded.meeting.duration_ms;
                loaded.meeting.health.add_after_call(
                    FindingCode::DiarizationFailed,
                    at,
                    Some(reason.clone()),
                );
            }
            loaded
                .meeting
                .notes
                .push(format!("diarization skipped: {reason}"));
            self.tidy_without_clusters(&mut loaded)?;
            return self.save(&mut loaded);
        }

        let (ptx, mut prx) = mpsc::channel::<f32>(16);
        let events = self.deps.events.clone();
        let id = self.id.clone();
        let forward = tokio::spawn(async move {
            let mut last: Option<std::time::Instant> = None;
            while let Some(p) = prx.recv().await {
                if last.is_some_and(|t| t.elapsed() < PROGRESS_MIN_INTERVAL) {
                    continue;
                }
                last = Some(std::time::Instant::now());
                events::emit_meeting_processing(
                    events.as_ref(),
                    &ipc::MeetingProcessingEvent {
                        meeting_id: id.clone(),
                        stage: ProcessingStage::Diarizing,
                        progress: Some(p.clamp(0.0, 1.0)),
                    },
                );
            }
        });
        let outcome = self
            .deps
            .diarizer
            .run(&wav, ptx, self.cancel.child_token())
            .await;
        let _ = forward.await;
        let outcome = match outcome {
            Ok(o) => o,
            Err(mt_transcribe::Error::Cancelled) => return Err(crate::Error::Cancelled),
            Err(e) => {
                tracing::warn!(meeting_id = %self.id, error = %e, "diarization failed");
                return self.diarization_failed(loaded, &e.to_string());
            }
        };
        if outcome.clusters.is_empty() {
            if outcome.exit_code != 0 || outcome.timed_out {
                let why = if outcome.timed_out {
                    "timed out".to_owned()
                } else {
                    format!("exit {}: {}", outcome.exit_code, outcome.stderr_tail.trim())
                };
                return self.diarization_failed(loaded, &why);
            }
            loaded.meeting.diarization.status = DiarizationStatus::Skipped;
            loaded.meeting.notes.push(format!(
                "diarization skipped: {}",
                outcome.stderr_tail.trim()
            ));
            self.tidy_without_clusters(&mut loaded)?;
            return self.save(&mut loaded);
        }

        let before: Vec<_> = loaded
            .lines
            .iter()
            .map(|l| (l.id.clone(), l.speaker_key.clone()))
            .collect();
        write_diarization_json(&loaded.dir, &outcome.clusters);
        let clusters = cap_speaker_clusters(outcome.clusters, crate::consts::MAX_SPEAKER_COUNT);
        let merged = merge_clusters(
            &loaded.lines,
            &clusters,
            &mut loaded.speakers,
            &MergeOptions::default(),
        );
        let mut lines = merged.lines;
        reconcile_ax_names(&mut lines, &mut loaded.speakers);
        loaded.lines = lines;
        tidy_speakers(&mut loaded, true);
        let mut lines = std::mem::take(&mut loaded.lines);
        // Speaker assignments the user made by hand win over what diarization just decided.
        match mt_core::store::edits::read_edits(&loaded.dir).and_then(|records| {
            mt_core::store::edits::replay(
                &mut lines,
                &mut loaded.speakers,
                &records,
                mt_core::store::edits::ReplayOptions::AFTER_DIARIZATION,
            )
        }) {
            Ok(stats) if stats.changed() => {
                tracing::info!(meeting_id = %self.id, ?stats, "hand-made edits replayed after diarization");
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(meeting_id = %self.id, error = %e, "edit replay failed"),
        }
        prune_unused_speakers(&lines, &mut loaded.speakers);
        for l in &mut lines {
            l.speaker = Some(loaded.speakers.display_name(&l.speaker_key));
        }
        let relabels: Vec<ipc::Relabel> = lines
            .iter()
            .zip(before.iter())
            .filter(|(l, (id, key))| &l.id == id && &l.speaker_key != key)
            .map(|(l, _)| ipc::Relabel {
                segment_id: l.id.clone(),
                speaker_key: l.speaker_key.clone(),
            })
            .collect();
        sort_lines(&mut lines);
        rewrite_transcript(&loaded.dir, &lines)?;
        loaded.lines = lines;
        loaded.meeting.diarization.status = DiarizationStatus::Done;
        loaded
            .meeting
            .health
            .clear_after_call(FindingCode::DiarizationFailed);
        loaded.meeting.diarization.clusters = merged.clusters_used;
        loaded.meeting.diarization.ran_at = Some(Utc::now());
        loaded.meeting.diarization.elapsed_ms = Some(outcome.elapsed.as_millis() as u64);
        self.save(&mut loaded)?;
        self.store.render_markdown(&loaded)?;
        let stats = loaded.stats();
        events::emit_meeting_speakers_updated(
            self.deps.events.as_ref(),
            &ipc::MeetingSpeakersUpdatedEvent {
                meeting_id: self.id.clone(),
                speakers: loaded.speakers.to_ipc(&stats),
                relabels,
            },
        );
        Ok(())
    }

    /// Whether this meeting's audio outlives processing: the retention setting says so, or the meeting already
    /// has kept audio (a re-run must not delete what the user kept).
    fn keeps_audio(&self, loaded: &LoadedMeeting) -> bool {
        let block = loaded.meeting.audio.as_ref();
        self.deps.settings.read().audio_retention.keeps_audio()
            || block.is_some_and(|a| a.pinned || !a.files.is_empty())
            || loaded.meeting.health.needs_audio_kept()
    }

    /// End of processing: compress the WAVs to the kept format, or delete them when audio is not kept.
    fn keep_or_remove_audio(&self, loaded: &mut LoadedMeeting) -> crate::Result<()> {
        if !self.keeps_audio(loaded) {
            for f in ["system.wav", "mic.wav"] {
                remove_file_logged(&loaded.dir.join(AUDIO_DIR).join(f));
            }
            return Ok(());
        }
        // Live transcription that could not be recovered leaves the audio as the only record. With retention off
        // it stays as WAV, outside the kept-audio block, so the retention sweep never removes it.
        if !self.deps.settings.read().audio_retention.keeps_audio()
            && loaded
                .meeting
                .audio
                .as_ref()
                .is_none_or(|a| !a.pinned && a.files.is_empty())
        {
            return Ok(());
        }
        let Some(encoder) = &self.deps.encoder else {
            tracing::info!(meeting_id = %self.id, "no audio encoder; audio stays as WAV");
            return Ok(());
        };
        let failures = mt_core::kept_audio::compress_meeting(
            &loaded.dir,
            &mut loaded.meeting,
            encoder.as_ref(),
        )?;
        for f in &failures {
            tracing::warn!(meeting_id = %self.id, failure = %f, "audio left as WAV");
        }
        loaded.meeting.notes.retain(|n| !n.starts_with("audio:"));
        if !failures.is_empty() {
            loaded.meeting.notes.push(format!(
                "audio: not compressed, kept as WAV ({})",
                failures.join("; ")
            ));
        }
        self.save(loaded)
    }

    /// "Transcribe Again": runs the kept audio of both sides through the engine and replaces the transcript.
    /// Names from the call and renames are carried over; speaker detection (the next stages) labels the rest.
    async fn transcribe(&self) -> crate::Result<()> {
        let mut loaded = self.open()?;
        let engine = self
            .deps
            .engine
            .as_ref()
            .and_then(|provide| provide())
            .ok_or_else(|| crate::Error::Internal("the speech model is not installed".into()))?;
        let mut sources = Vec::new();
        for (stream, source) in [
            (AudioStream::System, ipc::Source::System),
            (AudioStream::Mic, ipc::Source::Mic),
        ] {
            if mt_core::kept_audio::ensure_working_wav(&loaded.dir, stream)? {
                sources.push((source, loaded.dir.join(AUDIO_DIR).join(stream.wav_name())));
            }
        }
        if sources.is_empty() {
            return Err(crate::Error::Internal(
                "this meeting has no audio to transcribe".into(),
            ));
        }
        let mut lines = Vec::new();
        let n = sources.len() as f32;
        for (i, (source, wav)) in sources.iter().enumerate() {
            let events = self.deps.events.clone();
            let id = self.id.clone();
            let last = Mutex::new(None::<std::time::Instant>);
            let progress = move |p: f32| {
                let mut last = last.lock();
                if last.is_some_and(|t| t.elapsed() < PROGRESS_MIN_INTERVAL) {
                    return;
                }
                *last = Some(std::time::Instant::now());
                events::emit_meeting_processing(
                    events.as_ref(),
                    &ipc::MeetingProcessingEvent {
                        meeting_id: id.clone(),
                        stage: ProcessingStage::Transcribing,
                        progress: Some(((i as f32 + p) / n).clamp(0.0, 1.0)),
                    },
                );
            };
            let mut got = super::retranscribe::transcribe_wav(
                engine.as_ref(),
                *source,
                wav,
                &self.cancel,
                &progress,
            )
            .await?;
            lines.append(&mut got);
        }
        if lines.is_empty() && !loaded.lines.is_empty() {
            return Err(crate::Error::Internal(
                "the new pass produced no text; the transcript was left as it was".into(),
            ));
        }
        sort_lines(&mut lines);
        super::retranscribe::carry_over_labels(&loaded.lines, &mut lines, &mut loaded.speakers);
        rewrite_transcript(&loaded.dir, &lines)?;
        loaded.lines = lines;
        // The side files belong to the old wording; finalising writes them again from the new lines.
        for f in [MIC_ECHO_JSONL, AFTER_CALL_JSONL] {
            remove_file_logged(&loaded.dir.join(f));
        }
        loaded.meeting.notes.retain(|n| !n.starts_with("mic echo:"));
        loaded.meeting.notes.push(format!(
            "transcribed again {}",
            Utc::now().format("%Y-%m-%d %H:%M UTC")
        ));
        self.save(&mut loaded)
    }

    fn diarization_failed(&self, mut loaded: LoadedMeeting, why: &str) -> crate::Result<()> {
        loaded.meeting.diarization.status = DiarizationStatus::Failed;
        let at = loaded.meeting.duration_ms;
        loaded.meeting.health.add_after_call(
            FindingCode::DiarizationFailed,
            at,
            Some(why.to_owned()),
        );
        loaded
            .meeting
            .notes
            .push(format!("diarization failed: {why}"));
        self.tidy_without_clusters(&mut loaded)?;
        self.save(&mut loaded)?;
        let ev = self
            .deps
            .problems
            .lock()
            .raise(ProblemCode::DiarizationFailed, Some(self.id.clone()));
        if let Some(ev) = ev {
            events::emit_problem_raised(self.deps.events.as_ref(), &ev);
            self.deps.hooks.problem_raised(&ev, false);
        }
        Ok(())
    }

    /// Reads the text off the meeting's snapshots and, when the setting allows, drops the repeated ones
    /// (`recording::snapshots`). Never fails the stage: without the helper the frames stay as captured.
    async fn read_snapshots(&self) {
        use super::snapshots::{PassOptions, tidy_frames};
        let dir = self.dir();
        let mut frames = match mt_core::store::frames::FrameIndex::load(&dir) {
            Ok(f) if !f.is_empty() => f,
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(meeting_id = %self.id, error = %e, "snapshot pass skipped: frames.json unreadable");
                return;
            }
        };
        let needs_text = frames.frames.iter().any(|f| f.ocr_words.is_none());
        let mut reader = None;
        if needs_text && self.deps.frame_text.available() {
            match self.deps.frame_text.open().await {
                Ok(r) => reader = Some(r),
                Err(e) => tracing::warn!(error = %e, "snapshot text reader did not start"),
            }
        }
        let opts = PassOptions {
            drop_repeats: self.deps.settings.read().snapshot_drop_repeats,
            dry_run: false,
        };
        let before = frames.len();
        let stats = tidy_frames(&dir, &mut frames, reader.as_mut(), opts, &self.cancel).await;
        if let Some(r) = reader {
            r.close().await;
        }
        tracing::info!(meeting_id = %self.id, ?stats, before, after = frames.len(), "snapshot pass");
        if stats.dropped > 0 {
            let saved = self.open().and_then(|mut loaded| {
                loaded.meeting.frame_count = u32::try_from(loaded.frames.len()).unwrap_or(u32::MAX);
                self.save(&mut loaded)
            });
            if let Err(e) = saved {
                tracing::warn!(meeting_id = %self.id, error = %e, "meeting.json frame count not updated");
            }
        }
    }

    /// transcript.md, index rows, audio cleanup, journal removal, `meeting://ready`.
    fn index(&self, disk_full: bool) -> crate::Result<()> {
        let mut loaded = self.open()?;
        // Diarization may have changed who was in the meeting: file it again (a choice by hand stays).
        if crate::groups::apply_rules_to(&mut loaded.meeting, self.store.paths()) {
            loaded.meeting.write(&loaded.dir)?;
        }
        self.store.render_markdown(&loaded)?;
        self.keep_or_remove_audio(&mut loaded)?;
        ProcessingJournal::remove(&loaded.dir)?;
        {
            let mut index = self.deps.index.lock();
            index.upsert_meeting(&loaded.meeting, &loaded.dir, false)?;
            index.replace_segments(&self.id, &loaded.lines, &loaded.speakers)?;
            index.replace_frames(&self.id, &loaded.frames)?;
            index.set_folder_bytes(&self.id, mt_core::store::dir_size(&loaded.dir))?;
            index.mark_processing(&self.id, None)?;
        }
        let summary = loaded.meeting.to_summary(None);
        events::emit_meeting_ready(
            self.deps.events.as_ref(),
            &ipc::MeetingReadyEvent {
                meeting_id: self.id.clone(),
                summary: summary.clone(),
            },
        );
        let paths = self.deps.paths.read().clone();
        match crate::storage::compute(&paths) {
            Ok(s) => events::emit_storage_changed(self.deps.events.as_ref(), &s),
            Err(e) => tracing::warn!(error = %e, "storage computation failed"),
        }
        self.deps.hooks.meeting_ready(&summary, disk_full);
        if let Some(extras) = self.deps.extras.clone() {
            // On its own thread: a hook command may run for a minute and must not hold up the next meeting.
            let id = self.id.clone();
            let spawned = std::thread::Builder::new()
                .name("meeting-ready".into())
                .spawn(move || extras.after_ready(&id));
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "meeting-ready thread not started");
            }
        }
        Ok(())
    }
}

/// Best effort: a meeting is not failed over its diagnostics.
fn write_diarization_json(dir: &camino::Utf8Path, clusters: &[mt_transcribe::diarize::Cluster]) {
    let body = serde_json::json!({
        "threshold": mt_transcribe::consts::DIARIZE_THRESHOLD,
        "clusters": clusters
            .iter()
            .map(|c| serde_json::json!({ "start_ms": c.start_ms, "end_ms": c.end_ms, "speaker": c.speaker }))
            .collect::<Vec<_>>(),
    });
    if let Err(e) = std::fs::write(dir.join(DIARIZATION_JSON), body.to_string()) {
        tracing::warn!(%dir, error = %e, "diarization.json not written");
    }
}

fn remove_file_logged(path: &camino::Utf8Path) {
    match std::fs::remove_file(path) {
        Ok(()) => tracing::debug!(%path, "removed"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(%path, error = %e, "remove failed"),
    }
}

pub fn stage_decision(attempt: u32) -> StageDecision {
    if attempt >= crate::consts::PROCESSING_MAX_ATTEMPTS {
        StageDecision::Skip
    } else {
        StageDecision::Run
    }
}

pub fn next_stage(stage: ProcessingStage) -> Option<ProcessingStage> {
    match stage {
        ProcessingStage::Transcribing => Some(ProcessingStage::Finalising),
        ProcessingStage::Finalising => Some(ProcessingStage::Diarizing),
        ProcessingStage::Diarizing => Some(ProcessingStage::Indexing),
        ProcessingStage::Indexing => None,
    }
}
