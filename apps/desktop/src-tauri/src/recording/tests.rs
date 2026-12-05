//! FSM tests of the recording controller with a scripted capture and a fake engine (BACKEND-SPEC 4.3, 7.2).

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use mt_capture::levels::LevelsMeter;
use mt_capture::screen_frames::PresentingMode;
use mt_capture::session::{CaptureConfig, CaptureEvent, CaptureStats, StreamKind};
use mt_core::ids::{CallId, MeetingId, SegmentId, SpeakerKey};
use mt_core::index::Index;
use mt_core::ipc::{self, App, Source, SpeakerSource};
use mt_core::paths::{AppPaths, SidecarPaths};
use mt_core::problem::ProblemSet;
use mt_core::settings::Settings;
use mt_core::store::journal::{ActivePointer, ProcessingJournal, RecordingJournal};
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::transcript::{TranscriptLine, read_transcript};
use mt_transcribe::diarize::DiarizeOutcome;
use mt_transcribe::engine::{
    Engine, EngineCaps, EngineEvent, FinishOutcome, OpenedStream, SourceStream, StreamHandle,
};
use parking_lot::{Mutex, RwLock};
use pretty_assertions::assert_eq;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::capture::{CaptureFactory, CaptureHandle, StartedCapture};
use super::processing::{DiarizeBackend, ProcessingDeps, ProcessingRunner};
use super::*;
use crate::events::CollectingSink;
use crate::hooks::{NoopHooks, StaticPermissions};

// ----------------------------------------------------------------------------------------------------------------
// fakes
// ----------------------------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct FakeCaptures {
    tx: Arc<Mutex<Option<mpsc::Sender<CaptureEvent>>>>,
    started: Arc<Mutex<u32>>,
    resumed: Arc<Mutex<Vec<StreamKind>>>,
    paused: Arc<Mutex<Vec<StreamKind>>>,
}

impl FakeCaptures {
    async fn send(&self, ev: CaptureEvent) {
        let tx = self.tx.lock().clone();
        if let Some(tx) = tx {
            tx.send(ev).await.expect("capture channel open");
        }
    }

    async fn pcm(&self, source: Source, offset_ms: u64) {
        let samples: Vec<i16> = (0..1600)
            .map(|i| if i % 2 == 0 { 8_000 } else { -8_000 })
            .collect();
        self.send(CaptureEvent::Pcm {
            source,
            offset_ms,
            samples,
        })
        .await;
    }
}

struct FakeCapture {
    tx: Arc<Mutex<Option<mpsc::Sender<CaptureEvent>>>>,
    resumed: Arc<Mutex<Vec<StreamKind>>>,
    paused: Arc<Mutex<Vec<StreamKind>>>,
    levels: Arc<parking_lot::Mutex<LevelsMeter>>,
}

impl CaptureHandle for FakeCapture {
    fn levels(&self) -> Arc<parking_lot::Mutex<LevelsMeter>> {
        self.levels.clone()
    }
    fn set_presenting(&mut self, _mode: PresentingMode) -> BoxFuture<'_, mt_capture::Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn resume_stream(&mut self, kind: StreamKind) -> BoxFuture<'_, mt_capture::Result<()>> {
        self.resumed.lock().push(kind);
        Box::pin(async { Ok(()) })
    }
    fn pause_snapshots(&mut self) -> BoxFuture<'_, mt_capture::Result<()>> {
        self.paused.lock().push(StreamKind::Snapshots);
        Box::pin(async { Ok(()) })
    }
    fn stop(self: Box<Self>) -> BoxFuture<'static, mt_capture::Result<CaptureStats>> {
        // Closing the sender closes the capture channel, like the real session's pumps ending.
        self.tx.lock().take();
        Box::pin(async {
            let mut s = CaptureStats::default();
            s.streams_seen.mic = true;
            s.streams_seen.system = true;
            Ok(s)
        })
    }
}

impl CaptureFactory for FakeCaptures {
    fn start(&self, _cfg: CaptureConfig) -> BoxFuture<'static, mt_capture::Result<StartedCapture>> {
        let (tx, rx) = mpsc::channel(256);
        *self.tx.lock() = Some(tx);
        *self.started.lock() += 1;
        let handle = FakeCapture {
            tx: self.tx.clone(),
            resumed: self.resumed.clone(),
            paused: self.paused.clone(),
            levels: Arc::new(parking_lot::Mutex::new(LevelsMeter::new())),
        };
        Box::pin(async move { Ok((Box::new(handle) as Box<dyn CaptureHandle>, rx)) })
    }
}

/// One final segment per pushed chunk.
struct FakeEngine;

struct FakeStream {
    source: Source,
    seq: u32,
    tx: Option<mpsc::Sender<EngineEvent>>,
}

impl StreamHandle for FakeStream {
    fn push(&mut self, offset_ms: u64, _samples: &[i16]) -> mt_transcribe::Result<()> {
        let line = TranscriptLine {
            id: SegmentId::new(self.source, self.seq),
            offset_ms,
            duration_ms: 100,
            source: self.source,
            speaker_key: match self.source {
                Source::Mic => SpeakerKey::me(),
                Source::System => SpeakerKey::unresolved(),
            },
            speaker: None,
            speaker_source: SpeakerSource::Diarization,
            text: format!("launch plan {}", self.seq),
            words: vec![],
            engine: "fake".into(),
            truncated: false,
            asr_text: None,
        };
        self.seq += 1;
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(EngineEvent::Segment(line));
        }
        Ok(())
    }
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome> {
        let n = self.seq;
        Box::pin(async move {
            FinishOutcome {
                truncated: false,
                segments_emitted: n,
            }
        })
    }
    fn abort(self: Box<Self>) {}
}

