//! Supervisor contract tests (BACKEND-SPEC 7.3): one test per arrow of section 4.7, driven by `mt-fake-sidecar`.
//!
//! Run `cargo build -p mt-fakes` first. The fake is located through `MT_SIDECAR_DIR` (falls back to
//! `<workspace>/target/debug`). Every test pins `MT_FAKE_TIME_SCALE=1` for the child so timings are exact.

use std::ffi::OsString;
use std::time::{Duration, Instant};

use camino::Utf8PathBuf;
use mt_capture::supervisor::{
    Readiness, RestartPolicy, RestartReason, SidecarProtocol, StdinMode, StdoutMode, StopStrategy,
    Supervisor, SupervisorEvent, SupervisorState,
};
use tokio::sync::mpsc;

const FAKE: &str = "mt-fake-sidecar";

fn fake_path() -> Utf8PathBuf {
    let dir = std::env::var("MT_SIDECAR_DIR")
        .map(Utf8PathBuf::from)
        .unwrap_or_else(|_| {
            Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug")
        });
    let p = dir.join(FAKE);
    assert!(
        p.exists(),
        "{p} missing: run `cargo build -p mt-fakes` (or set MT_SIDECAR_DIR)"
    );
    p
}

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    Ready(u32),
    Fatal(u32),
    Child(u32),
    Tick(u32),
    Line(String),
}

struct TestProtocol {
    args: Vec<String>,
    ready_timeout: Duration,
    policy: RestartPolicy,
    stop: StopStrategy,
    stdin: StdinMode,
    stdout: StdoutMode,
}

impl TestProtocol {
    fn new(args: &[&str]) -> Self {
        Self {
            args: args.iter().map(|s| s.to_string()).collect(),
            ready_timeout: Duration::from_secs(5),
            policy: RestartPolicy::NEVER,
            stop: StopStrategy::SigTerm {
                grace: Duration::from_secs(2),
            },
            stdin: StdinMode::Null,
            stdout: StdoutMode::Null,
        }
    }
}

fn parse_pid(line: &str, prefix: &str) -> Option<u32> {
    line.strip_prefix(prefix)?.trim().parse().ok()
}

impl SidecarProtocol for TestProtocol {
    const NAME: &'static str = FAKE;
    type Event = Ev;

    fn argv(&self) -> Vec<OsString> {
        self.args.iter().map(OsString::from).collect()
    }
    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![("MT_FAKE_TIME_SCALE".into(), "1".into())]
    }
    fn stdin(&self) -> StdinMode {
        self.stdin
    }
    fn stdout(&self) -> StdoutMode {
        self.stdout
    }
    fn parse_stderr(&mut self, line: &str) -> Option<Ev> {
        if let Some(p) = parse_pid(line, "ready ") {
            Some(Ev::Ready(p))
        } else if let Some(p) = parse_pid(line, "fatal ") {
            Some(Ev::Fatal(p))
        } else if let Some(p) = parse_pid(line, "child ") {
            Some(Ev::Child(p))
        } else {
            parse_pid(line, "tick ").map(Ev::Tick)
        }
    }
    fn parse_stdout(&mut self, line: &str) -> Option<Ev> {
        Some(Ev::Line(line.to_owned()))
    }
    fn readiness(&self, ev: &Ev) -> Readiness {
        match ev {
            Ev::Ready(_) => Readiness::Ready,
            Ev::Fatal(_) => Readiness::Fatal("fatal_ready".into()),
            _ => Readiness::Neutral,
        }
    }
    fn ready_timeout(&self) -> Duration {
        self.ready_timeout
    }
    fn restart(&self) -> RestartPolicy {
        self.policy.clone()
    }
    fn stop(&self) -> StopStrategy {
        self.stop.clone()
    }
}

type Rx = mpsc::Receiver<SupervisorEvent<Ev>>;

