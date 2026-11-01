//! Sidecars never outlive the app: the in-process kill at exit and the reaping of a crashed run's leftovers at the
//! next launch (`supervisor::registry`). Own test binary: `kill_all` signals every child of this process.
//!
//! Run `cargo build -p mt-fakes` first (or set `MT_SIDECAR_DIR`).
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

use camino::Utf8PathBuf;
use mt_capture::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    registry,
};

const FAKE: &str = "mt-fake-sidecar";

fn fake_path() -> Utf8PathBuf {
    let dir = std::env::var("MT_SIDECAR_DIR")
        .map(Utf8PathBuf::from)
        .unwrap_or_else(|_| {
            Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug")
        });
    let p = dir.join(FAKE);
    assert!(p.exists(), "{p} missing: run `cargo build -p mt-fakes`");
    p
}

struct Fake;

impl SidecarProtocol for Fake {
    const NAME: &'static str = FAKE;
    type Event = ();

    fn argv(&self) -> Vec<OsString> {
        vec!["--ready-after-ms".into(), "10".into()]
    }
    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![("MT_FAKE_TIME_SCALE".into(), "1".into())]
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Null
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Null
    }
    fn parse_stderr(&mut self, line: &str) -> Option<()> {
        line.starts_with("ready ").then_some(())
    }
    fn readiness(&self, _ev: &()) -> Readiness {
        Readiness::Ready
    }
    fn ready_timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
    fn restart(&self) -> RestartPolicy {
        RestartPolicy::NEVER
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: Duration::from_secs(2),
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

async fn wait_dead(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

fn records(dir: &Utf8PathBuf) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .expect("read dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn sidecars_are_recorded_killed_at_exit_and_reaped_after_a_crash() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
    let dir = root.join("sidecars");
    let crashed = root.join("crashed-run");
    std::fs::create_dir_all(&crashed).expect("mkdir");
    registry::set_dir(Some(dir.clone()));

    // A clean stop leaves no record.
    let (sup, _rx) = Supervisor::spawn_at(fake_path(), Fake);
    let pid = sup.wait_ready().await.expect("ready");
    assert_eq!(records(&dir), vec![format!("{pid}.pid")]);
    assert_eq!(registry::live_pids(), vec![pid]);
    sup.stop().await.expect("stop");
    assert!(records(&dir).is_empty(), "record removed after a stop");
    assert!(registry::live_pids().is_empty());

    // A crash: the app is gone, its child (own process group) is not. The next launch finds the record.
    let (sup, _rx) = Supervisor::spawn_at(fake_path(), Fake);
    let pid = sup.wait_ready().await.expect("ready");
    let rec = format!("{pid}.pid");
    std::fs::copy(dir.join(&rec), crashed.join(&rec)).expect("copy record");
    assert_eq!(registry::reap_orphans(&crashed), vec![pid]);
    assert!(
        wait_dead(pid).await,
        "orphaned sidecar {pid} was not killed"
    );
    assert!(
        records(&crashed).is_empty(),
        "record of a reaped orphan removed"
    );
    drop(sup);

    // App exit while a background task still owns a child (the diarizer during processing): killed synchronously.
    let (sup, _rx) = Supervisor::spawn_at(fake_path(), Fake);
    let pid = sup.wait_ready().await.expect("ready");
    assert_eq!(registry::kill_all(), 1);
    assert!(wait_dead(pid).await, "sidecar {pid} survived kill_all");
    drop(sup);

    // A recorded pid now used by another program is left alone; a dead pid's record is just removed.
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("spawn sleep");
    let other_pid = other.id();
    std::fs::write(
        crashed.join(format!("{other_pid}.pid")),
        fake_path().as_str(),
    )
    .expect("record");
    std::fs::write(crashed.join("4194303.pid"), fake_path().as_str()).expect("record");
    std::fs::write(crashed.join("notes.txt"), "not a record").expect("other file");
    assert!(registry::reap_orphans(&crashed).is_empty());
    assert!(alive(other_pid), "an unrelated process must not be killed");
    assert_eq!(records(&crashed), vec!["notes.txt".to_owned()]);
    let _ = other.kill();
    let _ = other.wait();

    registry::set_dir(None);
}
