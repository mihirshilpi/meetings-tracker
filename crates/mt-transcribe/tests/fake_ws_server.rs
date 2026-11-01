//! In-crate fake sherpa WebSocket servers (BACKEND-SPEC 8.3: "until WP2's fake sherpa bins exist, an in-crate
//! `tests/fake_ws_server.rs` serves the same frames") and the process-level tests that run `SherpaServer`,
//! `SherpaOnlineWs` and `SherpaOfflineWs` against them.
//!
//! How the fake is spawned: each test writes a tiny shell script named like the real sidecar into a temp
//! "sidecar dir". The script re-executes *this test binary* with the filter `fake_sherpa_entry`, passing the role,
//! scenario and argv through environment variables; `fake_sherpa_entry` then serves until it is killed. So the
//! real supervisor, argv, readiness, port scan, warm-up and WebSocket code paths are all exercised.
//!
//! Scenario knobs (`MT_TEST_FAKE_MODE`, comma separated): `never_done` (no `Done!` and no flush after `Done`),
//! `no_ready_line` (TCP readiness only), `refuse_once=<marker>` (first spawn exits with "Address already in use"),
//! `crash_after_ms=<n>` (every spawn exits after n ms), `crash_once=<marker>:<n>` (only the first spawn crashes).

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use futures::{SinkExt, StreamExt};
use mt_core::ipc::Source;
use mt_core::paths::{
    AppPaths, ModelPaths, ORUKEET_FILES, SIDECAR_SHERPA_OFFLINE_WS, SIDECAR_SHERPA_ONLINE_WS,
    SidecarPaths,
};
use mt_transcribe::engine::{Engine, EngineEvent, SourceStream};
use mt_transcribe::models::ModelManager;
use mt_transcribe::sherpa::offline::SherpaOfflineWs;
use mt_transcribe::sherpa::online::{FinishTimeouts, SherpaOnlineWs};
use mt_transcribe::sherpa::{ServerKind, SherpaServer, SherpaServerConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const ROLE_ENV: &str = "MT_TEST_FAKE_SHERPA";
const MODE_ENV: &str = "MT_TEST_FAKE_MODE";
const ARGS_ENV: &str = "MT_TEST_FAKE_ARGS";
/// One recognised word per 0.5 s of audio; four words close a segment (an "endpoint").
const SAMPLES_PER_WORD: usize = 8_000;
const WORDS_PER_SEGMENT: usize = 4;

// ───────────────────────────── the fake server (runs in a child process) ─────────────────────────────

/// Entry point of the fake server. A no-op in the normal test run.
#[test]
fn fake_sherpa_entry() {
    let Ok(role) = std::env::var(ROLE_ENV) else {
        return;
    };
    let mode = std::env::var(MODE_ENV).unwrap_or_default();
    let args = std::env::var(ARGS_ENV).unwrap_or_default();
    let port: u16 = args
        .split_whitespace()
        .find_map(|a| a.strip_prefix("--port="))
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| fail("no --port"));
    let rt = tokio::runtime::Runtime::new().unwrap_or_else(|_| fail("runtime"));
    rt.block_on(serve(role, Mode::parse(&mode), port));
}

fn fail(why: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "fake sherpa: {why}");
    std::process::exit(2)
}

#[derive(Clone, Default)]
struct Mode {
    never_done: bool,
    no_ready_line: bool,
    refuse_once: Option<String>,
    crash_after_ms: Option<u64>,
}

impl Mode {
    fn parse(s: &str) -> Self {
        let mut m = Mode::default();
        for part in s.split(',').filter(|p| !p.is_empty()) {
            match part.split_once('=') {
                None if part == "never_done" => m.never_done = true,
                None if part == "no_ready_line" => m.no_ready_line = true,
                Some(("refuse_once", marker)) => m.refuse_once = Some(marker.to_owned()),
                Some(("crash_after_ms", n)) => m.crash_after_ms = n.parse().ok(),
                Some(("crash_once", spec)) => {
                    if let Some((marker, n)) = spec.split_once(':')
                        && !Utf8Path::new(marker).exists()
                    {
                        let _ = std::fs::write(marker, b"crashed");
                        m.crash_after_ms = n.parse().ok();
                    }
                }
                _ => fail(&format!("unknown mode {part}")),
            }
        }
        m
    }
}