impl Engine for FakeEngine {
    fn caps(&self) -> EngineCaps {
        EngineCaps {
            streaming_partials: true,
            max_concurrent_streams: 2,
            name: "fake",
        }
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, mt_transcribe::Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, mt_transcribe::Result<OpenedStream>> {
        let (tx, rx) = mpsc::channel(64);
        Box::pin(async move {
            Ok((
                Box::new(FakeStream {
                    source: s.source,
                    seq: s.next_seq,
                    tx: Some(tx),
                }) as Box<dyn StreamHandle>,
                rx,
            ))
        })
    }
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

struct NoDiarizer;

impl DiarizeBackend for NoDiarizer {
    fn available(&self) -> bool {
        false
    }
    fn run<'a>(
        &'a self,
        _wav: &'a camino::Utf8Path,
        _progress: mpsc::Sender<f32>,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, mt_transcribe::Result<DiarizeOutcome>> {
        Box::pin(async { Err(mt_transcribe::Error::Diarize("not installed".into())) })
    }
}

#[derive(Default)]
struct FakeLink {
    started: Mutex<Vec<Option<CallId>>>,
    ended: Mutex<u32>,
}

impl crate::hooks::DetectionLink for FakeLink {
    fn recording_started(&self, call_id: Option<&CallId>) {
        self.started.lock().push(call_id.cloned());
    }
    fn recording_ended(&self) {
        *self.ended.lock() += 1;
    }
    fn episode_evidence(&self) -> bool {
        true
    }
}

struct Harness {
    _tmp: tempfile::TempDir,
    paths: AppPaths,
    sink: Arc<CollectingSink>,
    ctrl: Arc<RecordingController>,
    cap: FakeCaptures,
    index: Arc<Mutex<Index>>,
    link: Arc<FakeLink>,
    free: Arc<Mutex<u64>>,
    settings: Arc<RwLock<Settings>>,
}

fn test_cfg() -> ControllerConfig {
    ControllerConfig {
        grace_ms: 200,
        grace_call_ended_ms: 200,
        resume_window_ms: 5_000,
        heartbeat_ms: 50,
        disk_check_ms: 0,
        sleep_gap_ms: 60_000,
        test_recording_ms: 300,
        engine_ready_timeout_ms: 1_000,
        tick_ms: 1_000,
        own_bundle_id: crate::consts::OWN_BUNDLE_ID.into(),
    }
}

fn harness() -> Harness {
    harness_with(Arc::new(NoDiarizer))
}

fn harness_with(diarizer: Arc<dyn DiarizeBackend>) -> Harness {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
    let paths = AppPaths::for_root(&root);
    paths.ensure_dirs().expect("dirs");
    // These tests predate kept audio: they run with it off, as the old default was.
    let mut defaults = Settings::defaults(&paths);
    defaults.audio_retention = mt_core::kept_audio::AudioRetention::Off;
    defaults.keep_audio = false;
    // These tests record for a fraction of a second; the minimum call length has its own test.
    defaults.min_call_seconds = 0;
    let settings = Arc::new(RwLock::new(defaults));
    let harness_settings = settings.clone();
    let mut index = Index::open_memory().expect("index");
    index.migrate().expect("migrate");
    let index = Arc::new(Mutex::new(index));
    let sink = Arc::new(CollectingSink::default());
    let problems = Arc::new(Mutex::new(ProblemSet::new()));
    let paths_shared = Arc::new(RwLock::new(paths.clone()));
    let runner = Arc::new(ProcessingRunner::new());
    let ctrl = Arc::new(RecordingController::new(sink.clone()));
    runner.configure(ProcessingDeps {
        paths: paths_shared.clone(),
        settings: settings.clone(),
        index: index.clone(),
        problems: problems.clone(),
        events: sink.clone(),
        hooks: Arc::new(NoopHooks),
        diarizer,
        frame_text: Arc::new(crate::recording::snapshots::NoFrameText),
        on_stage: Some(ctrl.stage_callback()),
        encoder: None,
        engine: None,
        extras: None,
    });
    let cap = FakeCaptures::default();
    let free = Arc::new(Mutex::new(u64::MAX));
    let free2 = free.clone();
    ctrl.configure(
        test_cfg(),
        ControllerDeps {
            paths: paths_shared,
            settings,
            index: index.clone(),
            problems,
            sidecars: SidecarPaths::discover(&paths.support_dir),
            engine_slot: Arc::new(RwLock::new(None)),
            engine_factory: Arc::new(|_| Some(Arc::new(FakeEngine) as Arc<dyn Engine>)),
            capture: Arc::new(cap.clone()),
            mic: Arc::new(mt_capture::mic::default_mic),
            permissions: Arc::new(StaticPermissions::ALL),
            processing: runner,
            hooks: Arc::new(NoopHooks),
            disk_probe: Some(Arc::new(move |_| Some(*free2.lock()))),
        },
    );
    let link = Arc::new(FakeLink::default());
    let weak: std::sync::Weak<dyn crate::hooks::DetectionLink> =
        Arc::downgrade(&(link.clone() as Arc<dyn crate::hooks::DetectionLink>));
    ctrl.set_detection_link(weak);
    Harness {
        _tmp: tmp,
        paths,
        sink,
        ctrl,
        cap,
        index,
        link,
        free,
        settings: harness_settings,
    }
}

fn call(id: &CallId) -> ipc::DetectedCall {
    ipc::DetectedCall {
        call_id: id.clone(),
        app: App::Teams,
        title: Some("Q4 planning sync".into()),
        participant_count: Some(3),
        detected_at: chrono::Utc::now(),
        in_progress_at_launch: false,
    }
}

async fn wait_for(sink: &CollectingSink, name: &str, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while sink.names().iter().filter(|n| **n == name).count() < count {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {count} × {name}: {:?}",
            sink.names()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn count(sink: &CollectingSink, name: &str) -> usize {
    sink.names().iter().filter(|n| **n == name).count()
}

fn payload(sink: &CollectingSink, name: &str) -> serde_json::Value {
    sink.events
        .lock()
        .iter()
        .rev()
        .find(|e| e.1 == name)
        .map(|e| e.2.clone())
        .unwrap_or(serde_json::Value::Null)
}

// ----------------------------------------------------------------------------------------------------------------
// tests
// ----------------------------------------------------------------------------------------------------------------

#[test]
fn stop_cause_reasons() {
    let rows = [
        (StopCause::User, None, "user"),
        (StopCause::Switch, None, "user"),
        (
            StopCause::Grace,
            Some(StopReason::MicReleased),
            "mic-released",
        ),
        (
            StopCause::Grace,
            Some(StopReason::ProcessExit),
            "process-exit",
        ),
        (StopCause::Grace, None, "silence"),
        (StopCause::DiskFull, None, "disk_full"),
        (StopCause::Quit, None, "quit"),
        (StopCause::Fatal("x".into()), None, "error"),
    ];
    for (cause, grace, want) in rows {
        assert_eq!(cause.reason(grace), want, "{cause:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_recording_start_to_ready() {
    let h = harness();
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    assert_eq!(ev.app, App::Manual);
    assert_eq!(
        h.ctrl.state(),
        ControllerState::Recording {
            meeting_id: ev.meeting_id.clone()
        }
    );
    assert!(matches!(
        h.ctrl.start(StartArgs::Manual).await,
        Err(crate::Error::Recording)
    ));
    let dir = h.paths.meeting_dir(&ev.meeting_id);
    assert!(RecordingJournal::read(&dir).expect("journal").is_some());
    assert_eq!(
        ActivePointer::read(&h.paths)
            .expect("active")
            .map(|p| p.meeting_id),
        Some(ev.meeting_id.clone())
    );
    let snap = h.ctrl.snapshot();
    assert_eq!(snap.state, ipc::RecordingStateKind::Recording);
    assert_eq!(snap.meeting_id.as_ref(), Some(&ev.meeting_id));
    assert_eq!(h.link.started.lock().as_slice(), &[None]);

    h.cap.pcm(Source::Mic, 0).await;
    h.cap.pcm(Source::System, 0).await;
    h.cap.pcm(Source::System, 100).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 3).await;
    assert_eq!(h.ctrl.recent_segments(2).len(), 2);
    let live = h
        .ctrl
        .live_transcript(&ev.meeting_id, None, None)
        .expect("live");
    assert_eq!(live.len(), 3);
    assert!(
        h.ctrl
            .live_transcript(&MeetingId::new(chrono::Utc::now()), None, None)
            .is_none()
    );

    h.ctrl.stop(StopCause::User).await.expect("stop");
    assert_eq!(*h.link.ended.lock(), 1);
    assert!(RecordingJournal::read(&dir).expect("journal").is_none());
    assert!(ActivePointer::read(&h.paths).expect("active").is_none());
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 1);
    h.ctrl.wait_processing_idle().await;
    wait_for(&h.sink, ipc::EVENT_MEETING_READY, 1).await;
    assert_eq!(h.ctrl.state(), ControllerState::Idle);
    assert!(ProcessingJournal::read(&dir).expect("pj").is_none());

    let names = h.sink.names();
    let pos = |n: &str| names.iter().position(|x| *x == n).expect(n);
    assert!(pos(ipc::EVENT_RECORDING_STARTED) < pos(ipc::EVENT_TRANSCRIPT_SEGMENT));
    assert!(pos(ipc::EVENT_RECORDING_FINISHED) < pos(ipc::EVENT_MEETING_PROCESSING));
    assert!(pos(ipc::EVENT_MEETING_PROCESSING) < pos(ipc::EVENT_MEETING_READY));

    let m = MeetingJson::read(&dir).expect("meeting");
    assert!(m.ended_at.is_some());
    assert!(m.streams.mic && m.streams.system);
    let (lines, torn) = read_transcript(&dir).expect("transcript");
    assert!(!torn);
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|l| !l.speaker_key.is_unresolved()));
    assert!(
        lines
            .iter()
            .all(|l| m.speakers.iter().any(|s| s.key == l.speaker_key))
    );
    assert!(dir.join("transcript.md").exists());
    assert!(
        !dir.join("audio/system.wav").exists(),
        "keep_audio=false deletes the wav"
    );
    let row = h.index.lock().get_summary(&ev.meeting_id).expect("row");
    assert_eq!(row.processing, None);
    assert_eq!(h.ctrl.snapshot().state, ipc::RecordingStateKind::Idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn teams_grace_keep_and_expiry() {
    let h = harness();
    let call_id = CallId::new();
    let ev = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    assert_eq!(ev.call_id.as_ref(), Some(&call_id));
    assert_eq!(h.link.started.lock().as_slice(), &[Some(call_id.clone())]);
    let m = MeetingJson::read(&h.paths.meeting_dir(&ev.meeting_id)).expect("meeting");
    assert_eq!(m.title.as_deref(), Some("Q4 planning sync"));

    // Another call ending is ignored.
    h.ctrl
        .on_call_ended(&CallId::new(), StopReason::MicReleased)
        .await;
    assert!(matches!(h.ctrl.state(), ControllerState::Recording { .. }));

    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    assert!(matches!(
        h.ctrl.state(),
        ControllerState::Grace {
            reason: StopReason::MicReleased,
            ..
        }
    ));
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_GRACE), 1);
    assert_eq!(h.ctrl.snapshot().state, ipc::RecordingStateKind::Grace);
    assert!(h.ctrl.snapshot().grace_ends_at.is_some());

    h.ctrl.keep().await.expect("keep");
    assert!(matches!(h.ctrl.state(), ControllerState::Recording { .. }));
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_GRACE_CANCELLED), 1);
    // keep() outside grace is a no-op.
    h.ctrl.keep().await.expect("keep");
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_GRACE_CANCELLED), 1);

    h.ctrl.on_call_ended(&call_id, StopReason::Silence).await;
    // Ticks before the deadline do nothing.
    h.ctrl.tick(Instant::now()).await;
    assert!(matches!(h.ctrl.state(), ControllerState::Grace { .. }));
    h.ctrl
        .tick(Instant::now() + Duration::from_millis(500))
        .await;
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 1);
    assert!(matches!(
        h.ctrl.state(),
        ControllerState::Idle | ControllerState::Processing { .. }
    ));
    h.ctrl.wait_processing_idle().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejoin_in_grace_then_resume_after_finish() {
    let h = harness();
    let call_id = CallId::new();
    let ev = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    let dir = h.paths.meeting_dir(&ev.meeting_id);
    h.cap.pcm(Source::Mic, 0).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 1).await;

    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    assert!(h.ctrl.try_rejoin(&call_id).await);
    assert!(matches!(h.ctrl.state(), ControllerState::Recording { .. }));
    assert!(
        !h.ctrl.try_rejoin(&CallId::new()).await,
        "another call is not a rejoin"
    );

    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
    let before = MeetingJson::read(&dir).expect("meeting");
    assert!(before.notes.iter().any(|n| n == "rejoined"));
    assert!(
        !h.ctrl.try_rejoin(&CallId::new()).await,
        "unknown call does not resume"
    );

    assert!(
        h.ctrl.try_rejoin(&call_id).await,
        "same call within the window resumes"
    );
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_RESUMED), 1);
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_STARTED), 1);
    assert_eq!(
        h.ctrl.live_meeting().map(|l| l.0),
        Some(ev.meeting_id.clone())
    );
    let resumed = MeetingJson::read(&dir).expect("meeting");
    assert_eq!(resumed.resumed_count, 1);
    assert!(resumed.ended_at.is_none());
    h.cap.pcm(Source::Mic, 5_000).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 2).await;
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
    let (lines, _) = read_transcript(&dir).expect("transcript");
    assert_eq!(lines.len(), 2);
    assert_ne!(
        lines[0].id, lines[1].id,
        "segment ids continue after a resume"
    );
    assert!(lines[1].offset_ms > lines[0].offset_ms);
    // The resume window is spent.
    assert!(!h.ctrl.try_rejoin(&call_id).await || h.ctrl.live_meeting().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_recording_reports_segments_and_writes_nothing() {
    let h = harness();
    let ev = h.ctrl.start(StartArgs::Test).await.expect("start");
    assert!(ev.meeting_id.is_test());
    assert_eq!(h.ctrl.state(), ControllerState::Test);
    assert!(
        h.ctrl.live_meeting().is_none(),
        "the test recording is not a meeting"
    );
    h.cap.pcm(Source::Mic, 0).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 1).await;
    h.ctrl.tick(Instant::now() + Duration::from_secs(1)).await;
    wait_for(&h.sink, ipc::EVENT_TEST_DONE, 1).await;
    assert_eq!(
        payload(&h.sink, ipc::EVENT_TEST_DONE)["segments"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(h.ctrl.state(), ControllerState::Idle);
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_STARTED), 0);
    let entries = std::fs::read_dir(&h.paths.meetings_dir)
        .expect("dir")
        .count();
    assert_eq!(entries, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disk_full_stops_and_adopt_call_updates_meeting() {
    let h = harness();
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    let call_id = CallId::new();
    h.ctrl.adopt_call(&call(&call_id));
    assert_eq!(
        h.ctrl.live_meeting(),
        Some((ev.meeting_id.clone(), Some(call_id.clone())))
    );
    let m = MeetingJson::read(&h.paths.meeting_dir(&ev.meeting_id)).expect("meeting");
    assert_eq!(m.app, App::Teams);
    assert_eq!(m.title.as_deref(), Some("Q4 planning sync"));
    assert!(count(&h.sink, ipc::EVENT_MEETING_UPDATED) >= 1);
    // Adopted: the call's end now starts grace.
    h.ctrl.tick(Instant::now()).await;
    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    assert!(matches!(h.ctrl.state(), ControllerState::Grace { .. }));

    *h.free.lock() = 1024;
    h.ctrl.tick(Instant::now()).await;
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 1);
    h.ctrl.wait_processing_idle().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disk_low_raises_and_clears() {
    let h = harness();
    let _ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    *h.free.lock() = crate::consts::DISK_LOW_BYTES - 1;
    h.ctrl.tick(Instant::now()).await;
    assert_eq!(count(&h.sink, ipc::EVENT_PROBLEM_RAISED), 1);
    assert_eq!(
        payload(&h.sink, ipc::EVENT_PROBLEM_RAISED)["code"],
        "disk_low"
    );
    assert_eq!(
        *h.cap.paused.lock(),
        vec![StreamKind::Snapshots],
        "low disk pauses snapshots"
    );
    *h.free.lock() = crate::consts::DISK_RESUME_BYTES + 1;
    h.ctrl.tick(Instant::now()).await;
    assert_eq!(count(&h.sink, ipc::EVENT_PROBLEM_CLEARED), 1);
    assert!(
        h.cap.resumed.lock().contains(&StreamKind::Snapshots),
        "snapshots resume once space is back"
    );
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_rename_and_permission_changes() {
    let h = harness();
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    h.cap.pcm(Source::System, 0).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 1).await;
    let seg = h.ctrl.recent_segments(1).remove(0);
    let out = h
        .ctrl
        .rename_live(&ev.meeting_id, &seg.speaker_key, "Priya", &[])
        .await
        .expect("live")
        .expect("rename");
    assert!(out.0.iter().any(|s| s.name.as_deref() == Some("Priya")));
    let detail = h.ctrl.live_detail(&ev.meeting_id).expect("detail");
    assert!(
        detail
            .speakers
            .iter()
            .any(|s| s.name.as_deref() == Some("Priya"))
    );
    // The writer was reopened: later segments still land in the file.
    h.cap.pcm(Source::System, 2_000).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 2).await;

    h.ctrl
        .on_permission_changed(&ipc::PermissionChangedEvent {
            kind: ipc::PermissionKind::Screen,
            granted: false,
            needs_relaunch: false,
        })
        .await;
    assert_eq!(
        payload(&h.sink, ipc::EVENT_PROBLEM_RAISED)["code"],
        "screen_revoked"
    );
    assert!(!h.ctrl.snapshot().streams.system);
    h.ctrl
        .on_permission_changed(&ipc::PermissionChangedEvent {
            kind: ipc::PermissionKind::Screen,
            granted: true,
            needs_relaunch: false,
        })
        .await;
    assert_eq!(
        payload(&h.sink, ipc::EVENT_PROBLEM_CLEARED)["code"],
        "screen_revoked"
    );
    assert!(h.cap.resumed.lock().contains(&StreamKind::System));

    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
    let (lines, _) = read_transcript(&h.paths.meeting_dir(&ev.meeting_id)).expect("transcript");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].speaker.as_deref(), Some("Priya"));
    assert_eq!(*h.cap.started.lock(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quit_finalises_and_defers_the_rest() {
    let h = harness();
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    h.ctrl.stop(StopCause::Quit).await.expect("stop");
    let dir = h.paths.meeting_dir(&ev.meeting_id);
    assert!(dir.join("transcript.md").exists());
    let pj = ProcessingJournal::read(&dir)
        .expect("pj")
        .expect("deferred");
    assert_eq!(pj.stage, ipc::ProcessingStage::Diarizing);
    assert_eq!(count(&h.sink, ipc::EVENT_MEETING_READY), 0);
}

/// Lid closed during the stop grace: monotonic time stands still while the Mac sleeps, so the grace must end on the
/// wall clock at wake, and the meeting must end where the grace ended, not hours later at the wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grace_that_ran_out_during_sleep_ends_at_wake_without_the_sleep() {
    let h = harness();
    h.ctrl.cfg.write().grace_ms = 60_000;
    h.ctrl.cfg.write().grace_call_ended_ms = 60_000;
    let call_id = CallId::new();
    let ev = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    assert!(matches!(h.ctrl.state(), ControllerState::Grace { .. }));

    // The Mac slept for an hour: the wall clock moved past the grace's end, the monotonic clock did not.
    let ends_at = {
        let mut guard = h.ctrl.live.lock().await;
        let live = guard.as_mut().expect("live");
        live.started_at -= chrono::Duration::minutes(120);
        let g = live.grace.as_mut().expect("grace");
        g.ends_at = Utc::now() - chrono::Duration::minutes(59);
        g.ends_at
    };
    h.ctrl.tick(Instant::now()).await;
    assert!(
        matches!(h.ctrl.state(), ControllerState::Grace { .. }),
        "monotonic deadline not reached yet"
    );
    h.ctrl.on_sleep_wake(Duration::from_secs(3_600)).await;
    h.ctrl.tick(Instant::now()).await;
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 1);
    let m = MeetingJson::read(&h.paths.meeting_dir(&ev.meeting_id)).expect("meeting");
    let ended = m.ended_at.expect("ended_at");
    assert!(
        (ended - ends_at).num_milliseconds().abs() < 1_000,
        "ended_at {ended} should be the grace end {ends_at}"
    );
    h.ctrl.wait_processing_idle().await;
}

