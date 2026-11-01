//! Shared helpers of the fake-driven integration tests.
//!
//! The fakes are located through `MT_SIDECAR_DIR` (falling back to `<workspace>/target/debug`); run
//! `cargo build -p mt-fakes` first. Scenarios are selected through process environment variables that the spawned
//! fakes inherit, so every test of a binary holds [`env_lock`] for its whole duration (tests stay deterministic even
//! though the harness runs them on parallel threads).
#![allow(dead_code)]

use std::ffi::OsString;
use std::time::Duration;

use camino::Utf8PathBuf;
use mt_core::paths::SidecarPaths;

/// Default scale when the environment does not set one (BACKEND-SPEC 7.1 test value).
pub const DEFAULT_SCALE: f64 = 0.05;

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Serialises tests that touch the environment.
pub async fn env_lock() -> tokio::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().await
}

/// The directory holding the fake binaries.
pub fn sidecar_dir() -> Utf8PathBuf {
    let dir = std::env::var("MT_SIDECAR_DIR")
        .map(Utf8PathBuf::from)
        .unwrap_or_else(|_| {
            Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug")
        });
    let probe = dir.join("macos-audio-tap");
    assert!(
        probe.exists(),
        "{probe} missing: run `cargo build -p mt-fakes` (or set MT_SIDECAR_DIR)"
    );
    dir
}

/// `SidecarPaths` for the fakes.
pub fn sidecars() -> SidecarPaths {
    SidecarPaths {
        dir: sidecar_dir(),
        host_suffix: "",
    }
}

/// The fixture directory.
pub fn fixture(name: &str) -> Utf8PathBuf {
    Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Sets environment variables while held; restores the previous values on drop. Only use while holding
/// [`env_lock`] and before spawning the processes that should inherit them.
pub struct EnvGuard {
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvGuard {
    /// Applies `vars` (`None` removes the variable).
    pub fn set(vars: &[(&str, Option<&str>)]) -> Self {
        let mut saved = Vec::new();
        for (k, v) in vars {
            saved.push(((*k).to_owned(), std::env::var_os(k)));
            // SAFETY: callers hold `env_lock`, so no other test thread reads or writes the environment while the
            // variables change; the tokio workers of this test have not spawned any child yet.
            unsafe {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in self.saved.drain(..).rev() {
            // SAFETY: as in `set`.
            unsafe {
                match v {
                    Some(v) => std::env::set_var(&k, v),
                    None => std::env::remove_var(&k),
                }
            }
        }
    }
}

/// The time scale the fakes run at (`MT_FAKE_TIME_SCALE`, else [`DEFAULT_SCALE`] which [`ensure_scale`] sets).
pub fn scale() -> f64 {
    std::env::var("MT_FAKE_TIME_SCALE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| *v > 0.0)
        .unwrap_or(DEFAULT_SCALE)
}

/// Sets `MT_FAKE_TIME_SCALE` to [`DEFAULT_SCALE`] when unset (hold [`env_lock`]).
pub fn ensure_scale() -> Option<EnvGuard> {
    if std::env::var_os("MT_FAKE_TIME_SCALE").is_none() {
        Some(EnvGuard::set(&[("MT_FAKE_TIME_SCALE", Some("0.05"))]))
    } else {
        None
    }
}

/// A scripted duration in wall time.
pub fn scaled(ms: u64) -> Duration {
    Duration::from_secs_f64(ms as f64 / 1000.0 * scale())
}

/// Receives until `pred` matches or `timeout` passes; returns everything received (the match last).
pub async fn recv_until<T: std::fmt::Debug>(
    rx: &mut tokio::sync::mpsc::Receiver<T>,
    timeout: Duration,
    mut pred: impl FnMut(&T) -> bool,
) -> (Vec<T>, bool) {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut seen = Vec::new();
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(v)) => {
                let hit = pred(&v);
                seen.push(v);
                if hit {
                    return (seen, true);
                }
            }
            Ok(None) | Err(_) => return (seen, false),
        }
    }
}
