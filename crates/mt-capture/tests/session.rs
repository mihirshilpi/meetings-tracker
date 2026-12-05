//! `CaptureSession` with fakes (BACKEND-SPEC 7.2 `session`): a 30 s (scaled) session yields PCM for both sources,
//! 3 frames, `streams_seen` all true, and `stop()` returns within the stop budgets.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{EnvGuard, ensure_scale, env_lock, scaled, sidecars};
use mt_capture::mic::FakeMic;
use mt_capture::mic_listener::MicListenerShared;
use mt_capture::observer::{MeetingObserverProtocol, ObserverClient};
use mt_capture::screen_frames::ScreenFramesProtocol;
use mt_capture::session::{CaptureConfig, CaptureEvent, CaptureSession, StreamKind};
use mt_core::ids::MeetingId;
use mt_core::ipc::Source;

fn collect(
    mut rx: tokio::sync::mpsc::Receiver<CaptureEvent>,
) -> tokio::task::JoinHandle<Vec<CaptureEvent>> {
    tokio::spawn(async move {
        let mut v = Vec::new();
        while let Some(ev) = rx.recv().await {
            v.push(ev);
        }
        v
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thirty_second_session_with_every_stream() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[
        ("MT_FAKE_SCRIPT_AUDIO_TAP", None),
        (
            "MT_FAKE_SCRIPT_SCREEN_KEYFRAMES",
            Some(
                r#"[{"step":"frame","at_ms":500,"reason":"first"},{"step":"frame","at_ms":10000,"reason":"change"},
                    {"step":"frame","at_ms":20000,"reason":"heartbeat"}]"#,
            ),
        ),
        (
            "MT_FAKE_SCRIPT_MIC_LISTENER",
            Some(r#"[{"step":"cap","mode":"pid"},{"step":"start","pid":4830,"at_ms":100}]"#),
        ),
        (
            "MT_FAKE_SCRIPT_MEETING_OBSERVER",
            Some(
                r#"[{"at_ms":0,"emit":{"type":"roster","source":"tiles","participants":[{"name":"Ada"},{"name":"Linus"}],"count":2,"truncated":false}},
                    {"at_ms":200,"emit":{"type":"windows","owner_pid":4242,"call_window":null,"sharing":"local"}}]"#,
            ),
        ),
        ("MT_FAKE_OBSERVER_AX_UNTRUSTED", None),
    ]);
    let dir = tempfile::tempdir().expect("tempdir");
    let meeting_dir = camino::Utf8PathBuf::from_path_buf(dir.path().join("meeting")).expect("utf8");
    let started_at = chrono::Utc::now();
    let listener = MicListenerShared::start(sidecars(), []);
    let observer = Arc::new(ObserverClient::start(
        sidecars(),
        MeetingObserverProtocol {
            bundle_prefixes: vec!["com.microsoft.teams".into()],
            self_pid: std::process::id(),
            ax: true,
            adapter_path: None,
            diagnostics_dir: None,
        },
    ));
    let cfg = CaptureConfig {
        meeting_dir: meeting_dir.clone(),
        meeting_id: MeetingId::new(started_at),
        started_at,
        t0: Instant::now(),
        sidecars: sidecars(),
        snapshots: Some(ScreenFramesProtocol::for_meeting(
            meeting_dir.join("frames"),
            started_at.timestamp_millis(),
            5_000,
            0.1,
            "com.mihirshilpi.meetingstracker",
        )),
        names: true,
        mic: Some(Box::new(FakeMic {
            wav: Some(common::fixture("tone-16k-5s.wav")),
            realtime: true,
        })),
        system_audio: true,
        keep_mic_wav: false,
        own_bundle_id: "com.mihirshilpi.meetingstracker".into(),
        echo_cancellation: Default::default(),
    };
    let (session, rx) = CaptureSession::start(cfg, Some(listener.clone()), Some(observer.clone()))
        .await
        .expect("start");
    let events = collect(rx);
    tokio::time::sleep(scaled(30_000).max(Duration::from_millis(1_500))).await;
    // Levels are live while recording.
    let levels = session.levels().lock().sample();
    assert_eq!(levels.bars.len(), 24);

    let t = Instant::now();
    let stats = session.stop().await.expect("stop");
    let stop_took = t.elapsed();
    // Tap SIGTERM grace 5 s and frames EOF grace 3 s run in parallel; cooperative fakes exit at once.
    assert!(
        stop_took < Duration::from_secs(5),
        "stop took {stop_took:?}"
    );
    let events = events.await.expect("collector");

    assert!(
        stats.streams_seen.mic && stats.streams_seen.system,
        "{stats:?}"
    );
    assert!(
        stats.streams_seen.snapshots && stats.streams_seen.names,
        "{stats:?}"
    );
    assert_eq!(stats.frames, 3, "{stats:?}");
    assert!(stats.mic_wav_bytes > 0 && stats.system_wav_bytes > 0);

    let pcm = |src: Source| {
        events
            .iter()
            .filter(|e| matches!(e, CaptureEvent::Pcm { source, .. } if *source == src))
            .count()
    };
    assert!(
        pcm(Source::Mic) >= 10 && pcm(Source::System) >= 10,
        "mic {} system {}",
        pcm(Source::Mic),
        pcm(Source::System)
    );
    // Offsets are monotonic per source.
    for src in [Source::Mic, Source::System] {
        let offs: Vec<u64> = events
            .iter()
            .filter_map(|e| match e {
                CaptureEvent::Pcm {
                    source, offset_ms, ..
                } if *source == src => Some(*offset_ms),
                _ => None,
            })
            .collect();
        assert!(
            offs.windows(2).all(|w| w[1] > w[0]),
            "{src:?} offsets not increasing"
        );
    }
    let frames: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, CaptureEvent::FrameKept { .. }))
        .collect();
    assert_eq!(frames.len(), 3);
    for kind in [
        StreamKind::Mic,
        StreamKind::System,
        StreamKind::Snapshots,
        StreamKind::Names,
    ] {
        assert!(
            events
                .iter()
                .any(|e| matches!(e, CaptureEvent::StreamUp(k) if *k == kind)),
            "no StreamUp({kind:?})"
        );
    }
    assert!(
        events
            .iter()
            .any(|e| matches!(e, CaptureEvent::ExternalMic(_)))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, CaptureEvent::Observer(_)))
    );
    assert!(
        !events.iter().any(|e| matches!(e, CaptureEvent::Problem(_))),
        "unexpected problem: {:?}",
        events
            .iter()
            .filter(|e| matches!(e, CaptureEvent::Problem(_)))
            .collect::<Vec<_>>()
    );
    // The frames landed in the meeting folder.
    let jpgs = std::fs::read_dir(meeting_dir.join("frames"))
        .expect("frames dir")
        .filter(|e| {
            e.as_ref()
                .is_ok_and(|e| e.file_name().to_string_lossy().ends_with(".jpg"))
        })
        .count();
    assert_eq!(jpgs, 3);

    listener.stop().await.expect("listener stop");
    match Arc::try_unwrap(observer) {
        Ok(o) => o.stop().await.expect("observer stop"),
        Err(_) => panic!("observer still shared after the session stopped"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_sidecars_degrade_to_problems_not_errors() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let dir = tempfile::tempdir().expect("tempdir");
    let meeting_dir = camino::Utf8PathBuf::from_path_buf(dir.path().join("m")).expect("utf8");
    let started_at = chrono::Utc::now();
    let nowhere = mt_core::paths::SidecarPaths {
        dir: camino::Utf8PathBuf::from("/nonexistent-mt-sidecars"),
        host_suffix: "",
    };
    let cfg = CaptureConfig {
        meeting_dir: meeting_dir.clone(),
        meeting_id: MeetingId::new(started_at),
        started_at,
        t0: Instant::now(),
        sidecars: nowhere,
        snapshots: Some(ScreenFramesProtocol::for_meeting(
            meeting_dir.join("frames"),
            started_at.timestamp_millis(),
            5_000,
            0.1,
            "x",
        )),
        names: false,
        mic: None,
        system_audio: true,
        keep_mic_wav: false,
        own_bundle_id: "x".into(),
        echo_cancellation: Default::default(),
    };
    let (session, rx) = CaptureSession::start(cfg, None, None)
        .await
        .expect("start never fails on sidecars");
    let events = collect(rx);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let stats = session.stop().await.expect("stop");
    let events = events.await.expect("collector");
    assert!(!stats.streams_seen.system && !stats.streams_seen.snapshots);
    let problems: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            CaptureEvent::Problem(p) => Some(*p),
            _ => None,
        })
        .collect();
    assert!(
        problems.contains(&mt_core::ipc::ProblemCode::AudioTap),
        "{events:?}"
    );
    assert!(
        problems.contains(&mt_core::ipc::ProblemCode::FramesSidecar),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        CaptureEvent::StreamDown {
            kind: StreamKind::System,
            permanent: true,
            ..
        }
    )));
}