/// A short sleep inside the grace keeps the rest of the grace (no early stop).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grace_with_time_left_survives_a_short_sleep() {
    let h = harness();
    h.ctrl.cfg.write().grace_ms = 60_000;
    h.ctrl.cfg.write().grace_call_ended_ms = 60_000;
    let call_id = CallId::new();
    h.ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    h.ctrl.on_sleep_wake(Duration::from_secs(5)).await;
    h.ctrl.tick(Instant::now()).await;
    assert!(matches!(h.ctrl.state(), ControllerState::Grace { .. }));
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 0);
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
}

/// Back-to-back calls with "always record": the next call is detected while the previous meeting is in its stop
/// grace. It must be recorded (as its own meeting), not offered as a switch that times out to "keep recording".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn always_record_switches_to_a_new_call_detected_during_grace() {
    use crate::detection::{DetectionContext, DetectionService};
    use mt_capture::adapters::DetectorSet;
    use mt_capture::detector::{DetectorConfig, DetectorOutput};

    let h = harness();
    h.ctrl.cfg.write().grace_ms = 60_000;
    h.ctrl.cfg.write().grace_call_ended_ms = 60_000;
    let mut settings = Settings::defaults(&h.paths);
    settings.on_call = ipc::OnCall::Always;
    let detection = Arc::new(DetectionService::new(
        DetectorSet::teams_only(DetectorConfig::default()),
        None,
        None,
        h.sink.clone(),
    ));
    detection.attach(DetectionContext {
        settings: Arc::new(RwLock::new(settings)),
        permissions: Arc::new(StaticPermissions::ALL),
        hooks: Arc::new(NoopHooks),
        controller: Arc::downgrade(&h.ctrl),
    });
    detection.bind(&detection);

    let first = CallId::new();
    let a = h
        .ctrl
        .start(StartArgs::Teams { call: call(&first) })
        .await
        .expect("start");
    h.ctrl.on_call_ended(&first, StopReason::MicReleased).await;
    assert!(matches!(h.ctrl.state(), ControllerState::Grace { .. }));

    let second = CallId::new();
    let mut next = call(&second);
    next.title = Some("Design review".into());
    detection.route(DetectorOutput::CallDetected(next));
    wait_for(&h.sink, ipc::EVENT_RECORDING_STARTED, 2).await;
    let (live, live_call) = h.ctrl.live_meeting().expect("recording the new call");
    assert_ne!(live, a.meeting_id);
    assert_eq!(live_call, Some(second));
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 1);
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
}