async fn serve(role: String, mode: Mode, port: u16) {
    if let Some(marker) = &mode.refuse_once
        && !Utf8Path::new(marker).exists()
    {
        let _ = std::fs::write(marker, b"refused");
        eprintln!("terminate called after throwing; what():  bind: Address already in use");
        std::process::exit(1);
    }
    let listener = match TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("bind: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("loading model (fake)");
    if !mode.no_ready_line {
        eprintln!("Started! Listening on: {port}");
    }
    if let Some(ms) = mode.crash_after_ms {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            eprintln!("fake sherpa: crashing on purpose");
            std::process::exit(3);
        });
    }
    let utterances = Arc::new(AtomicU32::new(0));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let mode = mode.clone();
        let utterances = utterances.clone();
        let role = role.clone();
        tokio::spawn(async move {
            if role == "offline" {
                handle_offline(stream, utterances).await;
            } else {
                handle_online(stream, mode).await;
            }
        });
    }
}

fn result_json(seg: usize, words: &[String], start_s: f64, is_final: bool) -> String {
    let tokens: Vec<String> = words.iter().map(|w| format!(" {w}")).collect();
    let timestamps: Vec<f64> = (0..words.len()).map(|i| i as f64 * 0.5).collect();
    serde_json::json!({
        "text": tokens.concat(),
        "tokens": tokens,
        "timestamps": timestamps,
        "ys_probs": [], "lm_probs": [], "context_scores": [],
        "segment": seg,
        "start": start_s,
        "is_final": is_final,
    })
    .to_string()
}

async fn handle_online(stream: TcpStream, mode: Mode) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let mut samples = 0usize;
    let mut seg = 0usize;
    let mut words: Vec<String> = Vec::new();
    let mut seg_start = 0usize;
    let mut next_word_at = SAMPLES_PER_WORD;
    while let Some(Ok(msg)) = ws.next().await {
        match msg {
            Message::Binary(b) => {
                samples += b.len() / 4;
                while samples >= next_word_at {
                    next_word_at += SAMPLES_PER_WORD;
                    words.push(format!("s{seg}w{}", words.len()));
                    let is_final = words.len() == WORDS_PER_SEGMENT;
                    let msg = result_json(seg, &words, seg_start as f64 / 16_000.0, is_final);
                    if ws.send(Message::text(msg)).await.is_err() {
                        return;
                    }
                    if is_final {
                        seg += 1;
                        words.clear();
                        seg_start = next_word_at - SAMPLES_PER_WORD;
                    }
                }
            }
            Message::Text(t) if t.as_str() == "Done" => {
                if mode.never_done {
                    continue;
                }
                if !words.is_empty() {
                    let msg = result_json(seg, &words, seg_start as f64 / 16_000.0, true);
                    let _ = ws.send(Message::text(msg)).await;
                }
                let _ = ws.send(Message::text("Done!")).await;
                let _ = ws.close(None).await;
                return;
            }
            Message::Close(_) => return,
            _ => {}
        }
    }
}

async fn handle_offline(stream: TcpStream, utterances: Arc<AtomicU32>) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let mut buf: Vec<u8> = Vec::new();
    while let Some(Ok(msg)) = ws.next().await {
        match msg {
            Message::Binary(b) => {
                buf.extend_from_slice(&b);
                if buf.len() >= 8 {
                    let n = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
                    if buf.len() >= 8 + n {
                        let secs = n as f64 / 4.0 / 16_000.0;
                        let k = utterances.fetch_add(1, Ordering::SeqCst);
                        let reply = serde_json::json!({
                            "text": format!(" offline utterance {k}"),
                            "tokens": [" offline", " utter", "ance", format!(" {k}")],
                            "timestamps": [0.0, 0.3, 0.45, (secs - 0.2).max(0.6)],
                            "lang": "", "emotion": "", "event": "",
                        });
                        if ws.send(Message::text(reply.to_string())).await.is_err() {
                            return;
                        }
                    }
                }
            }
            Message::Text(t) if t.as_str() == "Done" => {
                let _ = ws.close(None).await;
                return;
            }
            Message::Close(_) => return,
            _ => {}
        }
    }
}

