//! Client tests against the fake sidecars (BACKEND-SPEC 7.2 `audio_tap`, `mic_listener`, `screen_frames`,
//! `observer`, plus the 1.2.13 probe). Run `cargo build -p mt-fakes` first.

mod common;

use std::time::{Duration, Instant};

use common::{EnvGuard, ensure_scale, env_lock, recv_until, sidecars};
use mt_capture::audio_tap::{AudioTapClient, AudioTapOutput};
use mt_capture::mic_listener::{ExternalMicState, MicListenerShared};
use mt_capture::observer::{
    AX_NOT_TRUSTED, MeetingObserverProtocol, ObserverClient, ObserverEvent,
};
use mt_capture::permissions::{ProbeResult, probe_system_audio};
use mt_capture::screen_frames::{
    FramesEvent, PresentingMode, ScreenFramesClient, ScreenFramesProtocol,
};
use mt_capture::supervisor::SupervisorEvent;

const TAP_SCRIPT: &str = "MT_FAKE_SCRIPT_AUDIO_TAP";
const MIC_SCRIPT: &str = "MT_FAKE_SCRIPT_MIC_LISTENER";
const FRAMES_SCRIPT: &str = "MT_FAKE_SCRIPT_SCREEN_KEYFRAMES";
const OBSERVER_SCRIPT: &str = "MT_FAKE_SCRIPT_MEETING_OBSERVER";