/// 17 Nov 17:31Z and 2 Dec 14:54Z: calls of 1 s and 22 s were stored as meetings. A call that ends by itself before
/// `min_call_seconds` leaves nothing behind; stopping by hand keeps even a short recording.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_shorter_than_the_minimum_is_discarded_unless_the_user_stopped_it() {
    let h = harness();
    h.settings.write().min_call_seconds = 15;
    h.ctrl.cfg.write().grace_call_ended_ms = 0;
    let call_id = CallId::new();
    let ev = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    let dir = h.paths.meeting_dir(&ev.meeting_id);
    assert!(dir.exists());
    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    wait_for(&h.sink, ipc::EVENT_MEETING_DELETED, 1).await;
    assert!(!dir.exists(), "the folder of a too-short call is removed");
    assert!(h.index.lock().get_summary(&ev.meeting_id).is_err());
    assert!(matches!(h.ctrl.state(), ControllerState::Idle));
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 1);
    // The same length stopped by the user is kept.
    let second = CallId::new();
    let ev2 = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&second),
        })
        .await
        .expect("start");
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
    assert!(h.paths.meeting_dir(&ev2.meeting_id).exists());
    assert_eq!(count(&h.sink, ipc::EVENT_MEETING_DELETED), 1);
}

/// A calendar that answers every lookup with the same reply.
struct FakeCalendar(crate::calendar::CalendarLookup);

impl crate::calendar::CalendarSource for FakeCalendar {
    fn events(
        &self,
        _from: chrono::DateTime<chrono::Utc>,
        _to: chrono::DateTime<chrono::Utc>,
        _request_access: bool,
    ) -> BoxFuture<'static, crate::calendar::CalendarLookup> {
        let reply = self.0.clone();
        Box::pin(async move { reply })
    }
}

fn teams_event_now(title: &str) -> mt_core::calendar::CalendarEvent {
    let now = chrono::Utc::now();
    mt_core::calendar::CalendarEvent {
        event_id: "E1".into(),
        series_id: Some("S1".into()),
        title: title.into(),
        start: now - chrono::Duration::minutes(1),
        end: now + chrono::Duration::minutes(29),
        all_day: false,
        calendar: Some("Calendar".into()),
        organizer: None,
        attendees: vec![mt_core::calendar::CalendarPerson {
            name: Some("Janet Jozwik".into()),
            email: None,
            status: Some("accepted".into()),
            is_self: false,
        }],
        join_kind: Some("teams".into()),
        status: Some("confirmed".into()),
    }
}

/// 2 Dec 19:31Z: the stored title was the chat "RS Support Bot". With calendar access the meeting gets the event's
/// title, its invitees (apart from the people seen in the call) and its series; a title the user typed stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recording_takes_title_invitees_and_series_from_its_calendar_event() {
    use crate::calendar::CalendarLookup;
    use mt_core::store::meeting_json::TitleSource;
    let h = harness();
    h.ctrl
        .set_calendar_source(Arc::new(FakeCalendar(CalendarLookup::Events(vec![
            teams_event_now("AI Assisted PII removal"),
        ]))));
    let call_id = CallId::new();
    let mut detected = call(&call_id);
    detected.title = Some("RS Support Bot".into());
    let ev = h
        .ctrl
        .start(StartArgs::Teams { call: detected })
        .await
        .expect("start");
    assert_eq!(
        h.ctrl.link_calendar(&ev.meeting_id).await,
        Some(mt_core::calendar::Confidence::Confident)
    );
    let dir = h.paths.meeting_dir(&ev.meeting_id);
    let m = MeetingJson::read(&dir).expect("meeting");
    assert_eq!(m.title.as_deref(), Some("AI Assisted PII removal"));
    assert_eq!(m.title_source, TitleSource::Calendar);
    let link = m.calendar.expect("calendar link");
    assert_eq!(link.series_id.as_deref(), Some("S1"));
    assert_eq!(
        link.expected_attendees[0].name.as_deref(),
        Some("Janet Jozwik")
    );
    assert!(!m.participants.iter().any(|p| p == "Janet Jozwik"));
    assert_eq!(
        h.index
            .lock()
            .meetings_in_series("S1")
            .expect("series")
            .len(),
        1,
        "filed under its series"
    );
    // The window can no longer rename it; the user can, and a later lookup leaves that alone.
    h.ctrl.on_call_title(&call_id, "RS Support Bot", None);
    assert_eq!(
        MeetingJson::read(&dir).expect("meeting").title.as_deref(),
        Some("AI Assisted PII removal")
    );
    let _ = h
        .ctrl
        .set_live_title(&ev.meeting_id, Some("My title".into()))
        .expect("live");
    h.ctrl.link_calendar(&ev.meeting_id).await;
    let m = MeetingJson::read(&dir).expect("meeting");
    assert_eq!(
        (m.title.as_deref(), m.title_source),
        (Some("My title"), TitleSource::User)
    );
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
}