/// BACKEND-SPEC 3.6 low disk: snapshots pause (helper stopped on purpose, no problem raised, audio continues) and
/// `resume_stream(Snapshots)` brings them back. `presenting_command` is `Send + 'static` and reports `NotRunning`
/// while paused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn snapshots_pause_and_resume_without_a_problem() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[
        ("MT_FAKE_SCRIPT_AUDIO_TAP", None),
        (
            "MT_FAKE_SCRIPT_SCREEN_KEYFRAMES",
            Some(r#"[{"step":"frame","at_ms":100,"reason":"first"}]"#),
        ),
    ]);
    let dir = tempfile::tempdir().expect("tempdir");
    let meeting_dir = camino::Utf8PathBuf::from_path_buf(dir.path().join("m")).expect("utf8");
    let started_at = chrono::Utc::now();
    let cfg = CaptureConfig {
        meeting_dir: meeting_dir.clone(),
        meeting_id: MeetingId::new(started_at),
        started_at,
        t0: Instant::now(),
        sidecars: sidecars(),
        snapshots: Some(ScreenFramesProtocol::for_meeting(
            meeting_dir.join("frames"),
            started_at.timestamp_millis(),
            5_000,
            0.1,
            "com.mihirshilpi.meetingstracker",
        )),
        names: false,
        mic: None,
        system_audio: true,
        keep_mic_wav: false,
        own_bundle_id: "com.mihirshilpi.meetingstracker".into(),
        echo_cancellation: Default::default(),
    };
    let (mut session, rx) = CaptureSession::start(cfg, None, None).await.expect("start");
    let events = collect(rx);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(session.snapshots_running().await);
    // The future must be spawnable: this fails to compile if it borrows the (non-Sync) session.
    let cmd = session.presenting_command(mt_capture::screen_frames::PresentingMode::On);
    tokio::spawn(cmd)
        .await
        .expect("join")
        .expect("presenting on while running");

    session.pause_snapshots().await.expect("pause");
    assert!(!session.snapshots_running().await);
    let err = session
        .presenting_command(mt_capture::screen_frames::PresentingMode::Off)
        .await;
    assert!(err.is_err(), "no helper while paused");
    tokio::time::sleep(Duration::from_millis(300)).await;
    session
        .resume_stream(StreamKind::Snapshots)
        .await
        .expect("resume");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(session.snapshots_running().await);
    let stats = session.stop().await.expect("stop");
    let events = events.await.expect("collector");
    assert!(stats.system_wav_bytes > 0, "audio kept running: {stats:?}");
    assert!(
        !events.iter().any(|e| matches!(e, CaptureEvent::Problem(_))),
        "a deliberate pause raises nothing: {events:?}"
    );
    let ups = events
        .iter()
        .filter(|e| matches!(e, CaptureEvent::StreamUp(StreamKind::Snapshots)))
        .count();
    assert!(
        ups >= 2,
        "helper came back after the pause ({ups} StreamUp)"
    );
}
