//! BACKEND-SPEC 7.4, Tauri-crate variant: a complete meeting folder on Linux from the real recording controller,
//! capture session, sherpa client, diarizer and processing runner, driven by the `mt-fakes` sidecars.
//!
//! Run with the fakes built and on the sidecar path:
//!
//! ```text
//! cargo build -p mt-fakes
//! MT_SIDECAR_DIR=$PWD/target/debug MT_FAKE_TIME_SCALE=0.05 cargo test -p app --no-default-features --test full_meeting
//! ```
//!
//! Without `MT_SIDECAR_DIR` (or with the fakes missing) the tests log why and pass without running: they need
//! processes that only `cargo build -p mt-fakes` produces.
//!
//! Covered here (all of 7.4):
//! - `teams_call_end_to_end`: the scripted 10-minute Teams call (observer + mic-listener fakes driving the real
//!   `DetectionService`, `on_call = always`) → `call://detected` (title, 3 participants) → recording → ≥ 40 segments
//!   from both sources → ≥ 5 frames → one recovering tap stall without `problem://raised{audio_tap}` → Teams releases
//!   the mic → `recording://grace` → `recording://finished` → finalising → diarizing → `speakers_updated` → indexing →
//!   ready; the folder assertions of step 3 (AX names first in `participants`, `transcript.md` equal to a fresh
//!   rendering of the folder, FTS `search("launch")` hits); then `meetings-mcp --check` and a scripted JSON-RPC stdio
//!   session (`initialize`, `list_meetings`, `search_transcripts`, `get_frame`) against the produced folder (step 4);
//!   then the resume variant (step 6): the same Teams pid grabs the mic again within the resume window →
//!   `recording://resumed`, `resumed_count == 1`, segment ids continue and offsets increase.
//! - `manual_meeting_produces_a_complete_folder`: manual start/stop with `keep_audio = true` (valid `system.wav` whose
//!   duration matches the audio the tap delivered).
//! - `crash_mid_recording_is_recovered_and_processed`: step 5.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_lib::detection::{DetectionContext, DetectionService};
use app_lib::events::CollectingSink;
use app_lib::hooks::{DetectionLink, NoopHooks, StaticPermissions};
use app_lib::recording::capture::SessionCaptureFactory;
use app_lib::recording::processing::{ProcessingDeps, ProcessingRunner};
use app_lib::recording::recovery;
use app_lib::recording::{
    ControllerConfig, ControllerDeps, ControllerState, RecordingController, StartArgs, StopCause,
};
use camino::{Utf8Path, Utf8PathBuf};
use mt_capture::adapters::DetectorSet;
use mt_capture::detector::DetectorConfig;
use mt_capture::mic_listener::MicListenerShared;
use mt_capture::observer::{MeetingObserverProtocol, ObserverClient, ObserverShared};
use mt_core::index::Index;
use mt_core::ipc::{self, SidebarScope};
use mt_core::paths::{
    AppPaths, ModelPaths, ORUKEET_FILES, SIDECAR_AUDIO_TAP, SIDECAR_MEETING_OBSERVER,
    SIDECAR_MIC_LISTENER, SIDECAR_SCREEN_KEYFRAMES, SIDECAR_SHERPA_DIARIZE,
    SIDECAR_SHERPA_ONLINE_WS, SidecarPaths,
};
use mt_core::problem::ProblemSet;
use mt_core::settings::Settings;
use mt_core::store::MeetingStore;
use mt_core::store::journal::{ProcessingJournal, RecordingJournal, scan_for_recovery};
use mt_core::store::markdown::{MarkdownOptions, render_transcript_md_in};
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::transcript::read_transcript;
use mt_transcribe::diarize::{DiarizeConfig, Diarizer};
use mt_transcribe::engine::Engine;
use mt_transcribe::sherpa::online::SherpaOnlineWs;
use mt_transcribe::sherpa::{ServerKind, SherpaServer, SherpaServerConfig};
use parking_lot::{Mutex, RwLock};

/// Wall time the recording runs (the fakes are time-scaled, so this is ~40 s of audio at 0.05).
const RECORD_FOR: Duration = Duration::from_secs(4);
/// Upper bound for every wait.
const DEADLINE: Duration = Duration::from_secs(90);
/// The fixtures of the scripted Teams call (shared with the `mt-capture` variant).
const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../crates/mt-capture/tests/fixtures"
);