async fn next(rx: &mut Rx, within: Duration) -> SupervisorEvent<Ev> {
    match tokio::time::timeout(within, rx.recv()).await {
        Ok(Some(ev)) => ev,
        Ok(None) => panic!("event channel closed"),
        Err(_) => panic!("no supervisor event within {within:?}"),
    }
}

/// Collects events (with arrival time) until `stop` returns true for one of them.
async fn collect_until(
    rx: &mut Rx,
    within: Duration,
    stop: impl Fn(&SupervisorEvent<Ev>) -> bool,
) -> Vec<(Instant, SupervisorEvent<Ev>)> {
    let deadline = Instant::now() + within;
    let mut out = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let ev = next(rx, left).await;
        let done = stop(&ev);
        out.push((Instant::now(), ev));
        if done {
            return out;
        }
    }
}

/// Alive and not a zombie (containers may not reap orphans promptly).
fn alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => {
                let state = stat
                    .rsplit_once(')')
                    .and_then(|(_, rest)| rest.split_whitespace().next())
                    .unwrap_or("?");
                state != "Z" && state != "X"
            }
            Err(_) => false,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // No /proc on macOS: ask ps for the state; empty output means the pid is gone.
        match std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
        {
            Ok(out) => {
                let state = String::from_utf8_lossy(&out.stdout);
                let state = state.trim();
                !state.is_empty() && !state.starts_with('Z')
            }
            Err(_) => false,
        }
    }
}

// Arrow 1: spawn ok → Ready within ready_timeout.
#[tokio::test]
async fn spawn_ok_becomes_ready() {
    let p = TestProtocol::new(&["--ready-after-ms", "50"]);
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let pid = sup.wait_ready().await.expect("ready");
    assert_eq!(sup.state(), SupervisorState::Ready);
    assert_eq!(sup.pid(), Some(pid));
    assert!(
        matches!(next(&mut rx, Duration::from_secs(2)).await, SupervisorEvent::Spawned { pid: p, attempt: 0 } if p == pid)
    );
    assert!(
        matches!(next(&mut rx, Duration::from_secs(2)).await, SupervisorEvent::Ready { pid: p } if p == pid)
    );
    assert!(
        matches!(next(&mut rx, Duration::from_secs(2)).await, SupervisorEvent::Event(Ev::Ready(p)) if p == pid)
    );
    let s = sup.stop().await.expect("stop");
    assert_eq!(s.code, Some(0), "fake exits 0 on SIGTERM: {s:?}");
    assert!(!s.killed);
}

// Arrow 2: ENOENT → GaveUp, no restart.
#[tokio::test]
async fn missing_binary_gives_up_without_restart() {
    let mut p = TestProtocol::new(&[]);
    p.policy = RestartPolicy {
        max_restarts: 5,
        window: Duration::MAX,
        backoff: &[],
        restart_on_fatal_ready: true,
    };
    let (sup, mut rx) = Supervisor::spawn_at("/nonexistent/dir/mt-fake-sidecar".into(), p);
    match next(&mut rx, Duration::from_secs(2)).await {
        SupervisorEvent::GaveUp { reason } => {
            assert!(
                reason.contains("/nonexistent/dir/mt-fake-sidecar"),
                "{reason}"
            )
        }
        other => panic!("expected GaveUp, got {other:?}"),
    }
    assert!(sup.wait_ready().await.is_err());
    assert_eq!(sup.state(), SupervisorState::Stopped);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_err(),
        "no events after GaveUp"
    );
    sup.stop().await.expect("stop after give-up is ok");
}

// Arrow 2 through SidecarPaths::resolve (BACKEND-SPEC 1.2.1 rule 1).
#[tokio::test]
async fn unresolvable_sidecar_gives_up_with_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dir = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    let paths = mt_core::paths::SidecarPaths {
        dir: dir.clone(),
        host_suffix: "",
    };
    let (sup, mut rx) = Supervisor::spawn(paths, TestProtocol::new(&[]));
    match next(&mut rx, Duration::from_secs(2)).await {
        SupervisorEvent::GaveUp { reason } => assert!(reason.contains(dir.as_str()), "{reason}"),
        other => panic!("expected GaveUp, got {other:?}"),
    }
    assert!(sup.wait_ready().await.is_err());
}