// ───────────────────────────── test fixtures (parent side) ─────────────────────────────

struct Env {
    _dir: tempfile::TempDir,
    root: Utf8PathBuf,
    sidecars: SidecarPaths,
    models: ModelPaths,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let models = ModelPaths {
            root: root.join("support/models"),
        };
        let oru = models.orukeet_dir();
        std::fs::create_dir_all(&oru).expect("models");
        for f in ORUKEET_FILES {
            let body: String = (0..150).map(|i| format!("t{i} {i}\n")).collect();
            std::fs::write(oru.join(f), body).expect("model file");
        }
        Self {
            _dir: dir,
            root,
            sidecars: SidecarPaths {
                dir: bin,
                host_suffix: "",
            },
            models,
        }
    }

    fn marker(&self, name: &str) -> String {
        self.root.join(name).into_string()
    }

    /// Installs the fake under the sidecar name for `kind`.
    fn install(&self, kind: ServerKind, mode: &str) {
        let exe = std::env::current_exe().expect("current exe");
        let (name, role) = match kind {
            ServerKind::Online => (SIDECAR_SHERPA_ONLINE_WS, "online"),
            ServerKind::Offline => (SIDECAR_SHERPA_OFFLINE_WS, "offline"),
        };
        let script = format!(
            "#!/bin/sh\nexport {ROLE_ENV}={role}\nexport {MODE_ENV}='{mode}'\nexport {ARGS_ENV}=\"$*\"\nexec '{}' fake_sherpa_entry --exact --nocapture --test-threads=1\n",
            exe.display()
        );
        let path = self.sidecars.dir.join(name);
        std::fs::write(&path, script).expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }

    fn server(&self, kind: ServerKind) -> SherpaServer {
        SherpaServer::new(SherpaServerConfig {
            kind,
            models: self.models.clone(),
            sidecars: self.sidecars.clone(),
            cores: 8,
        })
    }
}

/// 100 ms chunk, square wave of the given amplitude.
fn chunk(amp: i16) -> Vec<i16> {
    (0..1_600)
        .map(|i| if i % 2 == 0 { amp } else { -amp })
        .collect()
}

fn collect(mut rx: mpsc::Receiver<EngineEvent>) -> tokio::task::JoinHandle<Vec<EngineEvent>> {
    tokio::spawn(async move {
        let mut v = Vec::new();
        while let Some(ev) = rx.recv().await {
            v.push(ev);
        }
        v
    })
}