fn pcm_samples(outs: &[AudioTapOutput]) -> usize {
    outs.iter()
        .map(|o| match o {
            AudioTapOutput::Pcm(s) => s.len(),
            _ => 0,
        })
        .sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_tap_streams_pcm_and_stops_gracefully() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[(TAP_SCRIPT, None)]);
    let (client, mut rx) = AudioTapClient::start(sidecars());
    let (seen, ok) = recv_until(&mut rx, Duration::from_secs(10), |o| {
        matches!(o, AudioTapOutput::Started)
    })
    .await;
    assert!(ok, "no Started: {seen:?}");
    // Collect at least 2 s of audio (scaled time runs faster than real time).
    let mut outs = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while pcm_samples(&outs) < 32_000 && Instant::now() < deadline {
        if let Ok(Some(o)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
            outs.push(o);
        }
    }
    let total = pcm_samples(&outs);
    assert!(total >= 32_000, "only {total} samples");
    // The fake writes 1600-sample chunks; the client must hand them on whole even across pipe reads.
    assert!(outs.iter().all(|o| !matches!(
        o,
        AudioTapOutput::Interrupted { .. } | AudioTapOutput::Fatal(_)
    )));
    let t = Instant::now();
    client.stop().await.expect("stop");
    assert!(
        t.elapsed() < Duration::from_secs(6),
        "stop took {:?}",
        t.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_tap_stall_restarts_and_recovers() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    // Run 0 streams 20 chunks, then stalls far longer than the 6 s watchdog (real time); run 1 streams normally.
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("tap.json");
    let stall_ms = (8_000.0 / common::scale()) as u64;
    std::fs::write(
        &script,
        format!(
            r#"{{"runs": [[{{"step":"start_after_ms","ms":0}},{{"step":"emit_chunks","n":20,"rms":0.1}},{{"step":"stall_ms","ms":{stall_ms}}}], []]}}"#
        ),
    )
    .expect("script");
    let _e = EnvGuard::set(&[(TAP_SCRIPT, Some(script.to_str().expect("utf8")))]);
    let (mut client, mut rx) = AudioTapClient::start(sidecars());
    let ticker = Instant::now();
    let mut outs = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut last_tick = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        if last_tick.elapsed() >= Duration::from_millis(250) {
            client.tick(Instant::now());
            last_tick = Instant::now();
        }
        if let Ok(Some(o)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            let recovered = matches!(o, AudioTapOutput::Recovered);
            outs.push(o);
            if recovered {
                break;
            }
        }
    }
    let kinds: Vec<&AudioTapOutput> = outs
        .iter()
        .filter(|o| !matches!(o, AudioTapOutput::Pcm(_)))
        .collect();
    assert!(
        matches!(
            kinds.as_slice(),
            [
                AudioTapOutput::Started,
                AudioTapOutput::Interrupted {
                    recovering: true,
                    ..
                },
                AudioTapOutput::Recovered
            ]
        ),
        "{kinds:?} after {:?}",
        ticker.elapsed()
    );
    if let [_, AudioTapOutput::Interrupted { reason, .. }, _] = kinds.as_slice() {
        assert_eq!(reason, "no_audio_delivered");
    }
    client.stop().await.expect("stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_tap_permission_denied_is_fatal_without_restart() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[(
        TAP_SCRIPT,
        Some(r#"[{"step":"error","code":"permission_denied","fatal":true}]"#),
    )]);
    let (client, mut rx) = AudioTapClient::start(sidecars());
    let (seen, ok) = recv_until(&mut rx, Duration::from_secs(10), |o| {
        matches!(
            o,
            AudioTapOutput::Interrupted {
                recovering: false,
                ..
            } | AudioTapOutput::Fatal(_)
        )
    })
    .await;
    assert!(ok, "{seen:?}");
    assert!(!seen.iter().any(|o| matches!(o, AudioTapOutput::Started)));
    let reason = seen.iter().find_map(|o| match o {
        AudioTapOutput::Interrupted { reason, .. } | AudioTapOutput::Fatal(reason) => {
            Some(reason.clone())
        }
        _ => None,
    });
    assert_eq!(reason.as_deref(), Some("permission_denied"));
    client.stop().await.expect("stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mic_listener_reports_ownership_changes() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[(
        MIC_SCRIPT,
        Some(
            r#"[{"step":"cap","mode":"pid"},{"step":"start","pid":4830,"at_ms":1000},
                {"step":"start","pid":777,"at_ms":2000},{"step":"stop","pid":4830,"at_ms":3000}]"#,
        ),
    )]);
    let listener = MicListenerShared::start(sidecars(), [777]);
    let mut rx = listener.subscribe();
    let mut states: Vec<ExternalMicState> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(s)) => {
                let done = !s.external_active && states.iter().any(|p| p.external_active);
                states.push(s);
                if done {
                    break;
                }
            }
            Ok(Err(e)) => panic!("broadcast: {e}"),
            Err(_) => {}
        }
    }
    // Own pid 777 never shows up; 4830 starts then stops.
    assert!(
        states
            .iter()
            .any(|s| s.reliable && s.external_active && s.pids == vec![4830]),
        "{states:?}"
    );
    assert!(states.iter().all(|s| !s.pids.contains(&777)), "{states:?}");
    let last = states.last().expect("states");
    assert!(last.reliable && !last.external_active, "{states:?}");
    listener.stop().await.expect("stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mic_listener_aggregate_mode() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[(
        MIC_SCRIPT,
        Some(r#"[{"step":"cap","mode":"aggregate"},{"step":"start","pid":4830,"at_ms":500}]"#),
    )]);
    let listener = MicListenerShared::start(sidecars(), []);
    let mut rx = listener.subscribe();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut got = None;
    while Instant::now() < deadline && got.is_none() {
        if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            && s.external_active
        {
            got = Some(s);
        }
    }
    let s = got.expect("MIC_ACTIVE");
    assert!(!s.reliable && s.pids.is_empty());
    listener.stop().await.expect("stop");
}