// Arrow 3: never ready → ReadyTimeout → restart (counted) → budget → GaveUp.
#[tokio::test]
async fn never_ready_times_out_restarts_then_gives_up() {
    const B: &[Duration] = &[Duration::ZERO];
    let mut p = TestProtocol::new(&["--never-ready"]);
    p.ready_timeout = Duration::from_millis(150);
    p.stop = StopStrategy::SigTerm {
        grace: Duration::from_millis(300),
    };
    p.policy = RestartPolicy {
        max_restarts: 2,
        window: Duration::MAX,
        backoff: B,
        restart_on_fatal_ready: false,
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let evs = collect_until(&mut rx, Duration::from_secs(10), |e| {
        matches!(e, SupervisorEvent::GaveUp { .. })
    })
    .await;
    let spawned = evs
        .iter()
        .filter(|(_, e)| matches!(e, SupervisorEvent::Spawned { .. }))
        .count();
    let timeouts: Vec<u32> = evs
        .iter()
        .filter_map(|(_, e)| match e {
            SupervisorEvent::Restarting {
                attempt,
                reason: RestartReason::ReadyTimeout,
                ..
            } => Some(*attempt),
            _ => None,
        })
        .collect();
    assert_eq!(spawned, 3);
    assert_eq!(timeouts, vec![1, 2]);
    assert!(sup.wait_ready().await.is_err());
    assert_eq!(sup.state(), SupervisorState::Stopped);
}

// Arrow 4: fatal readiness → GaveUp, no restart.
#[tokio::test]
async fn fatal_ready_gives_up_without_restart() {
    let mut p = TestProtocol::new(&["--fatal-ready"]);
    p.policy = RestartPolicy {
        max_restarts: 3,
        window: Duration::MAX,
        backoff: &[],
        restart_on_fatal_ready: false,
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let evs = collect_until(&mut rx, Duration::from_secs(10), |e| {
        matches!(e, SupervisorEvent::GaveUp { .. })
    })
    .await;
    assert!(
        evs.iter()
            .any(|(_, e)| matches!(e, SupervisorEvent::Event(Ev::Fatal(_))))
    );
    assert!(
        !evs.iter()
            .any(|(_, e)| matches!(e, SupervisorEvent::Restarting { .. }))
    );
    match &evs.last().expect("events").1 {
        SupervisorEvent::GaveUp { reason } => assert!(reason.contains("fatal_ready"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        sup.wait_ready().await,
        Err(mt_capture::Error::GaveUp { .. })
    ));
}

// Arrow 4 variant: restart_on_fatal_ready = true restarts instead.
#[tokio::test]
async fn fatal_ready_restarts_when_policy_allows() {
    let mut p = TestProtocol::new(&["--fatal-ready"]);
    p.policy = RestartPolicy {
        max_restarts: 1,
        window: Duration::MAX,
        backoff: &[],
        restart_on_fatal_ready: true,
    };
    let (_sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let evs = collect_until(&mut rx, Duration::from_secs(10), |e| {
        matches!(e, SupervisorEvent::GaveUp { .. })
    })
    .await;
    let restarts = evs
        .iter()
        .filter(|(_, e)| matches!(e, SupervisorEvent::Restarting { reason: RestartReason::Requested(r), .. } if r.contains("fatal_ready")))
        .count();
    assert_eq!(restarts, 1);
}

// Arrow 5: exit code 1 ×3 within the window → three Restarting with backoff [0,1,3]×scale (±30 %), 4th → GaveUp.
#[tokio::test]
async fn exits_restart_with_backoff_then_give_up() {
    const B: &[Duration] = &[
        Duration::ZERO,
        Duration::from_millis(250),
        Duration::from_millis(750),
    ];
    let mut p = TestProtocol::new(&["--exit-after-ms", "50", "--exit-code", "1"]);
    p.policy = RestartPolicy {
        max_restarts: 3,
        window: Duration::MAX,
        backoff: B,
        restart_on_fatal_ready: false,
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let evs = collect_until(&mut rx, Duration::from_secs(15), |e| {
        matches!(e, SupervisorEvent::GaveUp { .. })
    })
    .await;

    let exits: Vec<Instant> = evs
        .iter()
        .filter_map(|(t, e)| match e {
            SupervisorEvent::Exited {
                code: Some(1),
                during_stop: false,
                ..
            } => Some(*t),
            _ => None,
        })
        .collect();
    let spawns: Vec<Instant> = evs
        .iter()
        .filter_map(|(t, e)| matches!(e, SupervisorEvent::Spawned { .. }).then_some(*t))
        .collect();
    let restarting: Vec<(u32, Duration)> = evs
        .iter()
        .filter_map(|(_, e)| match e {
            SupervisorEvent::Restarting {
                attempt,
                reason: RestartReason::Exited,
                delay,
            } => Some((*attempt, *delay)),
            _ => None,
        })
        .collect();
    assert_eq!(exits.len(), 4, "{evs:?}");
    assert_eq!(spawns.len(), 4);
    assert_eq!(
        restarting,
        vec![(1, B[0]), (2, B[1]), (3, B[2])],
        "backoff indices"
    );
    for (i, expected) in B.iter().enumerate() {
        let measured = spawns[i + 1].duration_since(exits[i]);
        let lo = expected.mul_f64(0.7);
        let hi = expected.mul_f64(1.3) + Duration::from_millis(100);
        assert!(
            measured >= lo && measured <= hi,
            "restart {i}: measured {measured:?}, expected {expected:?}"
        );
    }
    assert_eq!(sup.state(), SupervisorState::Stopped);
}

// Arrow 6: exits spread beyond the window → never GaveUp.
#[tokio::test]
async fn exits_spread_beyond_window_never_give_up() {
    const B: &[Duration] = &[Duration::ZERO];
    let mut p = TestProtocol::new(&["--exit-after-ms", "250", "--exit-code", "1"]);
    p.policy = RestartPolicy {
        max_restarts: 1,
        window: Duration::from_millis(150),
        backoff: B,
        restart_on_fatal_ready: false,
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let mut restarts = 0;
    while restarts < 4 {
        match next(&mut rx, Duration::from_secs(5)).await {
            SupervisorEvent::Restarting { .. } => restarts += 1,
            SupervisorEvent::GaveUp { reason } => panic!("gave up: {reason}"),
            _ => {}
        }
    }
    sup.stop().await.expect("stop");
}

// Arrow 7a: stop() with CloseStdin on a cooperative fake exits 0 inside grace.
#[tokio::test]
async fn stop_close_stdin_cooperative_exits_zero() {
    let mut p = TestProtocol::new(&["--exit-on-stdin-eof"]);
    p.stdin = StdinMode::Piped;
    p.stop = StopStrategy::CloseStdin {
        grace: Duration::from_secs(2),
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    sup.wait_ready().await.expect("ready");
    sup.write_stdin("hello").await.expect("stdin write");
    let t = Instant::now();
    let s = sup.stop().await.expect("stop");
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert_eq!(s.code, Some(0));
    assert_eq!(s.signal, None);
    assert!(!s.killed);
    let evs = collect_until(&mut rx, Duration::from_secs(2), |e| {
        matches!(e, SupervisorEvent::Exited { .. })
    })
    .await;
    assert!(matches!(
        evs.last().map(|(_, e)| e),
        Some(SupervisorEvent::Exited {
            during_stop: true,
            code: Some(0),
            ..
        })
    ));
}

// Arrow 7b: --ignore-sigterm escalates to SIGKILL within 2 * grace + 1 s.
#[tokio::test]
async fn stop_escalates_to_sigkill() {
    let mut p = TestProtocol::new(&["--ignore-sigterm"]);
    p.stop = StopStrategy::SigTerm {
        grace: Duration::from_millis(300),
    };
    let (sup, _rx) = Supervisor::spawn_at(fake_path(), p);
    sup.wait_ready().await.expect("ready");
    let t = Instant::now();
    let s = sup.stop().await.expect("stop");
    assert!(
        t.elapsed() <= Duration::from_millis(1600),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(s.signal, Some(9));
    assert!(s.killed);
}

// Arrow 7c: CloseStdin on a fake that ignores EOF and SIGTERM escalates through both steps.
#[tokio::test]
async fn stop_close_stdin_escalates() {
    let mut p = TestProtocol::new(&["--ignore-sigterm"]);
    p.stdin = StdinMode::Piped;
    p.stop = StopStrategy::CloseStdin {
        grace: Duration::from_millis(200),
    };
    let (sup, _rx) = Supervisor::spawn_at(fake_path(), p);
    sup.wait_ready().await.expect("ready");
    let t = Instant::now();
    let s = sup.stop().await.expect("stop");
    let took = t.elapsed();
    assert!(
        took >= Duration::from_millis(400) && took <= Duration::from_millis(1400),
        "{took:?}"
    );
    assert!(s.killed);
}

// Arrow 8: drop while running kills the child and its grandchild.
#[tokio::test]
async fn drop_kills_child_and_grandchild() {
    let p = TestProtocol::new(&["--spawn-child"]);
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let pid = sup.wait_ready().await.expect("ready");
    let mut grandchild = None;
    while grandchild.is_none() {
        if let SupervisorEvent::Event(Ev::Child(g)) = next(&mut rx, Duration::from_secs(2)).await {
            grandchild = Some(g);
        }
    }
    let grandchild = grandchild.expect("grandchild pid");
    assert!(alive(pid) && alive(grandchild));
    drop(sup);
    let deadline = Instant::now() + Duration::from_secs(3);
    while (alive(pid) || alive(grandchild)) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!alive(pid), "child {pid} survived drop");
    assert!(!alive(grandchild), "grandchild {grandchild} survived drop");
}

// Arrow 8 variant: stop() also reaps the grandchild.
#[tokio::test]
async fn stop_kills_grandchild() {
    let p = TestProtocol::new(&["--spawn-child"]);
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    sup.wait_ready().await.expect("ready");
    let mut grandchild = None;
    while grandchild.is_none() {
        if let SupervisorEvent::Event(Ev::Child(g)) = next(&mut rx, Duration::from_secs(2)).await {
            grandchild = Some(g);
        }
    }
    let grandchild = grandchild.expect("grandchild pid");
    sup.stop().await.expect("stop");
    let deadline = Instant::now() + Duration::from_secs(3);
    while alive(grandchild) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!alive(grandchild));
}

// Arrow 9a: Lines mode splits on \n only and tolerates a 1 MiB line.
#[tokio::test]
async fn lines_mode_handles_one_mib_line() {
    let mut p = TestProtocol::new(&["--stdout-line-bytes", "1048576"]);
    p.stdout = StdoutMode::Lines;
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let evs = collect_until(
        &mut rx,
        Duration::from_secs(10),
        |e| matches!(e, SupervisorEvent::Event(Ev::Line(l)) if l == "end"),
    )
    .await;
    let lines: Vec<&String> = evs
        .iter()
        .filter_map(|(_, e)| match e {
            SupervisorEvent::Event(Ev::Line(l)) => Some(l),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].len(), 1_048_576);
    assert!(lines[0].bytes().all(|b| b == b'x'));
    sup.stop().await.expect("stop");
}

// Arrow 9b: Bytes mode delivers the exact byte stream. A pipe read may end anywhere inside a chunk the helper
// wrote, so the sizes of the reads are not part of the contract; consumers frame the stream themselves.
#[tokio::test]
async fn bytes_mode_delivers_exact_chunks() {
    let mut p = TestProtocol::new(&[
        "--stdout-chunks",
        "10",
        "--chunk-bytes",
        "3200",
        "--chunk-interval-ms",
        "30",
    ]);
    p.stdout = StdoutMode::Bytes {
        read_buf: 64 * 1024,
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let mut data = Vec::new();
    while data.len() < 32_000 {
        if let SupervisorEvent::Stdout(b) = next(&mut rx, Duration::from_secs(5)).await {
            assert!(!b.is_empty(), "no empty reads");
            data.extend_from_slice(&b);
        }
    }
    assert_eq!(data.len(), 32_000);
    for (i, b) in data.iter().enumerate() {
        assert_eq!(*b as usize, i % 251, "byte {i}");
    }
    sup.stop().await.expect("stop");
}

// Arrow 10: events from a previous generation are never delivered after a restart.
#[tokio::test]
async fn previous_generation_events_are_not_delivered() {
    const B: &[Duration] = &[Duration::ZERO];
    let mut p = TestProtocol::new(&[
        "--tick-ms",
        "5",
        "--exit-after-ms",
        "150",
        "--exit-code",
        "1",
    ]);
    p.policy = RestartPolicy {
        max_restarts: 2,
        window: Duration::MAX,
        backoff: B,
        restart_on_fatal_ready: false,
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let evs = collect_until(&mut rx, Duration::from_secs(10), |e| {
        matches!(e, SupervisorEvent::GaveUp { .. })
    })
    .await;
    let mut current = None;
    let mut ticks = 0;
    for (_, e) in &evs {
        match e {
            SupervisorEvent::Spawned { pid, .. } => current = Some(*pid),
            SupervisorEvent::Exited { .. } => {}
            SupervisorEvent::Event(Ev::Tick(p)) | SupervisorEvent::Event(Ev::Ready(p)) => {
                ticks += 1;
                assert_eq!(Some(*p), current, "event from a stale generation");
            }
            _ => {}
        }
    }
    assert!(ticks > 3, "{evs:?}");
    drop(sup);
}

// request_restart counts against the budget and switches generation.
#[tokio::test]
async fn request_restart_counts_against_budget() {
    const B: &[Duration] = &[Duration::ZERO];
    let mut p = TestProtocol::new(&["--tick-ms", "5"]);
    p.stop = StopStrategy::SigTerm {
        grace: Duration::from_millis(500),
    };
    p.policy = RestartPolicy {
        max_restarts: 1,
        window: Duration::MAX,
        backoff: B,
        restart_on_fatal_ready: false,
    };
    let (sup, mut rx) = Supervisor::spawn_at(fake_path(), p);
    let first = sup.wait_ready().await.expect("ready");
    sup.request_restart("no_audio_delivered")
        .await
        .expect("restart");
    let evs = collect_until(&mut rx, Duration::from_secs(5), |e| {
        matches!(e, SupervisorEvent::Restarting { .. })
    })
    .await;
    assert!(evs.iter().any(|(_, e)| matches!(
        e,
        SupervisorEvent::Restarting { reason: RestartReason::Requested(r), .. } if r == "no_audio_delivered"
    )));
    let second = sup.wait_ready().await.expect("ready again");
    assert_ne!(first, second);
    sup.request_restart("device_invalidated")
        .await
        .expect("second request");
    let evs = collect_until(&mut rx, Duration::from_secs(5), |e| {
        matches!(e, SupervisorEvent::GaveUp { .. })
    })
    .await;
    assert!(matches!(
        evs.last().map(|(_, e)| e),
        Some(SupervisorEvent::GaveUp { .. })
    ));
}

#[tokio::test]
async fn write_stdin_without_pipe_is_an_error() {
    let (sup, _rx) = Supervisor::spawn_at(fake_path(), TestProtocol::new(&[]));
    sup.wait_ready().await.expect("ready");
    assert!(sup.write_stdin("x").await.is_err());
    sup.stop().await.expect("stop");
}