/// The fakes read their scripts from the process environment, so the tests of this file run one at a time.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Sets (or removes) environment variables for the fakes this test spawns; call only while holding [`ENV_LOCK`].
fn set_fake_env(vars: &[(&str, Option<&str>)]) {
    for (k, v) in vars {
        // SAFETY: every test of this binary holds ENV_LOCK while it touches the environment or spawns fakes, so no
        // other thread reads or writes it concurrently.
        unsafe {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

/// The fakes' time scale (`MT_FAKE_TIME_SCALE`), set to 0.05 when the caller did not choose one.
fn time_scale() -> f64 {
    match std::env::var("MT_FAKE_TIME_SCALE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
    {
        Some(s) if s > 0.0 => s,
        _ => {
            set_fake_env(&[("MT_FAKE_TIME_SCALE", Some("0.05"))]);
            0.05
        }
    }
}

/// No scripts: every fake runs its default behaviour.
fn clear_scripts() {
    set_fake_env(&[
        ("MT_FAKE_SCRIPT_AUDIO_TAP", None),
        ("MT_FAKE_SCRIPT_SCREEN_KEYFRAMES", None),
        ("MT_FAKE_SCRIPT_MIC_LISTENER", None),
        ("MT_FAKE_SCRIPT_MEETING_OBSERVER", None),
        ("MT_FAKE_OBSERVER_AX_UNTRUSTED", None),
        ("MT_FAKE_SHERPA_READY_DELAY_MS", None),
    ]);
}

/// The fakes, or `None` (with the reason logged) when they are not on the sidecar path.
fn fake_sidecars() -> Option<SidecarPaths> {
    if std::env::var_os("MT_SIDECAR_DIR").is_none() {
        eprintln!(
            "full_meeting: MT_SIDECAR_DIR is not set; skipping (build mt-fakes and point it at target/debug)"
        );
        return None;
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
        .unwrap_or_else(|| Utf8PathBuf::from("."));
    let sidecars = SidecarPaths::discover(&exe_dir);
    for name in [
        SIDECAR_AUDIO_TAP,
        SIDECAR_SCREEN_KEYFRAMES,
        SIDECAR_SHERPA_ONLINE_WS,
        SIDECAR_SHERPA_DIARIZE,
    ] {
        if let Err(e) = sidecars.resolve(name) {
            eprintln!("full_meeting: fake {name} unavailable ({e}); skipping");
            return None;
        }
    }
    Some(sidecars)
}

/// Placeholder model files: the fakes accept any content, the presence checks need non-empty files.
fn install_fake_models(models: &ModelPaths) {
    let oru = models.orukeet_dir();
    std::fs::create_dir_all(&oru).expect("orukeet dir");
    for f in ORUKEET_FILES {
        let body: String = (0..150).map(|i| format!("t{i} {i}\n")).collect();
        std::fs::write(oru.join(f), body).expect("model file");
    }
    for p in [models.pyannote(), models.campplus()] {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("diarization dir");
        }
        std::fs::write(&p, b"fake").expect("diarization model");
    }
}

/// A 60 s, 16 kHz mono PCM16 "speech-like" wav (syllable-rate amplitude-modulated tones) for `FakeMic`.
fn write_speech_wav(path: &camino::Utf8Path) {
    const RATE: u32 = 16_000;
    let n = RATE * 60;
    let mut pcm = Vec::with_capacity(n as usize * 2);
    for i in 0..n {
        let t = f64::from(i) / f64::from(RATE);
        let envelope = (0.5 + 0.5 * (2.0 * std::f64::consts::PI * 4.0 * t).sin()).powi(2);
        let pitch = 180.0 + 40.0 * (2.0 * std::f64::consts::PI * 0.5 * t).sin();
        let v = 0.3 * envelope * (2.0 * std::f64::consts::PI * pitch * t).sin();
        pcm.extend_from_slice(&((v * f64::from(i16::MAX)) as i16).to_le_bytes());
    }
    let data_len = u32::try_from(pcm.len()).expect("size");
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm);
    std::fs::write(path, wav).expect("mic wav");
}

/// Lines that processing set aside as echo (`transcript.echo.jsonl`): the fake mic and the fake call audio say
/// the same sentences, so on a slow machine every mic line can end up there. They still count as transcribed.
fn echo_lines(dir: &camino::Utf8Path) -> Vec<mt_core::store::transcript::TranscriptLine> {
    std::fs::read_to_string(dir.join("transcript.echo.jsonl"))
        .map(|echo| {
            echo.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

struct World {
    paths: AppPaths,
    settings: Arc<RwLock<Settings>>,
    index: Arc<Mutex<Index>>,
    sink: Arc<CollectingSink>,
    runner: Arc<ProcessingRunner>,
    ctrl: Arc<RecordingController>,
}

fn config() -> ControllerConfig {
    ControllerConfig {
        grace_ms: 300,
        // The shipped value is 0 (stop at once); this run keeps a short grace so its event sequence is covered.
        grace_call_ended_ms: 300,
        resume_window_ms: 3_000,
        heartbeat_ms: 200,
        engine_ready_timeout_ms: 30_000,
        ..ControllerConfig::default()
    }
}

/// Optional parts of [`world`].
#[derive(Default)]
struct WorldOpts {
    keep_audio: bool,
    mic_listener: Option<Arc<MicListenerShared>>,
    observer: Option<ObserverShared>,
}

/// A controller wired like `AppState::bootstrap`, minus Tauri.
fn world(root: &camino::Utf8Path, sidecars: &SidecarPaths) -> World {
    world_with(root, sidecars, WorldOpts::default())
}

fn world_with(root: &camino::Utf8Path, sidecars: &SidecarPaths, opts: WorldOpts) -> World {
    let paths = AppPaths::for_root(root);
    paths.ensure_dirs().expect("dirs");
    let models = paths.model_paths();
    install_fake_models(&models);
    let mic_wav = root.join("speech.wav");
    if !mic_wav.exists() {
        write_speech_wav(&mic_wav);
    }
    let mut s = Settings::defaults(&paths);
    // `keep_audio` mirrors `audio_retention`, which is what processing reads.
    s.audio_retention = if opts.keep_audio {
        mt_core::kept_audio::AudioRetention::Forever
    } else {
        mt_core::kept_audio::AudioRetention::Off
    };
    s.keep_audio = opts.keep_audio;
    s.on_call = ipc::OnCall::Always;
    s.snapshots_enabled = true;
    s.diarize = true;
    let settings = Arc::new(RwLock::new(s));
    let mut index = Index::open_rw(&paths.db_path).expect("index");
    index.migrate().expect("migrate");
    let index = Arc::new(Mutex::new(index));
    let sink = Arc::new(CollectingSink::default());
    let problems = Arc::new(Mutex::new(ProblemSet::new()));
    let shared_paths = Arc::new(RwLock::new(paths.clone()));
    let runner = Arc::new(ProcessingRunner::new());
    let ctrl = Arc::new(RecordingController::new(sink.clone()));
    runner.configure(ProcessingDeps {
        paths: shared_paths.clone(),
        settings: settings.clone(),
        index: index.clone(),
        problems: problems.clone(),
        events: sink.clone(),
        hooks: Arc::new(NoopHooks),
        diarizer: Arc::new(Diarizer::new(DiarizeConfig::new(
            models.clone(),
            sidecars.clone(),
        ))),
        frame_text: Arc::new(app_lib::recording::snapshots::VisionText::new(
            sidecars.clone(),
        )),
        on_stage: Some(ctrl.stage_callback()),
        encoder: None,
        engine: None,
        extras: None,
    });
    let server = Arc::new(SherpaServer::new(SherpaServerConfig {
        kind: ServerKind::Online,
        models,
        sidecars: sidecars.clone(),
        cores: 2,
    }));
    ctrl.configure(
        config(),
        ControllerDeps {
            paths: shared_paths,
            settings: settings.clone(),
            index: index.clone(),
            problems,
            sidecars: sidecars.clone(),
            engine_slot: Arc::new(RwLock::new(None)),
            engine_factory: Arc::new(move |_| {
                Some(Arc::new(SherpaOnlineWs::new(server.clone())) as Arc<dyn Engine>)
            }),
            capture: Arc::new(SessionCaptureFactory::new(opts.mic_listener, opts.observer)),
            mic: Arc::new(move || {
                Box::new(mt_capture::mic::FakeMic {
                    wav: Some(mic_wav.clone()),
                    realtime: true,
                }) as Box<dyn mt_capture::mic::MicSource>
            }),
            permissions: Arc::new(StaticPermissions::ALL),
            processing: runner.clone(),
            hooks: Arc::new(NoopHooks),
            disk_probe: None,
        },
    );
    // Grace deadlines, auto-end, heartbeats and disk checks run on the controller's ticker, as in the app.
    ctrl.start_ticker();
    World {
        paths,
        settings,
        index,
        sink,
        runner,
        ctrl,
    }
}

fn count(sink: &CollectingSink, name: &str) -> usize {
    sink.names().iter().filter(|n| **n == name).count()
}

async fn wait_for(sink: &CollectingSink, name: &str, n: usize) {
    let start = Instant::now();
    while count(sink, name) < n {
        assert!(
            start.elapsed() < DEADLINE,
            "timed out waiting for {n} × {name}; got {:?}",
            sink.names()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn stages(sink: &CollectingSink) -> Vec<String> {
    sink.events
        .lock()
        .iter()
        .filter(|e| e.1 == ipc::EVENT_MEETING_PROCESSING)
        .filter_map(|e| e.2.get("stage").and_then(|s| s.as_str()).map(str::to_owned))
        .collect()
}

/// Step 3 folder assertions shared by the normal and the crash variants.
fn assert_complete_folder(
    w: &World,
    id: &mt_core::ids::MeetingId,
    keep_audio: bool,
) -> MeetingJson {
    let dir = w.paths.meeting_dir(id);
    let m = MeetingJson::read(&dir).expect("meeting.json");
    assert!(m.ended_at.is_some(), "ended_at set");
    let (lines, torn) = read_transcript(&dir).expect("transcript");
    assert!(!torn, "no torn tail after finalising");
    assert!(!lines.is_empty(), "segments were written");
    assert!(
        lines.windows(2).all(|p| p[0].offset_ms <= p[1].offset_ms),
        "transcript.jsonl is sorted"
    );
    for l in &lines {
        assert!(
            !l.speaker_key.is_unresolved(),
            "no s? key left: {:?}",
            l.speaker_key
        );
        assert!(
            m.speakers.iter().any(|s| s.key == l.speaker_key),
            "{:?} has a speaker record",
            l.speaker_key
        );
    }
    assert!(
        dir.join("transcript.md").is_file(),
        "transcript.md rendered"
    );
    if keep_audio {
        let wav = dir.join("audio/system.wav");
        let ms = mt_core::audio::wav_duration_ms(&wav)
            .unwrap_or_else(|| panic!("keep_audio=true keeps a readable {wav}"));
        assert!(ms > 0, "system.wav has audio");
    } else {
        assert!(
            !dir.join("audio/system.wav").exists(),
            "keep_audio=false removes system.wav"
        );
        assert!(
            !dir.join("audio/mic.wav").exists(),
            "keep_audio=false removes mic.wav"
        );
    }
    assert!(
        RecordingJournal::read(&dir).expect("rj").is_none(),
        "no .recording.json"
    );
    assert!(
        ProcessingJournal::read(&dir).expect("pj").is_none(),
        "no .processing.json"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .expect("read dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "no .tmp-* left: {leftovers:?}");

    let frames = mt_core::store::frames::FrameIndex::load(&dir).expect("frames.json");
    assert_eq!(
        m.frame_count as usize,
        frames.len(),
        "frame_count matches frames.json"
    );
    assert!(
        frames.frames.iter().all(|f| f.ocr_words.is_some()),
        "every kept snapshot went through the text reader"
    );

    let idx = w.index.lock();
    let rows = idx
        .list_meetings(SidebarScope::All, chrono::Utc::now(), 0)
        .expect("list");
    let row = rows.iter().find(|r| &r.id == id).expect("indexed");
    assert_eq!(row.processing, None, "processing cleared");
    m
}

/// The sherpa server takes a while to load its models: the recording starts at once, and the speech captured
/// before the server was ready is still transcribed, at its own offsets.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn speech_before_a_slow_engine_is_ready_is_transcribed() {
    let _env = ENV_LOCK.lock().await;
    let Some(sidecars) = fake_sidecars() else {
        return;
    };
    time_scale();
    clear_scripts();
    const READY_DELAY_MS: u64 = 2_500;
    set_fake_env(&[(
        "MT_FAKE_SHERPA_READY_DELAY_MS",
        Some(&READY_DELAY_MS.to_string()),
    )]);
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
    let w = world(&root, &sidecars);

    let began = Instant::now();
    let started = w.ctrl.start(StartArgs::Manual).await.expect("start");
    assert!(
        began.elapsed() < Duration::from_millis(READY_DELAY_MS / 2),
        "start waited for the engine: {:?}",
        began.elapsed()
    );
    let id = started.meeting_id.clone();
    tokio::time::sleep(Duration::from_millis(READY_DELAY_MS + 1_500)).await;
    wait_for(&w.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 2).await;
    w.ctrl.stop(StopCause::User).await.expect("stop");
    clear_scripts();
    w.ctrl.wait_processing_idle().await;

    let (mut lines, _) = read_transcript(&w.paths.meeting_dir(&id)).expect("transcript");
    // The fake mic and the fake Teams audio say the same sentences, so processing sets the mic copies aside as echo;
    // they still count as transcribed.
    if let Ok(echo) =
        std::fs::read_to_string(w.paths.meeting_dir(&id).join("transcript.echo.jsonl"))
    {
        lines.extend(echo.lines().filter_map(|l| {
            serde_json::from_str::<mt_core::store::transcript::TranscriptLine>(l).ok()
        }));
    }
    let first_mic = lines
        .iter()
        .filter(|l| l.source == ipc::Source::Mic)
        .map(|l| l.offset_ms)
        .min()
        .expect("mic segments");
    assert!(
        first_mic < READY_DELAY_MS - 1_000,
        "the speech from before the engine was ready is missing: first mic segment at {first_mic} ms"
    );
    let m = MeetingJson::read(&w.paths.meeting_dir(&id)).expect("meeting.json");
    assert!(!m.truncated, "nothing was dropped");
    assert_eq!(
        count(&w.sink, ipc::EVENT_PROBLEM_RAISED),
        0,
        "{:?}",
        w.sink.names()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manual_meeting_produces_a_complete_folder() {
    let _env = ENV_LOCK.lock().await;
    let Some(sidecars) = fake_sidecars() else {
        return;
    };
    time_scale();
    clear_scripts();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
    let w = world_with(
        &root,
        &sidecars,
        WorldOpts {
            keep_audio: true,
            ..WorldOpts::default()
        },
    );

    let started = w.ctrl.start(StartArgs::Manual).await.expect("start");
    let id = started.meeting_id.clone();
    wait_for(&w.sink, ipc::EVENT_RECORDING_STARTED, 1).await;
    tokio::time::sleep(RECORD_FOR).await;
    wait_for(&w.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 2).await;
    w.ctrl.stop(StopCause::User).await.expect("stop");
    wait_for(&w.sink, ipc::EVENT_MEETING_READY, 1).await;
    w.ctrl.wait_processing_idle().await;
    assert_eq!(w.ctrl.state(), ControllerState::Idle);

    // Event order (7.4 step 2, manual variant).
    let names = w.sink.names();
    let pos = |n: &str| {
        names
            .iter()
            .position(|x| *x == n)
            .unwrap_or_else(|| panic!("{n} missing: {names:?}"))
    };
    assert!(pos(ipc::EVENT_RECORDING_STARTED) < pos(ipc::EVENT_TRANSCRIPT_SEGMENT));
    assert!(pos(ipc::EVENT_RECORDING_FINISHED) < pos(ipc::EVENT_MEETING_PROCESSING));
    assert!(pos(ipc::EVENT_MEETING_PROCESSING) < pos(ipc::EVENT_MEETING_READY));
    let st = stages(&w.sink);
    assert_eq!(
        st.first().map(String::as_str),
        Some("finalising"),
        "stages: {st:?}"
    );
    assert!(st.iter().any(|s| s == "diarizing"), "stages: {st:?}");
    assert!(st.iter().any(|s| s == "indexing"), "stages: {st:?}");
    assert!(
        pos(ipc::EVENT_MEETING_SPEAKERS_UPDATED) < pos(ipc::EVENT_MEETING_READY),
        "diarization relabels before ready: {names:?}"
    );
    assert_eq!(
        count(&w.sink, ipc::EVENT_PROBLEM_RAISED),
        0,
        "a clean run raises nothing: {names:?}"
    );

    let m = assert_complete_folder(&w, &id, true);
    assert!(m.streams.mic && m.streams.system, "both audio streams seen");
    // keep_audio=true: the header was finalised, and the duration it states matches the samples on disk (±2 %).
    // (The time-scaled fake tap delivers audio faster than wall time, so the wall-clock duration is no reference.)
    let wav = w.paths.meeting_dir(&id).join("audio/system.wav");
    let header_ms = mt_core::audio::wav_duration_ms(&wav).expect("system.wav header");
    let data_bytes = std::fs::metadata(&wav)
        .expect("system.wav")
        .len()
        .saturating_sub(44);
    let data_ms = data_bytes / 32; // 16 kHz mono PCM16
    let diff = header_ms.abs_diff(data_ms) as f64;
    assert!(
        header_ms > 0 && diff <= data_ms as f64 * 0.02,
        "system.wav header says {header_ms} ms, data holds {data_ms} ms"
    );
    let (mut lines, _) = read_transcript(&w.paths.meeting_dir(&id)).expect("transcript");
    lines.extend(echo_lines(&w.paths.meeting_dir(&id)));
    assert!(
        lines.iter().any(|l| l.source == ipc::Source::Mic)
            && lines.iter().any(|l| l.source == ipc::Source::System),
        "segments from both sources: {:?}; events: {:?}",
        lines
            .iter()
            .map(|l| (l.source, l.id.clone(), l.offset_ms))
            .collect::<Vec<_>>(),
        w.sink.names()
    );
    drop(w.settings);
    drop(w.runner);
}

#[test]
fn crash_mid_recording_is_recovered_and_processed() {
    let _env = ENV_LOCK.blocking_lock();
    let Some(sidecars) = fake_sidecars() else {
        return;
    };
    time_scale();
    clear_scripts();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");

    // First "process": record, then kill every task by dropping the runtime (no stop(), no finish()).
    let id = {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let id = rt.block_on(async {
            let w = world(&root, &sidecars);
            let started = w.ctrl.start(StartArgs::Manual).await.expect("start");
            wait_for(&w.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, 1).await;
            // Let at least one heartbeat land.
            tokio::time::sleep(Duration::from_millis(600)).await;
            started.meeting_id
        });
        rt.shutdown_timeout(Duration::from_millis(500));
        id
    };
    let paths = AppPaths::for_root(&root);
    assert!(
        RecordingJournal::read(&paths.meeting_dir(&id))
            .expect("journal")
            .is_some(),
        "the crash leaves .recording.json"
    );

    // Second "process": recovery scan, recover, process to ready.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let w = world(&root, &sidecars);
        let items = {
            let idx = w.index.lock();
            scan_for_recovery(&w.paths, &idx, &|_| false).expect("scan")
        };
        assert!(
            items.iter().any(|i| matches!(i, mt_core::store::journal::RecoveryItem::UnfinishedRecording { id: rid, .. } if *rid == id)),
            "scan finds the unfinished recording: {items:?}"
        );
        let mut index = Index::open_rw(&w.paths.db_path).expect("index");
        let actions = recovery::recover(&w.paths, &mut index, items)
            .await
            .expect("recover");
        drop(index);
        // `FinishedRecording` is what makes the app emit `meeting://recovered` (state.rs bootstrap).
        assert!(
            actions.iter().any(|a| matches!(a, recovery::RecoveryAction::FinishedRecording { id: rid } if *rid == id)),
            "the unfinished recording is finished: {actions:?}"
        );
        // The crash left system.wav without a final header; recovery repaired it before processing.
        let wav = w.paths.meeting_dir(&id).join("audio/system.wav");
        let header_ms = mt_core::audio::wav_duration_ms(&wav).expect("repaired system.wav header");
        let data_ms = std::fs::metadata(&wav).expect("system.wav").len().saturating_sub(44) / 32;
        assert!(
            header_ms > 0 && header_ms.abs_diff(data_ms) as f64 <= data_ms as f64 * 0.02,
            "repaired header says {header_ms} ms, data holds {data_ms} ms"
        );
        let meeting = MeetingJson::read(&w.paths.meeting_dir(&id)).expect("meeting.json");
        assert!(meeting.recovered, "recovered: true before processing");
        let mut queued = 0;
        for a in &actions {
            if let Some(job) = recovery::processing_job(a) {
                w.runner.enqueue(job).expect("enqueue");
                queued += 1;
            }
        }
        assert_eq!(queued, 1, "one processing job: {actions:?}");
        wait_for(&w.sink, ipc::EVENT_MEETING_READY, 1).await;
        w.runner.wait_idle().await;
        let m = assert_complete_folder(&w, &id, false);
        assert!(m.recovered, "meeting.json says recovered");
    });
    rt.shutdown_timeout(Duration::from_millis(500));
}

/// The fake sidecars plus the two app-lifetime helpers the Teams variant needs.
fn teams_sidecars() -> Option<SidecarPaths> {
    let sidecars = fake_sidecars()?;
    for name in [SIDECAR_MIC_LISTENER, SIDECAR_MEETING_OBSERVER] {
        if let Err(e) = sidecars.resolve(name) {
            eprintln!("full_meeting: fake {name} unavailable ({e}); skipping");
            return None;
        }
    }
    Some(sidecars)
}

/// `meetings-mcp` next to the fakes (`cargo test --workspace` builds it into the same target dir).
fn mcp_binary() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("MT_SIDECAR_DIR")?;
    let bin = std::path::Path::new(&dir).join("meetings-mcp");
    if bin.is_file() {
        Some(bin)
    } else {
        eprintln!(
            "full_meeting: {} missing (build it with `cargo build -p mt-mcp`); skipping the MCP round trip",
            bin.display()
        );
        None
    }
}

/// 7.4 step 4: `--check`, then one scripted JSON-RPC session over stdio. Every stdout line must be a JSON-RPC 2.0
/// message; returns the responses by id.
fn mcp_round_trip(bin: &std::path::Path, root: &Utf8Path, id: &mt_core::ids::MeetingId) {
    let out = Command::new(bin)
        .args(["--root", root.as_str(), "--check"])
        .env("MT_SUPPORT_DIR", root.as_str())
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .output()
        .expect("run meetings-mcp --check");
    assert_eq!(out.status.code(), Some(0), "--check exit");
    let check: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("--check prints one JSON object");
    assert_eq!(check["ok"], true, "{check}");
    assert_eq!(check["meetings"], 1, "{check}");

    let mut child = Command::new(bin)
        .args(["--root", root.as_str()])
        .env("MT_SUPPORT_DIR", root.as_str())
        .env("RUST_LOG", "warn")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn meetings-mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let requests = [
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"full-meeting-test","version":"0"}}}),
        serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_meetings","arguments":{}}}),
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_transcripts","arguments":{"query":"launch"}}}),
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_frame","arguments":{"id":id.as_str(),"frame":0}}}),
    ];
    for r in &requests {
        writeln!(stdin, "{r}").expect("write request");
    }
    stdin.flush().expect("flush");
    let mut responses = std::collections::BTreeMap::new();
    for line in stdout.lines() {
        let line = line.expect("read stdout");
        let v: serde_json::Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("stdout line is not JSON ({e}): {line}"));
        assert_eq!(v["jsonrpc"], "2.0", "{v}");
        if let Some(n) = v["id"].as_u64() {
            assert!(v.get("error").is_none(), "request {n} failed: {v}");
            responses.insert(n, v);
        }
        if responses.len() == 4 {
            break;
        }
    }
    drop(stdin); // EOF: the server exits.
    let status = child.wait().expect("wait meetings-mcp");
    assert!(status.success(), "meetings-mcp exit {status:?}");

    assert_eq!(
        responses[&1]["result"]["serverInfo"]["name"],
        "meetings-mcp"
    );
    let text = |n: u64| -> String {
        let r = &responses[&n]["result"];
        assert_ne!(r["isError"], true, "tool {n} error: {r}");
        r["content"]
            .as_array()
            .expect("content")
            .iter()
            .filter_map(|c| c["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(text(2).contains(id.as_str()), "list_meetings: {}", text(2));
    assert!(
        text(3).contains(id.as_str()) && text(3).to_lowercase().contains("launch"),
        "search_transcripts: {}",
        text(3)
    );
    let image = responses[&4]["result"]["content"]
        .as_array()
        .expect("content")
        .iter()
        .find(|c| c["type"] == "image")
        .cloned()
        .expect("get_frame returns an image");
    assert_eq!(image["mimeType"], "image/jpeg");
    assert!(image["data"].as_str().is_some_and(|d| d.len() > 100));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn teams_call_end_to_end() {
    let _env = ENV_LOCK.lock().await;
    let Some(sidecars) = teams_sidecars() else {
        return;
    };
    let scale = time_scale();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");

    // 7.4 step 1: the tap streams 3 min, then stalls 8 s of *real* time (the watchdog runs on real time); the
    // restarted helper streams normally. Teams grabs the mic at 5 s and releases it at 10 min (scaled).
    let stall_ms = (8_000.0 / scale) as u64;
    let tap_script = root.join("tap.json");
    std::fs::write(
        &tap_script,
        format!(
            r#"{{"runs": [[{{"step":"start_after_ms","ms":200}},{{"step":"emit_chunks","n":1800,"rms":0.08}},{{"step":"stall_ms","ms":{stall_ms}}}], []]}}"#
        ),
    )
    .expect("tap script");
    let observer_fixture = format!("{FIXTURES}/teams-call-10min.observer.json");
    let mic_fixture = format!("{FIXTURES}/teams-call-10min.miclistener.json");
    clear_scripts();
    set_fake_env(&[
        ("MT_FAKE_SCRIPT_AUDIO_TAP", Some(tap_script.as_str())),
        ("MT_FAKE_SCRIPT_MIC_LISTENER", Some(&mic_fixture)),
        ("MT_FAKE_SCRIPT_MEETING_OBSERVER", Some(&observer_fixture)),
    ]);

    // App-lifetime helpers, detection and the controller, wired like `AppState::bootstrap`.
    let listener = MicListenerShared::start(sidecars.clone(), [std::process::id()]);
    let observer: ObserverShared = Arc::new(ObserverClient::start(
        sidecars.clone(),
        MeetingObserverProtocol {
            bundle_prefixes: DetectorConfig::default().bundle_prefixes,
            self_pid: std::process::id(),
            ax: true,
            adapter_path: None,
            diagnostics_dir: None,
        },
    ));
    let w = world_with(
        &root,
        &sidecars,
        WorldOpts {
            keep_audio: false,
            mic_listener: Some(listener.clone()),
            observer: Some(observer.clone()),
        },
    );
    let detection = Arc::new(DetectionService::new(
        // The scripted call runs 20x fast but the detector's timers do not: with the shipped 1 s confirm the
        // script's last lines, which the fakes keep emitting for real seconds after the hang-up, would fall
        // after the end. 5 s keeps the script whole; the shipped value has its own detector test.
        DetectorSet::teams_only(DetectorConfig {
            call_end_confirm_ms: 5_000,
            ..DetectorConfig::default()
        }),
        Some(listener.clone()),
        Some(observer.clone()),
        w.sink.clone(),
    ));
    let link: Arc<dyn DetectionLink> = detection.clone();
    w.ctrl.set_detection_link(Arc::downgrade(&link));
    detection.attach(DetectionContext {
        settings: w.settings.clone(),
        permissions: Arc::new(StaticPermissions::ALL),
        hooks: Arc::new(NoopHooks),
        controller: Arc::downgrade(&w.ctrl),
    });
    detection.start();

    // The whole call (10 scaled minutes) plus grace and processing.
    let call_deadline = DEADLINE + Duration::from_secs_f64(600.0 * scale);
    let started = Instant::now();
    while count(&w.sink, ipc::EVENT_MEETING_READY) < 1 {
        assert!(
            started.elapsed() < call_deadline,
            "the Teams call never reached ready: {:?}",
            w.sink.names()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    w.ctrl.wait_processing_idle().await;

    // 7.4 step 2: the event sequence.
    let names = w.sink.names();
    let pos = |n: &str| {
        names
            .iter()
            .position(|x| *x == n)
            .unwrap_or_else(|| panic!("{n} missing: {names:?}"))
    };
    let detected = w
        .sink
        .events
        .lock()
        .iter()
        .find(|e| e.1 == ipc::EVENT_CALL_DETECTED)
        .map(|e| e.2.clone())
        .expect("call://detected");
    assert_eq!(detected["title"], "Q4 planning sync", "{detected}");
    assert_eq!(detected["participant_count"], 3, "{detected}");
    assert!(pos(ipc::EVENT_CALL_DETECTED) < pos(ipc::EVENT_RECORDING_STARTED));
    let segments = count(&w.sink, ipc::EVENT_TRANSCRIPT_SEGMENT);
    assert!(segments >= 40, "≥ 40 segments, got {segments}");
    let frames_kept = count(&w.sink, ipc::EVENT_FRAMES_KEPT);
    assert!(frames_kept >= 5, "≥ 5 frames, got {frames_kept}");
    let raised: Vec<serde_json::Value> = w
        .sink
        .events
        .lock()
        .iter()
        .filter(|e| e.1 == ipc::EVENT_PROBLEM_RAISED)
        .map(|e| e.2.clone())
        .collect();
    assert!(
        !raised.iter().any(|p| p["code"] == "audio_tap"),
        "a recovering tap restart must not raise audio_tap: {raised:?}"
    );
    assert!(pos(ipc::EVENT_RECORDING_STARTED) < pos(ipc::EVENT_RECORDING_GRACE));
    assert!(pos(ipc::EVENT_RECORDING_GRACE) < pos(ipc::EVENT_RECORDING_FINISHED));
    assert!(pos(ipc::EVENT_RECORDING_FINISHED) < pos(ipc::EVENT_MEETING_PROCESSING));
    let st = stages(&w.sink);
    let stage_pos = |s: &str| {
        st.iter()
            .position(|x| x == s)
            .unwrap_or_else(|| panic!("stage {s} missing: {st:?}"))
    };
    assert!(stage_pos("finalising") < stage_pos("diarizing"), "{st:?}");
    assert!(stage_pos("diarizing") < stage_pos("indexing"), "{st:?}");
    assert!(pos(ipc::EVENT_MEETING_SPEAKERS_UPDATED) < pos(ipc::EVENT_MEETING_READY));

    // 7.4 step 3: the folder.
    let id = {
        let rows = w
            .index
            .lock()
            .list_meetings(SidebarScope::All, chrono::Utc::now(), 0)
            .expect("list");
        assert_eq!(rows.len(), 1, "one meeting: {rows:?}");
        rows[0].id.clone()
    };
    let m = assert_complete_folder(&w, &id, false);
    assert_eq!(m.title.as_deref(), Some("Q4 planning sync"));
    assert!(
        m.streams.mic && m.streams.system && m.streams.snapshots && m.streams.names,
        "{:?}",
        m.streams
    );
    assert!(
        m.participants.len() >= 2
            && m.participants[..2]
                .iter()
                .all(|p| p == "Priya Natarajan" || p == "Jon Doe"),
        "the two AX speakers lead participants: {:?}",
        m.participants
    );
    let dir = w.paths.meeting_dir(&id);
    let jpgs = |sub: &str| {
        std::fs::read_dir(dir.join(sub))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().ends_with(".jpg"))
                    .count()
            })
            .unwrap_or(0)
    };
    assert_eq!(jpgs("frames"), m.frame_count as usize, "frames/*.jpg");
    assert_eq!(
        jpgs("frames/thumbs"),
        m.frame_count as usize,
        "frames/thumbs/*.jpg"
    );
    let store = MeetingStore::new(w.paths.clone());
    let loaded = store.open(&id).expect("open");
    let expected_md = render_transcript_md_in(
        &loaded.meeting,
        &loaded.speakers,
        &loaded.lines,
        &loaded.frames,
        &MarkdownOptions::default(),
        Some(&loaded.dir),
    );
    let md = std::fs::read_to_string(dir.join("transcript.md")).expect("transcript.md");
    assert_eq!(
        md, expected_md,
        "transcript.md is the rendering of the folder"
    );
    assert!(md.contains("Q4 planning sync"));
    let found = w
        .index
        .lock()
        .search("launch", SidebarScope::All, 20, chrono::Utc::now(), 0)
        .expect("search");
    assert!(
        found.hits >= 1 && found.groups.iter().any(|g| g.meeting.id == id),
        "FTS finds \"launch\": {found:?}"
    );

    // 7.4 step 4: the MCP server over the produced folder.
    if let Some(bin) = mcp_binary() {
        mcp_round_trip(&bin, &root, &id);
    }

    // 7.4 step 6: Teams grabs the mic again (same pid) within the resume window → the meeting resumes.
    let set_aside_before = echo_lines(&loaded.dir);
    let last_seq_before = loaded
        .lines
        .iter()
        .chain(set_aside_before.iter())
        .map(|l| (l.source, l.id.clone()))
        .collect::<Vec<_>>();
    let last_offset_before = loaded
        .lines
        .iter()
        .chain(set_aside_before.iter())
        .map(|l| l.offset_ms)
        .max()
        .unwrap_or(0);
    // The detector's `Cooldown → Rejoined` arrow (MIC_START of the same Teams pid) is covered by the mt-capture
    // detector tests; here its output is routed exactly as the input loop would route it.
    detection.route(mt_capture::detector::DetectorOutput::Rejoined {
        call_id: detected_call_id(&detected),
    });
    wait_for(&w.sink, ipc::EVENT_RECORDING_RESUMED, 1).await;
    let before = count(&w.sink, ipc::EVENT_TRANSCRIPT_SEGMENT);
    wait_for(&w.sink, ipc::EVENT_TRANSCRIPT_SEGMENT, before + 2).await;
    w.ctrl.stop(StopCause::User).await.expect("stop resumed");
    wait_for(&w.sink, ipc::EVENT_MEETING_READY, 2).await;
    w.ctrl.wait_processing_idle().await;
    let loaded2 = store.open(&id).expect("open after resume");
    assert_eq!(loaded2.meeting.resumed_count, 1, "resumed_count");
    let set_aside = echo_lines(&loaded2.dir);
    let new_lines: Vec<_> = loaded2
        .lines
        .iter()
        .chain(set_aside.iter())
        .filter(|l| {
            !last_seq_before
                .iter()
                .any(|(s, i)| *s == l.source && *i == l.id)
        })
        .collect();
    assert!(
        !new_lines.is_empty(),
        "the resumed part added segments; segment events after the resume: {:?}; lines before: {:?}; lines after: {:?}",
        w.sink
            .events
            .lock()
            .iter()
            .filter(|e| e.1 == ipc::EVENT_TRANSCRIPT_SEGMENT)
            .skip(before)
            .map(|e| e.2.to_string())
            .collect::<Vec<_>>(),
        last_seq_before,
        loaded2
            .lines
            .iter()
            .map(|l| (l.source, l.id.clone(), l.offset_ms))
            .collect::<Vec<_>>()
    );
    assert!(
        new_lines.iter().all(|l| l.offset_ms >= last_offset_before),
        "resumed offsets continue after the first part"
    );
    let ids: std::collections::HashSet<_> = loaded2.lines.iter().map(|l| l.id.clone()).collect();
    assert_eq!(
        ids.len(),
        loaded2.lines.len(),
        "segment ids stay unique across the resume"
    );

    detection.shutdown();
    drop(w.runner);
    listener.stop().await.expect("listener stop");
    if let Ok(o) = Arc::try_unwrap(observer) {
        o.stop().await.expect("observer stop");
    }
    clear_scripts();
}

fn detected_call_id(detected: &serde_json::Value) -> mt_core::ids::CallId {
    serde_json::from_value(detected["call_id"].clone()).expect("call_id")
}