/// Without calendar access (or without the helper) recording works as before and nothing is linked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_calendar_access_changes_nothing() {
    use crate::calendar::CalendarLookup;
    for reply in [
        CalendarLookup::Unauthorized("denied".into()),
        CalendarLookup::Unavailable("no helper".into()),
        CalendarLookup::Events(Vec::new()),
    ] {
        let h = harness();
        h.ctrl.set_calendar_source(Arc::new(FakeCalendar(reply)));
        let call_id = CallId::new();
        let ev = h
            .ctrl
            .start(StartArgs::Teams {
                call: call(&call_id),
            })
            .await
            .expect("start");
        assert_eq!(h.ctrl.link_calendar(&ev.meeting_id).await, None);
        let m = MeetingJson::read(&h.paths.meeting_dir(&ev.meeting_id)).expect("meeting");
        assert_eq!(m.title.as_deref(), Some("Q4 planning sync"));
        assert!(m.calendar.is_none());
        h.ctrl.stop(StopCause::User).await.expect("stop");
        h.ctrl.wait_processing_idle().await;
    }
}

/// "Only record meetings on my calendar automatically": a call with a calendar event records by itself, one
/// without asks first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn calendar_only_auto_record_asks_for_calls_that_are_not_on_the_calendar() {
    use crate::calendar::CalendarLookup;
    use crate::detection::{DetectionContext, DetectionService};
    use mt_capture::adapters::DetectorSet;
    use mt_capture::detector::{DetectorConfig, DetectorOutput};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct CountingHooks(AtomicUsize);
    impl crate::hooks::UiHooks for CountingHooks {
        fn call_prompt(&self, _call: &ipc::DetectedCall, _blocked: bool) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    for (events, records) in [
        (Vec::new(), false),
        (vec![teams_event_now("Q4 planning sync")], true),
    ] {
        let h = harness();
        h.ctrl
            .set_calendar_source(Arc::new(FakeCalendar(CalendarLookup::Events(events))));
        let mut settings = Settings::defaults(&h.paths);
        settings.on_call = ipc::OnCall::Always;
        settings.calendar_meetings_only = true;
        settings.min_call_seconds = 0;
        let hooks = Arc::new(CountingHooks::default());
        let detection = Arc::new(DetectionService::new(
            DetectorSet::teams_only(DetectorConfig::default()),
            None,
            None,
            h.sink.clone(),
        ));
        detection.attach(DetectionContext {
            settings: Arc::new(RwLock::new(settings)),
            permissions: Arc::new(StaticPermissions::ALL),
            hooks: hooks.clone(),
            controller: Arc::downgrade(&h.ctrl),
        });
        detection.bind(&detection);
        detection.route(DetectorOutput::CallDetected(call(&CallId::new())));
        if records {
            wait_for(&h.sink, ipc::EVENT_RECORDING_STARTED, 1).await;
            assert_eq!(hooks.0.load(Ordering::SeqCst), 0);
            h.ctrl.stop(StopCause::User).await.expect("stop");
            h.ctrl.wait_processing_idle().await;
        } else {
            let deadline = Instant::now() + Duration::from_secs(5);
            while hooks.0.load(Ordering::SeqCst) == 0 {
                assert!(Instant::now() < deadline, "the prompt was never shown");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_STARTED), 0);
            assert!(h.ctrl.live_meeting().is_none());
        }
    }
}

/// 3 Dec 16:46Z: a call ran straight into the next meeting. The detector ends the first call and detects the second
/// in one step; the pair must finish the first meeting and record the second as its own, with the signal timeline
/// of the step written to the diagnostics file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_split_finishes_the_first_meeting_and_records_the_next() {
    use crate::detection::{DetectionContext, DetectionService};
    use mt_capture::adapters::DetectorSet;
    use mt_capture::detector::{DetectorConfig, DetectorOutput};

    let h = harness();
    let mut settings = Settings::defaults(&h.paths);
    settings.on_call = ipc::OnCall::Always;
    let detection = Arc::new(DetectionService::new(
        DetectorSet::teams_only(DetectorConfig::default()),
        None,
        None,
        h.sink.clone(),
    ));
    detection.attach(DetectionContext {
        settings: Arc::new(RwLock::new(settings)),
        permissions: Arc::new(StaticPermissions::ALL),
        hooks: Arc::new(NoopHooks),
        controller: Arc::downgrade(&h.ctrl),
    });
    detection.bind(&detection);

    let first = CallId::new();
    let a = h
        .ctrl
        .start(StartArgs::Teams { call: call(&first) })
        .await
        .expect("start");
    assert!(matches!(h.ctrl.state(), ControllerState::Recording { .. }));

    let second = CallId::new();
    let mut next = call(&second);
    next.title = Some("ARR reconciliation".into());
    detection.route_all(vec![
        DetectorOutput::CallEnded {
            call_id: first.clone(),
        },
        DetectorOutput::CallDetected(next),
    ]);
    wait_for(&h.sink, ipc::EVENT_RECORDING_STARTED, 2).await;
    let (live, live_call) = h.ctrl.live_meeting().expect("recording the new call");
    assert_ne!(live, a.meeting_id);
    assert_eq!(live_call, Some(second));
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_FINISHED), 1);
    assert_eq!(count(&h.sink, ipc::EVENT_CALL_ENDED), 1);
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
}

/// An engine whose first system stream dies for good (its in-stream reconnect already spent).
struct FlakyEngine {
    opens: Arc<Mutex<Vec<Source>>>,
}

struct DyingStream {
    tx: mpsc::Sender<EngineEvent>,
}

impl StreamHandle for DyingStream {
    fn push(&mut self, _offset_ms: u64, _samples: &[i16]) -> mt_transcribe::Result<()> {
        let _ = self.tx.try_send(EngineEvent::StreamError {
            source: Source::System,
            error: "stream lost again".into(),
            fatal: true,
        });
        Ok(())
    }
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome> {
        Box::pin(async {
            FinishOutcome {
                truncated: true,
                segments_emitted: 0,
            }
        })
    }
    fn abort(self: Box<Self>) {}
}

