//! BACKEND-SPEC 7.4, `mt-capture` variant: a scripted 10-minute Teams call (compressed by `MT_FAKE_TIME_SCALE`)
//! driven through the real mic-listener and observer clients, the `TeamsDetector` and a `CaptureSession`, stopping
//! at the capture-level assertions (PCM, frames, `streams_seen`) without transcription.
//!
//! Timeline (fixtures `teams-call-10min.*`): Teams grabs the mic at 5 s, the call window "Q4 planning sync" appears
//! at 6 s, a roster of 3 names at 10 s, the active speaker alternates every 20 s, the user presents from 4 to 5 min,
//! the tap stalls once at 3 min (longer than the 6 s real-time watchdog), Teams releases the mic at 10 min and the
//! call window closes.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{EnvGuard, ensure_scale, env_lock, scale, sidecars};
use mt_capture::detector::{DetectorConfig, DetectorInput, DetectorOutput, TeamsDetector};
use mt_capture::mic::FakeMic;
use mt_capture::mic_listener::MicListenerShared;
use mt_capture::observer::{MeetingObserverProtocol, ObserverClient, ObserverEvent};
use mt_capture::screen_frames::ScreenFramesProtocol;
use mt_capture::session::{CaptureConfig, CaptureEvent, CaptureSession, StreamKind};
use mt_core::ids::MeetingId;
use mt_core::ipc::{ProblemCode, Source};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_minute_teams_call_capture() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let dir = tempfile::tempdir().expect("tempdir");
    // The tap streams until 3 min, then stalls 8 s of *real* time (the watchdog runs on real time); the restarted
    // helper streams normally.
    let stall_ms = (8_000.0 / scale()) as u64;
    let tap_script = dir.path().join("tap.json");
    std::fs::write(
        &tap_script,
        format!(
            r#"{{"runs": [[{{"step":"start_after_ms","ms":200}},{{"step":"emit_chunks","n":1800,"rms":0.08}},{{"step":"stall_ms","ms":{stall_ms}}}], []]}}"#
        ),
    )
    .expect("tap script");
    let observer_fixture = common::fixture("teams-call-10min.observer.json");
    let mic_fixture = common::fixture("teams-call-10min.miclistener.json");
    let _e = EnvGuard::set(&[
        (
            "MT_FAKE_SCRIPT_AUDIO_TAP",
            Some(tap_script.to_str().expect("utf8")),
        ),
        ("MT_FAKE_SCRIPT_SCREEN_KEYFRAMES", None),
        ("MT_FAKE_SCRIPT_MIC_LISTENER", Some(mic_fixture.as_str())),
        (
            "MT_FAKE_SCRIPT_MEETING_OBSERVER",
            Some(observer_fixture.as_str()),
        ),
        ("MT_FAKE_OBSERVER_AX_UNTRUSTED", None),
    ]);

    // App-lifetime helpers.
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
    let mut mic_rx = listener.subscribe();
    let mut obs_rx = observer.subscribe();
    let mut detector = TeamsDetector::new(DetectorConfig::default());

    let mut session: Option<CaptureSession> = None;
    let mut collector: Option<tokio::task::JoinHandle<Vec<CaptureEvent>>> = None;
    let mut detected = None;
    let mut ended = false;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let deadline =
        Instant::now() + Duration::from_secs_f64(600.0 * scale()) + Duration::from_secs(30);

    while !ended && Instant::now() < deadline {
        let outputs = tokio::select! {
            r = mic_rx.recv() => match r {
                Ok(state) => detector.step_at(Instant::now(), DetectorInput::ExternalMic(&state)),
                Err(_) => Vec::new(),
            },
            r = obs_rx.recv() => match r {
                Ok(ObserverEvent::Apps { apps }) => detector.step_at(Instant::now(), DetectorInput::Apps(&apps)),
                Ok(ObserverEvent::Windows(w)) => detector.step_at(Instant::now(), DetectorInput::Windows(&w)),
                Ok(ObserverEvent::Roster { participants, .. }) => detector.observe_roster(&participants),
                _ => Vec::new(),
            },
            _ = tick.tick() => {
                let now = Instant::now();
                detector.step_at(now, DetectorInput::Tick(now))
            }
        };
        for out in outputs {
            match out {
                DetectorOutput::CallDetected(call) if session.is_none() => {
                    // Settings.on_call == Always: the controller starts recording immediately.
                    let started_at = chrono::Utc::now();
                    let meeting_dir =
                        camino::Utf8PathBuf::from_path_buf(dir.path().join("meeting"))
                            .expect("utf8");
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
                            wav: Some(common::fixture("speech-like-16k-30s.wav")),
                            realtime: true,
                        })),
                        system_audio: true,
                        keep_mic_wav: false,
                        own_bundle_id: "com.mihirshilpi.meetingstracker".into(),
                        echo_cancellation: Default::default(),
                    };
                    let (s, rx) =
                        CaptureSession::start(cfg, Some(listener.clone()), Some(observer.clone()))
                            .await
                            .expect("session start");
                    session = Some(s);
                    collector = Some(tokio::spawn(async move {
                        let mut rx = rx;
                        let mut v = Vec::new();
                        while let Some(ev) = rx.recv().await {
                            v.push(ev);
                        }
                        v
                    }));
                    detector.step_at(
                        Instant::now(),
                        DetectorInput::RecordingStarted {
                            call_id: Some(&call.call_id),
                        },
                    );
                    detected = Some(call);
                }
                DetectorOutput::CallEnded { .. } if session.is_some() => ended = true,
                _ => {}
            }
        }
    }

    let call = detected.expect("the call was detected");
    assert_eq!(call.title.as_deref(), Some("Q4 planning sync"));
    assert_eq!(call.participant_count, Some(3));
    assert!(ended, "the detector never ended the call");

    let session = session.expect("session");
    let t = Instant::now();
    let stats = session.stop().await.expect("stop");
    assert!(
        t.elapsed() < Duration::from_secs(8),
        "stop took {:?}",
        t.elapsed()
    );
    detector.step_at(Instant::now(), DetectorInput::RecordingEnded);
    let events = collector.expect("collector").await.expect("collector task");

    // streams
    assert!(
        stats.streams_seen.mic
            && stats.streams_seen.system
            && stats.streams_seen.snapshots
            && stats.streams_seen.names,
        "{stats:?}"
    );
    // PCM for both sources: at least 5 minutes of meeting audio each (the session ran ~10 scaled minutes).
    let min_bytes = 5 * 60 * 16_000 * 2;
    assert!(stats.mic_wav_bytes >= min_bytes, "{stats:?}");
    assert!(stats.system_wav_bytes >= min_bytes, "{stats:?}");
    assert!(events.iter().any(|e| matches!(
        e,
        CaptureEvent::Pcm {
            source: Source::Mic,
            ..
        }
    )));
    // frames
    assert!(stats.frames >= 5, "{stats:?}");
    let kept = events
        .iter()
        .filter(|e| matches!(e, CaptureEvent::FrameKept { .. }))
        .count() as u32;
    assert_eq!(kept, stats.frames);
    // One recovering tap restart: StreamDown(System, not permanent) then StreamUp(System), and no audio_tap problem.
    let down = events.iter().position(|e| {
        matches!(
            e,
            CaptureEvent::StreamDown {
                kind: StreamKind::System,
                permanent: false,
                ..
            }
        )
    });
    let down = down.expect("the tap stall was noticed");
    assert!(
        events[down..]
            .iter()
            .any(|e| matches!(e, CaptureEvent::StreamUp(StreamKind::System))),
        "the tap never recovered"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, CaptureEvent::Problem(ProblemCode::AudioTap))),
        "a recovering restart must not raise audio_tap"
    );
    // Observer data reached the session (title window, roster, active speaker).
    assert!(events.iter().any(|e| matches!(
        e,
        CaptureEvent::Observer(ObserverEvent::Roster { count: 3, .. })
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        CaptureEvent::Observer(ObserverEvent::ActiveSpeaker { .. })
    )));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, CaptureEvent::Activity(a) if a.system_active))
    );

    listener.stop().await.expect("listener stop");
    if let Ok(o) = Arc::try_unwrap(observer) {
        o.stop().await.expect("observer stop");
    }
}