fn segments(evs: &[EngineEvent]) -> Vec<mt_core::store::transcript::TranscriptLine> {
    evs.iter()
        .filter_map(|e| match e {
            EngineEvent::Segment(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

const T: Duration = Duration::from_secs(60);

// ───────────────────────────── tests ─────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn online_two_streams_end_to_end() {
    let env = Env::new();
    env.install(ServerKind::Online, "");
    let support = AppPaths::for_root(&env.root.join("support"));
    support.ensure_dirs().expect("dirs");
    let models = Arc::new(ModelManager::new(env.models.clone(), support));
    let server = Arc::new(
        env.server(ServerKind::Online)
            .with_capability_store(models.clone()),
    );
    let engine = SherpaOnlineWs::new(server.clone());
    assert!(engine.caps().streaming_partials);
    tokio::time::timeout(T, engine.ensure_ready())
        .await
        .expect("in time")
        .expect("ready");
    assert!(server.is_running());
    assert!(
        server
            .ws_url()
            .expect("url")
            .starts_with("ws://127.0.0.1:61")
    );
    let caps = models.probe_capabilities();
    assert!(caps.online_ws.started_ms.is_some(), "engines.json marked");

    let (mut sys, sys_rx) = engine
        .open(SourceStream {
            source: Source::System,
            source_start_ms: 10_000,
            next_seq: 5,
        })
        .await
        .expect("open system");
    let (mut mic, mic_rx) = engine
        .open(SourceStream {
            source: Source::Mic,
            source_start_ms: 10_000,
            next_seq: 0,
        })
        .await
        .expect("open mic");
    let sys_events = collect(sys_rx);
    let mic_events = collect(mic_rx);

    // 5 s speech then 2 s silence (gated after the 800 ms hangover) on both sources.
    for i in 0..70u64 {
        let amp = if i < 50 { 3_000 } else { 0 };
        let off = 10_000 + i * 100;
        sys.push(off, &chunk(amp)).expect("push sys");
        mic.push(off, &chunk(amp)).expect("push mic");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let (so, mo) = tokio::join!(sys.finish(), mic.finish());
    assert!(!so.truncated && !mo.truncated);
    let sys_events = sys_events.await.expect("join");
    let mic_events = mic_events.await.expect("join");

    // 5.8 s sent = 11 words: two closed segments of 4 words, the third (3 words) closed by the Done flush.
    let s = segments(&sys_events);
    assert_eq!(s.len(), 3, "{sys_events:?}");
    assert_eq!(so.segments_emitted, 3);
    let seqs: Vec<u32> = s.iter().map(|l| l.id.seq()).collect();
    assert_eq!(seqs, vec![5, 6, 7]);
    assert!(
        s.iter()
            .all(|l| l.speaker_key.is_unresolved() && l.source == Source::System)
    );
    assert_eq!(s[0].offset_ms, 10_000);
    assert_eq!(s[1].offset_ms, 12_000);
    assert_eq!(s[2].offset_ms, 14_000);
    assert_eq!(s[0].text, "s0w0 s0w1 s0w2 s0w3");
    assert_eq!(s[0].words.len(), 4);
    assert_eq!(s[0].duration_ms, 1_800);
    assert!(
        s.iter()
            .all(|l| !l.truncated && l.engine == "orukeet/online_ws")
    );
    assert!(
        sys_events
            .iter()
            .any(|e| matches!(e, EngineEvent::Partial { text, .. } if text == "s0w0"))
    );
    assert!(matches!(
        sys_events.last(),
        Some(EngineEvent::Drained {
            source: Source::System,
            truncated: false
        })
    ));

    let m = segments(&mic_events);
    assert_eq!(m.len(), 3);
    assert!(
        m.iter()
            .all(|l| l.speaker_key.is_me() && l.source == Source::Mic)
    );
    assert_eq!(m[0].id.seq(), 0);

    engine.shutdown().await;
    assert!(!server.is_running());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn online_finish_without_done_ack_truncates() {
    let env = Env::new();
    env.install(ServerKind::Online, "never_done");
    let server = Arc::new(env.server(ServerKind::Online));
    let engine = SherpaOnlineWs::new(server.clone()).with_finish_timeouts(FinishTimeouts {
        idle: Duration::from_millis(400),
        hard: Duration::from_secs(5),
    });
    let (mut h, rx) = tokio::time::timeout(
        T,
        engine.open(SourceStream {
            source: Source::System,
            source_start_ms: 0,
            next_seq: 0,
        }),
    )
    .await
    .expect("in time")
    .expect("open");
    let events = collect(rx);
    for i in 0..30u64 {
        h.push(i * 100, &chunk(3_000)).expect("push");
    }
    let o = h.finish().await;
    assert!(o.truncated);
    let evs = events.await.expect("join");
    let s = segments(&evs);
    // 3 s = 6 words: one closed segment, and the open one flushed as truncated by the idle timeout.
    assert_eq!(s.len(), 2, "{evs:?}");
    assert!(!s[0].truncated);
    assert!(s[1].truncated);
    assert_eq!(s[1].text, "s1w0 s1w1");
    assert_eq!(o.segments_emitted, 2);
    assert!(matches!(
        evs.last(),
        Some(EngineEvent::Drained {
            truncated: true,
            ..
        })
    ));
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn readiness_by_tcp_connect_without_log_line() {
    let env = Env::new();
    env.install(ServerKind::Online, "no_ready_line");
    let server = env.server(ServerKind::Online).with_warm_up(false);
    let port = tokio::time::timeout(T, server.ensure_ready())
        .await
        .expect("in time")
        .expect("ready by TCP");
    assert!(mt_core::consts::SHERPA_PORT_RANGE.contains(&port));
    assert!(server.is_running());
    // Idempotent: the same port while it is running.
    assert_eq!(server.ensure_ready().await.expect("again"), port);
    server.stop().await;
    assert!(!server.is_running());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn address_in_use_moves_to_the_next_port() {
    let env = Env::new();
    let marker = env.marker("refused");
    env.install(ServerKind::Online, &format!("refuse_once={marker}"));
    let server = env.server(ServerKind::Online).with_warm_up(false);
    tokio::time::timeout(T, server.ensure_ready())
        .await
        .expect("in time")
        .expect("second port works");
    assert!(Utf8Path::new(&marker).exists(), "first spawn was refused");
    assert!(server.is_running());
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_binary_is_server_not_ready() {
    let env = Env::new();
    let server = env.server(ServerKind::Online);
    let e = tokio::time::timeout(T, server.ensure_ready())
        .await
        .expect("in time")
        .expect_err("no binary");
    assert!(matches!(e, mt_transcribe::Error::ServerNotReady(_)), "{e}");
    assert!(!server.is_running());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_budget_exhausted_emits_unavailable() {
    let env = Env::new();
    env.install(ServerKind::Online, "crash_after_ms=1500");
    let server = Arc::new(env.server(ServerKind::Online).with_warm_up(false));
    let wait_dead = |s: Arc<SherpaServer>| async move {
        for _ in 0..200 {
            if !s.is_running() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("server never died");
    };
    // Initial start + two lazy respawns are allowed.
    for _ in 0..3 {
        server.ensure_ready().await.expect("start");
        assert!(!server.is_unavailable());
        wait_dead(server.clone()).await;
    }
    let e = server.ensure_ready().await.expect_err("budget spent");
    assert!(
        matches!(e, mt_transcribe::Error::ServerNotReady(ref m) if m.contains("budget")),
        "{e}"
    );
    assert!(server.is_unavailable());

    // The engine surfaces the same condition on a live stream: lost → reconnect fails → Unavailable + fatal.
    let env = Env::new();
    env.install(ServerKind::Online, "crash_after_ms=1500");
    let server = Arc::new(env.server(ServerKind::Online).with_warm_up(false));
    let engine = SherpaOnlineWs::new(server.clone());
    for _ in 0..2 {
        server.ensure_ready().await.expect("start");
        wait_dead(server.clone()).await;
    }
    let (mut h, rx) = engine
        .open(SourceStream {
            source: Source::System,
            source_start_ms: 0,
            next_seq: 0,
        })
        .await
        .expect("third process opens");
    let events = collect(rx);
    for i in 0..40u64 {
        let _ = h.push(i * 100, &chunk(3_000));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let o = h.finish().await;
    assert!(o.truncated);
    let evs = events.await.expect("join");
    let errs: Vec<bool> = evs
        .iter()
        .filter_map(|e| match e {
            EngineEvent::StreamError { fatal, .. } => Some(*fatal),
            _ => None,
        })
        .collect();
    assert_eq!(errs, vec![false, true], "{evs:?}");
    assert!(
        evs.iter()
            .any(|e| matches!(e, EngineEvent::Unavailable { .. }))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stream_reconnects_once_and_ids_keep_counting() {
    let env = Env::new();
    let marker = env.marker("crashed");
    env.install(ServerKind::Online, &format!("crash_once={marker}:2500"));
    let server = Arc::new(env.server(ServerKind::Online).with_warm_up(false));
    let engine = SherpaOnlineWs::new(server.clone());
    let (mut h, rx) = tokio::time::timeout(
        T,
        engine.open(SourceStream {
            source: Source::System,
            source_start_ms: 0,
            next_seq: 0,
        }),
    )
    .await
    .expect("in time")
    .expect("open");
    let events = collect(rx);
    // ~5 s of wall time, 50 ms per 100 ms chunk: the server dies at 2.5 s and is respawned.
    for i in 0..100u64 {
        let _ = h.push(i * 100, &chunk(3_000));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let o = h.finish().await;
    let evs = events.await.expect("join");
    assert!(Utf8Path::new(&marker).exists());
    let errs: Vec<bool> = evs
        .iter()
        .filter_map(|e| match e {
            EngineEvent::StreamError { fatal, .. } => Some(*fatal),
            _ => None,
        })
        .collect();
    assert_eq!(errs, vec![false], "{evs:?}");
    assert!(!o.truncated);
    let s = segments(&evs);
    assert!(s.len() >= 3, "{evs:?}");
    for (i, l) in s.iter().enumerate() {
        assert_eq!(
            l.id.seq(),
            i as u32,
            "ids keep counting across the reconnect"
        );
    }
    for w in s.windows(2) {
        assert!(w[1].offset_ms >= w[0].offset_ms, "offsets ordered");
    }
    // Something after the reconnect was transcribed with meeting-time offsets past the crash.
    assert!(s.last().expect("last").offset_ms >= 3_000);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_engine_one_request_per_utterance() {
    let env = Env::new();
    env.install(ServerKind::Offline, "");
    let server = Arc::new(env.server(ServerKind::Offline));
    let engine = SherpaOfflineWs::new(server.clone());
    assert!(!engine.caps().streaming_partials);
    let (mut h, rx) = tokio::time::timeout(
        T,
        engine.open(SourceStream {
            source: Source::System,
            source_start_ms: 0,
            next_seq: 3,
        }),
    )
    .await
    .expect("in time")
    .expect("open");
    let events = collect(rx);
    // 1.5 s speech at 1 000, silence, 2 s speech at 5 000, silence to 9 000.
    for i in 0..90u64 {
        let t = i * 100;
        let speech = (1_000..2_500).contains(&t) || (5_000..7_000).contains(&t);
        h.push(t, &chunk(if speech { 3_000 } else { 0 }))
            .expect("push");
    }
    let o = h.finish().await;
    assert!(!o.truncated);
    let evs = events.await.expect("join");
    let s = segments(&evs);
    assert_eq!(s.len(), 2, "{evs:?}");
    assert_eq!(o.segments_emitted, 2);
    assert_eq!(s[0].offset_ms, 1_000);
    assert_eq!(s[1].offset_ms, 5_000);
    assert_eq!(s[0].id.seq(), 3);
    assert_eq!(s[1].id.seq(), 4);
    assert!(s[0].text.starts_with("offline utterance"));
    assert_eq!(s[0].engine, "orukeet/offline_ws");
    assert_eq!(s[0].words.first().map(|w| w.t.as_str()), Some("offline"));
    assert_eq!(s[0].words.get(1).map(|w| w.t.as_str()), Some("utterance"));
    assert!(s.iter().all(|l| l.speaker_key.is_unresolved()));
    let opens = evs
        .iter()
        .filter(|e| matches!(e, EngineEvent::Partial { text, .. } if text.is_empty()))
        .count();
    assert!(opens >= 2, "a caret partial per utterance");
    assert!(matches!(
        evs.last(),
        Some(EngineEvent::Drained {
            truncated: false,
            ..
        })
    ));
    server.stop().await;
}