impl Engine for FlakyEngine {
    fn caps(&self) -> EngineCaps {
        FakeEngine.caps()
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, mt_transcribe::Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, mt_transcribe::Result<OpenedStream>> {
        let first_system = {
            let mut opens = self.opens.lock();
            opens.push(s.source);
            s.source == Source::System
                && opens.iter().filter(|o| **o == Source::System).count() == 1
        };
        if first_system {
            let (tx, rx) = mpsc::channel(64);
            return Box::pin(async move {
                Ok((Box::new(DyingStream { tx }) as Box<dyn StreamHandle>, rx))
            });
        }
        FakeEngine.open(s)
    }
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// A 3-hour meeting must not lose transcription of a source for good when its engine stream dies (the in-stream
/// reconnect is one per stream): the pipeline opens a fresh stream after a backoff.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dead_engine_stream_is_reopened() {
    let h = harness();
    let opens = Arc::new(Mutex::new(Vec::new()));
    *h.ctrl.deps().expect("deps").engine_slot.write() = Some(Arc::new(FlakyEngine {
        opens: opens.clone(),
    }) as Arc<dyn Engine>);
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    h.cap.pcm(Source::System, 0).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut offset = 100;
    loop {
        let reopened = opens
            .lock()
            .iter()
            .filter(|s| **s == Source::System)
            .count()
            >= 2;
        if reopened && count(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT) > 0 {
            break;
        }
        if Instant::now() >= deadline {
            let opened = opens.lock().clone();
            panic!(
                "system stream not re-opened: opens {opened:?}, events {:?}",
                h.sink.names()
            );
        }
        h.cap.pcm(Source::System, offset).await;
        offset += 100;
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    h.ctrl.stop(StopCause::User).await.expect("stop");
    let (lines, _) = read_transcript(&h.paths.meeting_dir(&ev.meeting_id)).expect("transcript");
    assert!(
        lines.iter().any(|l| l.source == Source::System),
        "{lines:?}"
    );
    h.ctrl.wait_processing_idle().await;
}

/// The first system stream fails fatally while it finishes in the background (its socket died during the sleep).
struct FailsOnFinishEngine {
    opens: Arc<Mutex<Vec<Source>>>,
}

struct FailsOnFinish {
    inner: FakeStream,
}

impl StreamHandle for FailsOnFinish {
    fn push(&mut self, offset_ms: u64, samples: &[i16]) -> mt_transcribe::Result<()> {
        self.inner.push(offset_ms, samples)
    }
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome> {
        let tx = self.inner.tx.clone();
        Box::pin(async move {
            if let Some(tx) = tx {
                let _ = tx
                    .send(EngineEvent::StreamError {
                        source: Source::System,
                        error: "reconnect after wake failed".into(),
                        fatal: true,
                    })
                    .await;
            }
            FinishOutcome {
                truncated: true,
                segments_emitted: 0,
            }
        })
    }
    fn abort(self: Box<Self>) {}
}

impl Engine for FailsOnFinishEngine {
    fn caps(&self) -> EngineCaps {
        FakeEngine.caps()
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, mt_transcribe::Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, mt_transcribe::Result<OpenedStream>> {
        let first_system = {
            let mut opens = self.opens.lock();
            opens.push(s.source);
            s.source == Source::System
                && opens.iter().filter(|o| **o == Source::System).count() == 1
        };
        if !first_system {
            return FakeEngine.open(s);
        }
        let (tx, rx) = mpsc::channel(64);
        Box::pin(async move {
            let inner = FakeStream {
                source: s.source,
                seq: s.next_seq,
                tx: Some(tx),
            };
            Ok((
                Box::new(FailsOnFinish { inner }) as Box<dyn StreamHandle>,
                rx,
            ))
        })
    }
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// After a wake the engine streams are re-opened; the replaced stream failing as it finishes must not take down
/// its fresh replacement (nor raise the engine problem).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replaced_stream_failing_does_not_kill_its_replacement() {
    let h = harness();
    let opens = Arc::new(Mutex::new(Vec::new()));
    *h.ctrl.deps().expect("deps").engine_slot.write() = Some(Arc::new(FailsOnFinishEngine {
        opens: opens.clone(),
    }) as Arc<dyn Engine>);
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    h.ctrl.on_sleep_wake(Duration::from_secs(600)).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    while opens
        .lock()
        .iter()
        .filter(|s| **s == Source::System)
        .count()
        < 2
    {
        assert!(Instant::now() < deadline, "no re-open after wake");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Let the old stream's failure arrive, then feed the new one.
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.cap.pcm(Source::System, 1_000).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 1).await;
    let opened = opens.lock().clone();
    assert_eq!(
        opened.iter().filter(|s| **s == Source::System).count(),
        2,
        "the replacement had to be re-opened: {opened:?}"
    );
    assert_eq!(
        count(&h.sink, ipc::EVENT_PROBLEM_RAISED),
        0,
        "{:?}",
        h.sink.names()
    );
    h.ctrl.stop(StopCause::User).await.expect("stop");
    let (lines, _) = read_transcript(&h.paths.meeting_dir(&ev.meeting_id)).expect("transcript");
    assert!(lines.iter().any(|l| l.source == Source::System));
    h.ctrl.wait_processing_idle().await;
}

/// An engine whose server takes a while to load its models (like sherpa on a cold start).
struct SlowReadyEngine {
    ready_after: Duration,
    created: Instant,
}

impl SlowReadyEngine {
    fn wait(&self) -> BoxFuture<'static, ()> {
        let left = self.ready_after.saturating_sub(self.created.elapsed());
        Box::pin(tokio::time::sleep(left))
    }
}

impl Engine for SlowReadyEngine {
    fn caps(&self) -> EngineCaps {
        FakeEngine.caps()
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, mt_transcribe::Result<()>> {
        let wait = self.wait();
        Box::pin(async move {
            wait.await;
            Ok(())
        })
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, mt_transcribe::Result<OpenedStream>> {
        let wait = self.wait();
        Box::pin(async move {
            wait.await;
            FakeEngine.open(s).await
        })
    }
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// The capture must not wait for the engine: audio captured while the server is still loading is held and then
/// transcribed in order, at its own offsets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_before_engine_ready_is_buffered_and_transcribed() {
    let h = harness();
    *h.ctrl.deps().expect("deps").engine_slot.write() = Some(Arc::new(SlowReadyEngine {
        ready_after: Duration::from_millis(800),
        created: Instant::now(),
    }) as Arc<dyn Engine>);
    let began = Instant::now();
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    assert!(
        began.elapsed() < Duration::from_millis(500),
        "start waited for the engine: {:?}",
        began.elapsed()
    );
    for i in 0..5 {
        h.cap.pcm(Source::Mic, i * 100).await;
        h.cap.pcm(Source::System, i * 100).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(count(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT), 0);
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 10).await;
    // Live audio after the stream opened follows the buffered audio.
    h.cap.pcm(Source::Mic, 500).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 11).await;
    h.ctrl.stop(StopCause::User).await.expect("stop");
    let dir = h.paths.meeting_dir(&ev.meeting_id);
    let (lines, _) = read_transcript(&dir).expect("transcript");
    for source in [Source::Mic, Source::System] {
        let offsets: Vec<u64> = lines
            .iter()
            .filter(|l| l.source == source)
            .map(|l| l.offset_ms)
            .collect();
        let want: Vec<u64> = match source {
            Source::Mic => vec![0, 100, 200, 300, 400, 500],
            Source::System => vec![0, 100, 200, 300, 400],
        };
        assert_eq!(offsets, want, "{source:?}");
    }
    assert!(!MeetingJson::read(&dir).expect("meeting").truncated);
    assert_eq!(count(&h.sink, ipc::EVENT_PROBLEM_RAISED), 0);
    h.ctrl.wait_processing_idle().await;
}

/// A meeting that ends while the engine is still starting still gets the audio it captured transcribed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_before_engine_ready_still_transcribes_the_buffer() {
    let h = harness();
    *h.ctrl.deps().expect("deps").engine_slot.write() = Some(Arc::new(SlowReadyEngine {
        ready_after: Duration::from_millis(600),
        created: Instant::now(),
    }) as Arc<dyn Engine>);
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    h.cap.pcm(Source::Mic, 0).await;
    h.cap.pcm(Source::Mic, 100).await;
    h.ctrl.stop(StopCause::User).await.expect("stop");
    let (lines, _) = read_transcript(&h.paths.meeting_dir(&ev.meeting_id)).expect("transcript");
    let offsets: Vec<u64> = lines.iter().map(|l| l.offset_ms).collect();
    assert_eq!(offsets, vec![0, 100]);
    h.ctrl.wait_processing_idle().await;
}

/// A stream that refuses every other push with backpressure (a server catching up on a large flush).
struct ChokingEngine;

struct ChokingStream {
    inner: FakeStream,
    refuse_next: bool,
}

impl StreamHandle for ChokingStream {
    fn push(&mut self, offset_ms: u64, samples: &[i16]) -> mt_transcribe::Result<()> {
        self.refuse_next = !self.refuse_next;
        if !self.refuse_next {
            return Err(mt_transcribe::Error::Backpressure { queued_ms: 11_000 });
        }
        self.inner.push(offset_ms, samples)
    }
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome> {
        Box::new(self.inner).finish()
    }
    fn abort(self: Box<Self>) {}
}

impl Engine for ChokingEngine {
    fn caps(&self) -> EngineCaps {
        FakeEngine.caps()
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, mt_transcribe::Result<()>> {
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            Ok(())
        })
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, mt_transcribe::Result<OpenedStream>> {
        let (tx, rx) = mpsc::channel(64);
        Box::pin(async move {
            let inner = FakeStream {
                source: s.source,
                seq: s.next_seq,
                tx: Some(tx),
            };
            Ok((
                Box::new(ChokingStream {
                    inner,
                    refuse_next: true,
                }) as Box<dyn StreamHandle>,
                rx,
            ))
        })
    }
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// Flushing the held audio stops at backpressure and resumes later: nothing is lost or reordered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn buffered_audio_survives_backpressure_while_flushing() {
    let h = harness();
    *h.ctrl.deps().expect("deps").engine_slot.write() =
        Some(Arc::new(ChokingEngine) as Arc<dyn Engine>);
    let ev = h.ctrl.start(StartArgs::Manual).await.expect("start");
    for i in 0..6 {
        h.cap.pcm(Source::Mic, i * 100).await;
    }
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 6).await;
    h.ctrl.stop(StopCause::User).await.expect("stop");
    let dir = h.paths.meeting_dir(&ev.meeting_id);
    let (lines, _) = read_transcript(&dir).expect("transcript");
    let offsets: Vec<u64> = lines.iter().map(|l| l.offset_ms).collect();
    assert_eq!(offsets, vec![0, 100, 200, 300, 400, 500]);
    assert!(!MeetingJson::read(&dir).expect("meeting").truncated);
    h.ctrl.wait_processing_idle().await;
}

/// A diarizer whose first run only ends when cancelled, and then takes `stall` to do so (a sidecar slow to die);
/// later runs fail at once.
struct StallingDiarizer {
    stall: Duration,
    started: Arc<std::sync::atomic::AtomicBool>,
}

impl DiarizeBackend for StallingDiarizer {
    fn available(&self) -> bool {
        true
    }
    fn run<'a>(
        &'a self,
        _wav: &'a camino::Utf8Path,
        _progress: mpsc::Sender<f32>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, mt_transcribe::Result<DiarizeOutcome>> {
        let first = !self.started.swap(true, std::sync::atomic::Ordering::SeqCst);
        let stall = self.stall;
        Box::pin(async move {
            if !first {
                return Err(mt_transcribe::Error::Diarize("second run".into()));
            }
            cancel.cancelled().await;
            tokio::time::sleep(stall).await;
            Err(mt_transcribe::Error::Cancelled)
        })
    }
}

/// A rejoin that resumes a meeting must not hold the live lock while it waits for the meeting's processing to be
/// cancelled: a stop (or a start, the ticker) issued meanwhile goes through at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_waits_for_processing_without_holding_the_live_lock() {
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let h = harness_with(Arc::new(StallingDiarizer {
        stall: Duration::from_millis(1_500),
        started: started.clone(),
    }));
    let call_id = CallId::new();
    let ev = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    // Enough system audio (padded to 25 s) for diarization to run.
    h.cap.pcm(Source::System, 0).await;
    h.cap.pcm(Source::System, 25_000).await;
    wait_for(&h.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 2).await;
    h.ctrl.stop(StopCause::User).await.expect("stop");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !started.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "diarization never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let ctrl = h.ctrl.clone();
    let id = call_id.clone();
    let rejoin = tokio::spawn(async move { ctrl.try_rejoin(&id).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !rejoin.is_finished(),
        "the rejoin is waiting for processing"
    );
    let began = Instant::now();
    let _ = h.ctrl.snapshot();
    tokio::time::timeout(Duration::from_millis(500), h.ctrl.stop(StopCause::User))
        .await
        .expect("stop was blocked behind the rejoin")
        .expect("stop");
    assert!(began.elapsed() < Duration::from_millis(500));

    assert!(
        rejoin.await.expect("join"),
        "the rejoin resumes the meeting"
    );
    assert_eq!(
        h.ctrl.live_meeting().map(|l| l.0),
        Some(ev.meeting_id.clone())
    );
    assert_eq!(count(&h.sink, ipc::EVENT_RECORDING_RESUMED), 1);
    h.ctrl.stop(StopCause::User).await.expect("stop");
    h.ctrl.wait_processing_idle().await;
}

/// 17 Nov 2026, both real calls: the detector reported the call over 8 to 10 s after the last word, and the
/// recording then ran a fixed 60 s more ("grace started reason=mic-released" at 15:58:33, finished 15:59:33).
#[test]
fn a_confirmed_call_end_does_not_wait() {
    let cfg = ControllerConfig::default();
    assert_eq!(
        grace_for(EndSignal::CallEnded, &cfg),
        0,
        "no countdown after a definite end"
    );
    // Silence, or the microphone alone going quiet (Teams muted mid-call), is a guess and keeps the long wait.
    assert_eq!(grace_for(EndSignal::Guess, &cfg), 60_000);
}

/// A recording stopped by the call ending is as long as the call, not the call plus the wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_end_stop_ends_the_meeting_where_the_call_ended() {
    let h = harness();
    h.ctrl.cfg.write().grace_ms = 60_000;
    h.ctrl.cfg.write().grace_call_ended_ms = 1_500;
    let call_id = CallId::new();
    let ev = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    let ControllerState::Grace { ends_at, .. } = h.ctrl.state() else {
        panic!("expected the grace state");
    };
    let call_over_at = ends_at - chrono::Duration::milliseconds(1_500);
    // The wait runs out; the tick stops the recording.
    let deadline = Instant::now() + Duration::from_secs(10);
    while matches!(h.ctrl.state(), ControllerState::Grace { .. }) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
        h.ctrl.tick(Instant::now()).await;
    }
    let m = MeetingJson::read(&h.paths.meeting_dir(&ev.meeting_id)).expect("meeting");
    let ended = m.ended_at.expect("ended_at");
    assert!(
        (ended - call_over_at).num_milliseconds().abs() < 200,
        "meeting ends at the call end ({call_over_at}), got {ended}"
    );
    assert!(
        m.notes.iter().any(|n| n.starts_with(CALL_OVER_NOTE)),
        "{:?}",
        m.notes
    );
}

