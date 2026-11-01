//! System-audio permission probe (BACKEND-SPEC 1.2.13).
//!
//! The probe spawns `macos-audio-tap` with stdout discarded and classifies its first protocol line: `start` means the
//! system-audio permission is granted, `error{code: permission_denied}` means denied. Probes are serialised by a
//! process-wide lock, and a recording session registers its tap through [`TapInUse`] under the same lock, so a probe
//! never runs while a session holds the tap.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use mt_core::paths::SidecarPaths;

use crate::audio_tap::{AudioTapProtocol, TapEvent};
use crate::constants::{PROBE_TIMEOUT_MS, TAP_STOP_GRACE_MS};
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};

/// Outcome of [`probe_system_audio`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeResult {
    /// The tap started.
    Granted,
    /// The tap reported `permission_denied`.
    Denied,
    /// Anything else (missing binary, unsupported OS, timeout, tap busy), with a reason for logs.
    Unknown(String),
}

/// Serialises probes and session tap starts.
static PROBE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Number of recording sessions currently holding the tap.
static SESSION_TAPS: AtomicUsize = AtomicUsize::new(0);

/// RAII registration of a session-owned tap; a probe started while one exists returns `Unknown`.
#[derive(Debug)]
pub struct TapInUse(());

impl TapInUse {
    /// Registers a tap user, waiting for a running probe to finish first.
    pub async fn acquire() -> Self {
        let _guard = PROBE_LOCK.lock().await;
        SESSION_TAPS.fetch_add(1, Ordering::AcqRel);
        Self(())
    }
}

impl Drop for TapInUse {
    fn drop(&mut self) {
        SESSION_TAPS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The tap protocol with stdout discarded, a 60 s readiness window and no restarts.
#[derive(Clone, Debug, Default)]
struct ProbeProtocol(AudioTapProtocol);

impl SidecarProtocol for ProbeProtocol {
    const NAME: &'static str = <AudioTapProtocol as SidecarProtocol>::NAME;
    type Event = TapEvent;

    fn argv(&self) -> Vec<std::ffi::OsString> {
        self.0.argv()
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Null
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Null
    }
    fn parse_stderr(&mut self, line: &str) -> Option<TapEvent> {
        self.0.parse_stderr(line)
    }
    fn readiness(&self, ev: &TapEvent) -> Readiness {
        self.0.readiness(ev)
    }
    fn ready_timeout(&self) -> Duration {
        Duration::from_millis(PROBE_TIMEOUT_MS)
    }
    fn restart(&self) -> RestartPolicy {
        RestartPolicy::NEVER
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: Duration::from_millis(TAP_STOP_GRACE_MS),
        }
    }
}

/// Spawns the tap with stdout null, waits up to 60 s for start (Granted) or error.code == permission_denied
/// (Denied), then stops it. Serialised: a probe never runs while a recording session holds the tap.
pub async fn probe_system_audio(paths: &SidecarPaths) -> ProbeResult {
    let _guard = PROBE_LOCK.lock().await;
    if SESSION_TAPS.load(Ordering::Acquire) > 0 {
        return ProbeResult::Unknown("the tap is in use by a recording session".into());
    }
    let (sup, events) = Supervisor::spawn(paths.clone(), ProbeProtocol::default());
    let deadline = Duration::from_millis(PROBE_TIMEOUT_MS).saturating_add(Duration::from_secs(2));
    let result = match tokio::time::timeout(deadline, classify(events)).await {
        Ok(r) => r,
        Err(_) => ProbeResult::Unknown(format!("no answer within {PROBE_TIMEOUT_MS} ms")),
    };
    if let Err(e) = sup.stop().await {
        tracing::warn!(error = %e, "probe tap did not stop cleanly");
    }
    tracing::info!(result = ?result, "system audio probe");
    result
}

async fn classify(
    mut events: tokio::sync::mpsc::Receiver<SupervisorEvent<TapEvent>>,
) -> ProbeResult {
    let mut last_error: Option<String> = None;
    while let Some(ev) = events.recv().await {
        match ev {
            SupervisorEvent::Ready { .. } | SupervisorEvent::Event(TapEvent::Start { .. }) => {
                return ProbeResult::Granted;
            }
            SupervisorEvent::Event(TapEvent::Error { code, .. }) => {
                if code == "permission_denied" {
                    return ProbeResult::Denied;
                }
                last_error = Some(code);
            }
            SupervisorEvent::GaveUp { reason } => {
                return ProbeResult::Unknown(last_error.unwrap_or(reason));
            }
            SupervisorEvent::Exited { code, signal, .. } => {
                last_error.get_or_insert_with(|| format!("exited code={code:?} signal={signal:?}"));
            }
            _ => {}
        }
    }
    ProbeResult::Unknown(last_error.unwrap_or_else(|| "tap supervisor ended".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn classify_maps_events() {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tx.send(SupervisorEvent::Event(TapEvent::Error {
            code: "permission_denied".into(),
            message: None,
            operation: None,
            status: None,
        }))
        .await
        .expect("send");
        assert_eq!(classify(rx).await, ProbeResult::Denied);

        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tx.send(SupervisorEvent::Ready { pid: 1 })
            .await
            .expect("send");
        assert_eq!(classify(rx).await, ProbeResult::Granted);

        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tx.send(SupervisorEvent::Event(TapEvent::Error {
            code: "unsupported_os".into(),
            message: None,
            operation: None,
            status: None,
        }))
        .await
        .expect("send");
        tx.send(SupervisorEvent::GaveUp {
            reason: "fatal".into(),
        })
        .await
        .expect("send");
        assert_eq!(
            classify(rx).await,
            ProbeResult::Unknown("unsupported_os".into())
        );
    }

    #[tokio::test]
    async fn probe_refuses_while_a_session_holds_the_tap() {
        let held = TapInUse::acquire().await;
        let paths = SidecarPaths {
            dir: camino::Utf8PathBuf::from("/nonexistent"),
            host_suffix: "",
        };
        let r = probe_system_audio(&paths).await;
        assert!(
            matches!(r, ProbeResult::Unknown(ref m) if m.contains("in use")),
            "{r:?}"
        );
        drop(held);
    }
}