fn frames_proto(dir: &std::path::Path) -> ScreenFramesProtocol {
    ScreenFramesProtocol::for_meeting(
        camino::Utf8PathBuf::from_path_buf(dir.join("frames")).expect("utf8"),
        chrono::Utc::now().timestamp_millis(),
        5_000,
        0.1,
        "com.mihirshilpi.meetingstracker",
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn screen_frames_writes_jpegs_and_honours_stdin() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[(
        FRAMES_SCRIPT,
        Some(
            r#"[{"step":"frame","at_ms":0,"reason":"first"},{"step":"frame","at_ms":2000,"reason":"change"}]"#,
        ),
    )]);
    let dir = tempfile::tempdir().expect("tempdir");
    let proto = frames_proto(dir.path());
    let out_dir = proto.output_dir.clone();
    std::fs::create_dir_all(&out_dir).expect("mkdir");
    let (client, mut rx) = ScreenFramesClient::start(sidecars(), proto);
    client.wait_ready().await.expect("ready");
    client
        .set_presenting(PresentingMode::On)
        .await
        .expect("presenting");
    client.snapshot_now().await.expect("snapshot");
    let mut frames = Vec::new();
    let mut mode = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && (frames.len() < 3 || mode.is_none()) {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            Ok(Some(SupervisorEvent::Event(FramesEvent::Frame {
                path,
                offset_ms,
                source,
                reason,
                ..
            }))) => frames.push((path, offset_ms, source, reason)),
            Ok(Some(SupervisorEvent::Event(FramesEvent::PresentingMode { mode: m }))) => {
                mode = Some(m)
            }
            _ => {}
        }
    }
    assert_eq!(mode.as_deref(), Some("on"));
    assert!(frames.len() >= 3, "{frames:?}");
    for (path, offset, _, _) in &frames {
        let expected = mt_capture::screen_frames::frame_path(&out_dir, *offset);
        assert_eq!(path, expected.as_str());
        let bytes = std::fs::read(path).expect("jpeg exists");
        assert_eq!(&bytes[..2], &[0xFF, 0xD8], "JPEG magic");
    }
    assert!(
        frames.iter().any(|f| f.3 == "manual" && f.2 == "display"),
        "{frames:?}"
    );
    let t = Instant::now();
    client.stop().await.expect("stop");
    assert!(
        t.elapsed() < Duration::from_secs(4),
        "EOF stop took {:?}",
        t.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn screen_frames_gives_up_after_fourth_crash_in_window() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[(FRAMES_SCRIPT, Some(r#"[{"step":"crash","at_ms":0}]"#))]);
    let dir = tempfile::tempdir().expect("tempdir");
    let (client, mut rx) = ScreenFramesClient::start(sidecars(), frames_proto(dir.path()));
    let (seen, ok) = recv_until(&mut rx, Duration::from_secs(20), |e| {
        matches!(e, SupervisorEvent::GaveUp { .. })
    })
    .await;
    assert!(ok, "{seen:?}");
    let restarts = seen
        .iter()
        .filter(|e| matches!(e, SupervisorEvent::Restarting { .. }))
        .count();
    assert_eq!(restarts, 3, "{seen:?}");
    client.stop().await.expect("stop");
}

fn observer_proto() -> MeetingObserverProtocol {
    MeetingObserverProtocol {
        bundle_prefixes: vec!["com.microsoft.teams".into()],
        self_pid: std::process::id(),
        ax: true,
        adapter_path: None,
        diagnostics_dir: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observer_replays_the_teams_timeline() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let fixture = common::fixture("teams-call-10min.observer.json");
    let _e = EnvGuard::set(&[
        (OBSERVER_SCRIPT, Some(fixture.as_str())),
        ("MT_FAKE_OBSERVER_AX_UNTRUSTED", None),
    ]);
    let client = ObserverClient::start(sidecars(), observer_proto());
    let mut rx = client.subscribe();
    let mut got_title = false;
    let mut got_roster = false;
    let mut got_speaker = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !(got_title && got_roster && got_speaker) {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(ObserverEvent::Windows(w))) => {
                got_title |= w.meeting_title().as_deref() == Some("Q4 planning sync");
            }
            Ok(Ok(ObserverEvent::Roster {
                participants,
                count,
                ..
            })) => {
                got_roster |= count == 3 && participants[0].name == "Priya Natarajan";
            }
            Ok(Ok(ObserverEvent::ActiveSpeaker { name: Some(_), .. })) => got_speaker = true,
            _ => {}
        }
    }
    assert!(
        got_title && got_roster && got_speaker,
        "title {got_title} roster {got_roster} speaker {got_speaker}"
    );
    let snap = client.latest();
    assert!(snap.hello.is_some());
    assert_eq!(snap.apps.first().map(|a| a.pid), Some(4812));
    assert_eq!(snap.roster.len(), 3);
    client.stop().await.expect("stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observer_untrusted_reports_ax_not_trusted() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    let _e = EnvGuard::set(&[
        (OBSERVER_SCRIPT, None),
        ("MT_FAKE_OBSERVER_AX_UNTRUSTED", Some("1")),
    ]);
    let client = ObserverClient::start(sidecars(), observer_proto());
    let mut rx = client.subscribe();
    let mut code = None;
    let mut ax_off = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !(code.is_some() && ax_off) {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(ObserverEvent::Error { code: c, .. })) => code = Some(c),
            Ok(Ok(ObserverEvent::AxStatus {
                available: false, ..
            })) => ax_off = true,
            _ => {}
        }
    }
    assert_eq!(code.as_deref(), Some(AX_NOT_TRUSTED));
    assert!(ax_off);
    assert_eq!(client.latest().ax_available, Some(false));
    client.stop().await.expect("stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_classifies_granted_denied_and_missing() {
    let _l = env_lock().await;
    let _s = ensure_scale();
    {
        let _e = EnvGuard::set(&[(TAP_SCRIPT, None)]);
        assert_eq!(probe_system_audio(&sidecars()).await, ProbeResult::Granted);
    }
    {
        let _e = EnvGuard::set(&[(
            TAP_SCRIPT,
            Some(r#"[{"step":"error","code":"permission_denied","fatal":true}]"#),
        )]);
        assert_eq!(probe_system_audio(&sidecars()).await, ProbeResult::Denied);
    }
    let missing = mt_core::paths::SidecarPaths {
        dir: camino::Utf8PathBuf::from("/nonexistent-mt-sidecars"),
        host_suffix: "",
    };
    assert!(matches!(
        probe_system_audio(&missing).await,
        ProbeResult::Unknown(_)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frame_ocr_reads_images_in_order_and_survives_a_bad_one() {
    use mt_capture::frame_ocr::{FrameOcrClient, FrameOcrProtocol};
    let _l = env_lock().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let slide = root.join("frame-000000000.jpg");
    let blank = root.join("frame-000005000.jpg");
    for p in [&slide, &blank] {
        std::fs::write(p, b"jpeg").expect("write");
    }
    std::fs::write(format!("{slide}.txt"), "Total 42\nQ4 roadmap\n").expect("txt");
    assert!(FrameOcrClient::available(&sidecars()));
    let mut ocr = FrameOcrClient::start(sidecars(), FrameOcrProtocol::default())
        .await
        .expect("start");
    let doc = ocr.read(&slide).await.expect("read").expect("doc");
    assert_eq!(doc.text, "Total 42\nQ4 roadmap");
    assert_eq!(doc.engine, "apple-vision");
    assert_eq!(doc.lines.len(), 2);
    let empty = ocr.read(&blank).await.expect("read").expect("doc");
    assert!(empty.text.is_empty() && empty.lines.is_empty());
    assert!(
        ocr.read(&root.join("missing.jpg"))
            .await
            .expect("helper still up")
            .is_none()
    );
    let again = ocr.read(&slide).await.expect("read").expect("doc");
    assert_eq!(again.lines[1].text, "Q4 roadmap");
    ocr.stop().await.expect("stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frame_ocr_reports_a_helper_that_died_mid_request() {
    use mt_capture::frame_ocr::{FrameOcrClient, FrameOcrProtocol};
    let _l = env_lock().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let img = root.join("frame-000000000.jpg");
    std::fs::write(&img, b"jpeg").expect("write");
    let counter = root.join("counter");
    let _e = EnvGuard::set(&[
        ("MT_FAKE_OCR_EXIT_AFTER", Some("1")),
        ("MT_FAKE_OCR_COUNTER", Some(counter.as_str())),
        ("MT_FAKE_OCR_TEXT", Some("hello world")),
    ]);
    let mut ocr = FrameOcrClient::start(sidecars(), FrameOcrProtocol::default())
        .await
        .expect("start");
    assert!(ocr.read(&img).await.is_err(), "the first helper exits");
    // The supervisor restarts it; the next request is answered.
    let mut doc = None;
    for _ in 0..50 {
        match ocr.read(&img).await {
            Ok(d) => {
                doc = d;
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    assert_eq!(doc.expect("answered after restart").text, "hello world");
    ocr.stop().await.expect("stop");
}