#[test]
fn lines_after_the_call_are_trailing() {
    use super::processing::starts_after_call;
    // Real numbers, 17 Nov: the last word began 705.1 s in, the call was reported over at 715.6 s.
    assert!(!starts_after_call(705_069, 715_600));
    assert!(!starts_after_call(716_000, 715_600), "inside the slack");
    assert!(starts_after_call(719_000, 715_600));
}

/// With the shipped zero grace the recording is finished by the time `on_call_ended` returns: no countdown, no
/// wait for the next tick.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_end_stops_the_recording_at_once() {
    let h = harness();
    h.ctrl.cfg.write().grace_ms = 60_000;
    h.ctrl.cfg.write().grace_call_ended_ms = 0;
    let call_id = CallId::new();
    let ev = h
        .ctrl
        .start(StartArgs::Teams {
            call: call(&call_id),
        })
        .await
        .expect("start");
    tokio::time::sleep(Duration::from_millis(200)).await;
    h.ctrl
        .on_call_ended(&call_id, StopReason::MicReleased)
        .await;
    assert!(
        !matches!(
            h.ctrl.state(),
            ControllerState::Grace { .. } | ControllerState::Recording { .. }
        ),
        "{:?}",
        h.ctrl.state()
    );
    let m = MeetingJson::read(&h.paths.meeting_dir(&ev.meeting_id)).expect("meeting");
    assert!(m.ended_at.is_some());
}

/// Stand-in encoder: the "kept" file is the WAV's bytes, so the real decoder reads it back.
struct CopyEncoder;

impl mt_core::kept_audio::AudioEncoder for CopyEncoder {
    fn encode(&self, wav: &camino::Utf8Path, dst: &camino::Utf8Path) -> std::io::Result<()> {
        std::fs::copy(wav, dst).map(|_| ())
    }
    fn duration_ms(&self, encoded: &camino::Utf8Path) -> Option<u64> {
        mt_core::audio::wav_duration_ms(encoded)
    }
}

struct KeepHarness {
    _tmp: tempfile::TempDir,
    paths: AppPaths,
    runner: Arc<ProcessingRunner>,
    keep: crate::audio_keep::AudioKeep,
    id: MeetingId,
}

/// A finished meeting on disk with both WAVs and three lines, and a runner that keeps audio.
fn keep_harness() -> KeepHarness {
    use mt_core::store::MeetingStore;
    use mt_core::store::transcript::rewrite_transcript;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
    let paths = AppPaths::for_root(&root);
    paths.ensure_dirs().expect("dirs");
    let settings = Arc::new(RwLock::new(Settings::defaults(&paths)));
    let mut index = Index::open_memory().expect("index");
    index.migrate().expect("migrate");
    let index = Arc::new(Mutex::new(index));
    let sink = Arc::new(CollectingSink::default());
    let paths_shared = Arc::new(RwLock::new(paths.clone()));
    let runner = Arc::new(ProcessingRunner::new());
    runner.configure(ProcessingDeps {
        extras: None,
        frame_text: Arc::new(crate::recording::snapshots::NoFrameText),
        paths: paths_shared.clone(),
        settings: settings.clone(),
        index: index.clone(),
        problems: Arc::new(Mutex::new(ProblemSet::new())),
        events: sink.clone(),
        hooks: Arc::new(NoopHooks),
        diarizer: Arc::new(NoDiarizer),
        on_stage: None,
        encoder: Some(Arc::new(CopyEncoder)),
        engine: Some(Arc::new(|| Some(Arc::new(FakeEngine) as Arc<dyn Engine>))),
    });

    let started = chrono::Utc::now() - chrono::Duration::minutes(10);
    let id = MeetingId::new(started);
    let mut meeting = MeetingJson::new(
        id.clone(),
        ipc::App::Teams,
        started,
        None,
        ipc::EngineKind::Orukeet,
    );
    meeting.ended_at = Some(started + chrono::Duration::seconds(2));
    meeting.duration_ms = 2000;
    meeting.streams.mic = true;
    meeting.streams.system = true;
    let store = MeetingStore::new(paths.clone());
    let dir = store.create(&meeting).expect("create");
    for wav in ["system.wav", "mic.wav"] {
        let mut w =
            mt_core::audio::WavWriter16k::create(&dir.join("audio").join(wav)).expect("wav");
        w.write(&vec![100i16; 32_000]).expect("samples");
        w.finalize().expect("finalize");
    }
    // The first pass: one line a person renamed, one the call named, one guess.
    let mut loaded = store.open(&id).expect("open");
    let renamed = loaded.speakers.key_for_user_name("Dan").expect("user");
    let named = loaded.speakers.key_for_ax_name("Priya");
    let guess = loaded
        .speakers
        .allocate(ipc::SpeakerSource::Diarization, None);
    let old =
        |seq: u32, offset_ms: u64, key: &SpeakerKey, source: ipc::SpeakerSource| TranscriptLine {
            id: SegmentId::new(Source::System, seq),
            offset_ms,
            duration_ms: 500,
            source: Source::System,
            speaker_key: key.clone(),
            speaker: None,
            speaker_source: source,
            text: format!("first pass {seq}"),
            words: vec![],
            engine: "old".into(),
            truncated: false,
            asr_text: None,
        };
    loaded.lines = vec![
        old(0, 0, &renamed, ipc::SpeakerSource::User),
        old(1, 500, &named, ipc::SpeakerSource::Ax),
        old(2, 1000, &guess, ipc::SpeakerSource::Diarization),
    ];
    rewrite_transcript(&dir, &loaded.lines).expect("transcript");
    let stats = loaded.stats();
    store
        .save_meeting_json(&dir, &mut loaded.meeting, &loaded.speakers, &stats)
        .expect("save");
    index
        .lock()
        .upsert_meeting(&loaded.meeting, &dir, false)
        .expect("row");

    let keep = crate::audio_keep::AudioKeep {
        paths: paths_shared,
        settings,
        index,
        events: sink,
        processing: runner.clone(),
    };
    KeepHarness {
        _tmp: tmp,
        paths,
        runner,
        keep,
        id,
    }
}

fn audio_names(dir: &camino::Utf8Path) -> Vec<String> {
    let mut v: Vec<String> = dir
        .join("audio")
        .read_dir_utf8()
        .expect("audio dir")
        .flatten()
        .map(|e| e.file_name().to_owned())
        .collect();
    v.sort();
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn processing_compresses_audio_and_reruns_start_from_the_kept_files() {
    use crate::audio_keep::ReprocessMode;

    let h = keep_harness();
    let dir = h.paths.meeting_dir(&h.id);

    // End of a normal processing run: both WAVs become kept files, recorded in meeting.json.
    h.runner
        .run(h.id.clone(), ProcessingStage::Finalising, false)
        .await
        .expect("queue");
    h.runner.wait_idle().await;
    assert_eq!(audio_names(&dir), ["mic.m4a", "system.m4a"]);
    let m = MeetingJson::read(&dir).expect("meeting");
    let block = m.audio.expect("audio block");
    assert_eq!(block.files.len(), 2);
    assert_eq!(block.duration_ms(), 2000);

    // Transcribe Again: a backup first, then new text from the kept audio.
    h.keep
        .check_reprocess(&h.id, ReprocessMode::Transcript, None)
        .expect("check");
    assert!(mt_core::kept_audio::has_backup(&dir));
    h.keep
        .queue_reprocess(&h.id, ReprocessMode::Transcript)
        .expect("queue");
    h.runner.wait_idle().await;
    let (lines, _) = read_transcript(&dir).expect("transcript");
    assert!(
        lines.iter().all(|l| l.text.starts_with("launch plan")),
        "the text is the new pass"
    );
    assert!(lines.iter().any(|l| l.source == Source::Mic));
    let m = MeetingJson::read(&dir).expect("meeting");
    let name_at = |offset_ms: u64| {
        let l = lines
            .iter()
            .find(|l| l.source == Source::System && l.offset_ms == offset_ms)
            .expect("line");
        m.speakers
            .iter()
            .find(|s| s.key == l.speaker_key)
            .and_then(|s| s.name.clone())
    };
    assert_eq!(name_at(100).as_deref(), Some("Dan"), "a rename survives");
    assert_eq!(
        name_at(600).as_deref(),
        Some("Priya"),
        "a name from the call survives"
    );
    // What an unnamed line ends up as is the tidy-up rules' business (covered in `retranscribe`).
    assert!(lines.iter().all(|l| !l.speaker_key.is_unresolved()));
    assert_eq!(
        audio_names(&dir),
        ["mic.m4a", "system.m4a"],
        "the working WAVs are gone again"
    );
    assert!(m.notes.iter().any(|n| n.starts_with("transcribed again")));

    // Restore Previous Transcript puts the first pass back.
    assert!(h.keep.restore_files(&h.id, None).expect("restore"));
    h.keep.queue_reindex(&h.id).expect("queue");
    h.runner.wait_idle().await;
    let (lines, _) = read_transcript(&dir).expect("transcript");
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|l| l.text.starts_with("first pass")));
    assert!(
        MeetingJson::read(&dir).expect("meeting").audio.is_some(),
        "the audio record is kept"
    );

    // Pin, then a sweep that would otherwise take it; unpin and delete by hand.
    h.keep.set_pinned(&h.id, true).expect("pin");
    h.keep.settings.write().audio_retention = mt_core::kept_audio::AudioRetention::Off;
    assert!(
        h.keep.sweep().purged.is_empty(),
        "pinned audio is not swept"
    );
    h.keep.set_pinned(&h.id, false).expect("unpin");
    assert_eq!(h.keep.sweep().purged, std::slice::from_ref(&h.id));
    assert!(audio_names(&dir).is_empty());
    assert!(dir.join("transcript.jsonl").is_file());
    assert!(matches!(
        h.keep.check_reprocess(&h.id, ReprocessMode::Speakers, None),
        Err(crate::Error::Internal(_))
    ));
}

#[tokio::test]
async fn prewarm_fills_the_engine_slot_a_recording_then_uses() {
    let h = harness();
    let deps = h.ctrl.deps().expect("deps");
    assert!(deps.engine_slot.read().is_none());
    h.ctrl.prewarm_engine().await.expect("prewarm");
    let warmed = deps.engine_slot.read().clone().expect("slot filled");
    // A second call (or a recording) keeps the same engine instead of building another server.
    h.ctrl.prewarm_engine().await.expect("prewarm again");
    let again = deps.engine_slot.read().clone().expect("slot still filled");
    assert!(Arc::ptr_eq(&warmed, &again));
}
