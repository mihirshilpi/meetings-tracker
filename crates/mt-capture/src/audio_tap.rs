//! Audio tap sidecar client (BACKEND-SPEC 1.2.2).
//!
//! [`AudioTapProtocol`] describes `macos-audio-tap` to the generic supervisor: PCM16 LE mono on stdout (a byte
//! stream, never framed), JSON lines on stderr. [`AudioTapClient`] owns the supervisor in a background task, turns
//! the byte stream into i16 chunks, and drives the [`TapWatchdog`] (stall 6 s, `device_invalidated`, gone-quiet,
//! 3-restart budget) from the owner's 1 s tick.

use std::time::{Duration, Instant};

use mt_core::paths::{SIDECAR_AUDIO_TAP, SidecarPaths};
use serde::Deserialize;
use tokio::sync::{mpsc, oneshot};

use crate::Result;
use crate::constants::{
    AUDIBLE_RMS, TAP_BACKOFF, TAP_MAX_RESTARTS, TAP_OUTPUT_CHANNEL_CAPACITY, TAP_RESTART_WINDOW_MS,
    TAP_STOP_GRACE_MS,
};
use crate::pcm::{PcmAssembler, rms_i16};
use crate::supervisor::{
    Readiness, RestartPolicy, RestartReason, SidecarProtocol, StdinMode, StdoutMode, StopStrategy,
    Supervisor, SupervisorEvent,
};
use crate::tap_watchdog::{TapWatchdog, WatchdogAction, reason_label};

/// `macos-audio-tap` argv and protocol.
#[derive(Clone, Debug)]
pub struct AudioTapProtocol {
    /// 16000
    pub sample_rate: u32,
    /// 100
    pub chunk_ms: u32,
}

impl Default for AudioTapProtocol {
    fn default() -> Self {
        Self {
            sample_rate: crate::constants::TAP_SAMPLE_RATE,
            chunk_ms: crate::constants::TAP_CHUNK_MS,
        }
    }
}

/// One stderr JSON line of the tap (`reference/audio-capture.md` 1.5).
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TapEvent {
    /// Running and permission granted.
    Start {
        /// Output rate.
        #[serde(rename = "sampleRate")]
        sample_rate: u32,
        /// Always 1.
        channels: u8,
        /// Always 16.
        #[serde(rename = "bitsPerChannel")]
        bits_per_channel: u8,
    },
    /// After teardown.
    Stop,
    /// Non-fatal condition.
    Warning {
        /// device_invalidated | listener_unavailable
        code: String,
        /// e.g. default_output_changed | device_not_alive
        reason: Option<String>,
        /// Human-readable.
        message: Option<String>,
    },
    /// Start failure (fatal, exit 1) or `convert_failed` (non-fatal).
    Error {
        /// permission_denied | unsupported_os | start_failed | convert_failed | `<coreaudio` op>
        code: String,
        /// Human-readable.
        message: Option<String>,
        /// The CoreAudio operation.
        operation: Option<String>,
        /// The OSStatus.
        status: Option<i64>,
    },
    /// Forward compatibility.
    #[serde(other)]
    Unknown,
}

/// Error codes after which the tap never recovers on its own.
fn is_fatal_code(code: &str) -> bool {
    code != "convert_failed"
}

/// Maps a fatal tap error code to a static label for [`WatchdogAction::Interrupted`].
fn fatal_label(code: &str) -> &'static str {
    match code {
        "permission_denied" => "permission_denied",
        "unsupported_os" => "unsupported_os",
        "start_failed" => "start_failed",
        _ => "tap_error",
    }
}

impl SidecarProtocol for AudioTapProtocol {
    const NAME: &'static str = SIDECAR_AUDIO_TAP;
    type Event = TapEvent;

    /// ["--sample-rate","16000","--chunk-ms","100"]
    fn argv(&self) -> Vec<std::ffi::OsString> {
        vec![
            "--sample-rate".into(),
            self.sample_rate.to_string().into(),
            "--chunk-ms".into(),
            self.chunk_ms.to_string().into(),
        ]
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Null
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Bytes {
            read_buf: crate::constants::STDOUT_READ_BUF_BYTES,
        }
    }
    fn parse_stderr(&mut self, line: &str) -> Option<TapEvent> {
        parse_json_line(line, Self::NAME)
    }
    /// Start -> Ready; `Error{permission_denied|unsupported_os|start_failed|<op>}` before Ready -> Fatal(code);
    /// Error{convert_failed} -> Neutral.
    fn readiness(&self, ev: &TapEvent) -> Readiness {
        match ev {
            TapEvent::Start { .. } => Readiness::Ready,
            TapEvent::Error { code, .. } if is_fatal_code(code) => Readiness::Fatal(code.clone()),
            _ => Readiness::Neutral,
        }
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::TAP_READY_TIMEOUT_MS)
    }
    /// `{ max_restarts: 3, window: 10 min, backoff: [0, 1 s, 3 s], restart_on_fatal_ready: false }`
    /// (BACKEND-SPEC 4.1 `TAP_RESTART_WINDOW_MS`; the same budget as the watchdog so both exhaust together).
    fn restart(&self) -> RestartPolicy {
        RestartPolicy {
            max_restarts: TAP_MAX_RESTARTS,
            window: Duration::from_millis(TAP_RESTART_WINDOW_MS),
            backoff: &TAP_BACKOFF,
            restart_on_fatal_ready: false,
        }
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: std::time::Duration::from_millis(crate::constants::TAP_STOP_GRACE_MS),
        }
    }
}

/// Parses one NDJSON line, ignoring (and logging) anything that is not JSON.
pub(crate) fn parse_json_line<T: serde::de::DeserializeOwned>(
    line: &str,
    sidecar: &'static str,
) -> Option<T> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    match serde_json::from_str(line) {
        Ok(ev) => Some(ev),
        Err(e) => {
            tracing::debug!(sidecar, error = %e, line, "non-protocol output line");
            None
        }
    }
}

/// What the tap client reports to the capture session.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioTapOutput {
    /// Exactly what arrived, 1..n chunks.
    Pcm(Vec<i16>),
    /// The first `start` of this client.
    Started,
    /// System audio stopped; `recovering` tells whether a restart is under way.
    Interrupted {
        /// Reason label (`no_audio_delivered`, `device_invalidated`, `exited`, `permission_denied`, ...).
        reason: String,
        /// false: the budget is exhausted or the error is fatal; the client is done.
        recovering: bool,
    },
    /// Audio flows again after an interruption.
    Recovered,
    /// The supervisor gave up; no more audio from this client.
    Fatal(String),
}

enum TapCmd {
    Tick(Instant),
    Stop(oneshot::Sender<Result<()>>),
}

/// Owns the supervisor and turns the byte stream into i16 chunks + feeds the watchdog.
pub struct AudioTapClient {
    cmd: mpsc::Sender<TapCmd>,
    task: tokio::task::JoinHandle<()>,
}

impl AudioTapClient {
    /// Spawns the tap (must be called within a Tokio runtime). Outputs arrive on the returned channel until the
    /// client is stopped or gives up.
    pub fn start(paths: SidecarPaths) -> (Self, mpsc::Receiver<AudioTapOutput>) {
        let (sup, sup_rx) = Supervisor::spawn(paths, AudioTapProtocol::default());
        Self::with_supervisor(sup, sup_rx)
    }

    fn with_supervisor(
        sup: Supervisor<AudioTapProtocol>,
        sup_rx: mpsc::Receiver<SupervisorEvent<TapEvent>>,
    ) -> (Self, mpsc::Receiver<AudioTapOutput>) {
        let (out_tx, out_rx) = mpsc::channel(TAP_OUTPUT_CHANNEL_CAPACITY);
        let (cmd_tx, cmd_rx) = mpsc::channel(16);
        let worker = TapWorker {
            sup: Some(sup),
            out: out_tx,
            watchdog: TapWatchdog::new(),
            pcm: PcmAssembler::default(),
            ever_started: false,
            interruption_reported: false,
            last_fatal_code: None,
            done: false,
        };
        let task = tokio::spawn(worker.run(sup_rx, cmd_rx));
        (Self { cmd: cmd_tx, task }, out_rx)
    }

    /// Called by `CaptureSession`'s 1 s ticker; drives `TapWatchdog`.
    pub fn tick(&mut self, now: Instant) {
        if let Err(e) = self.cmd.try_send(TapCmd::Tick(now)) {
            tracing::debug!(error = %e, "tap tick dropped");
        }
    }

    /// Stops the helper (SIGTERM, 5 s, SIGKILL) and ends the output channel.
    pub async fn stop(self) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        if self.cmd.send(TapCmd::Stop(tx)).await.is_err() {
            return Ok(());
        }
        let budget = Duration::from_millis(TAP_STOP_GRACE_MS * 2 + 3_000);
        let res = match tokio::time::timeout(budget, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Ok(()),
            Err(_) => {
                tracing::error!("audio tap client did not stop in time; aborting");
                self.task.abort();
                return Ok(());
            }
        };
        if let Err(e) = self.task.await {
            tracing::warn!(error = %e, "audio tap client task ended abnormally");
        }
        res
    }
}

struct TapWorker {
    sup: Option<Supervisor<AudioTapProtocol>>,
    out: mpsc::Sender<AudioTapOutput>,
    watchdog: TapWatchdog,
    pcm: PcmAssembler,
    ever_started: bool,
    interruption_reported: bool,
    last_fatal_code: Option<String>,
    /// No more outputs except the final ones; the supervisor is stopped or gave up.
    done: bool,
}

impl TapWorker {
    async fn run(
        mut self,
        mut sup_rx: mpsc::Receiver<SupervisorEvent<TapEvent>>,
        mut cmd_rx: mpsc::Receiver<TapCmd>,
    ) {
        let mut sup_open = true;
        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(TapCmd::Tick(now)) => {
                        if !self.done {
                            let action = self.watchdog.tick(now);
                            self.act(action).await;
                        }
                    }
                    Some(TapCmd::Stop(reply)) => {
                        let res = self.stop_supervisor().await;
                        let _ = reply.send(res);
                        return;
                    }
                    None => {
                        // Handle dropped without stop(): dropping the supervisor kills the helper.
                        return;
                    }
                },
                ev = sup_rx.recv(), if sup_open => match ev {
                    Some(ev) => self.on_supervisor_event(ev).await,
                    None => sup_open = false,
                },
            }
        }
    }

    async fn on_supervisor_event(&mut self, ev: SupervisorEvent<TapEvent>) {
        let now = Instant::now();
        match ev {
            SupervisorEvent::Spawned { pid, attempt } => {
                tracing::debug!(pid, attempt, "audio tap spawned");
                // A new generation: never splice bytes of two processes into one sample.
                self.pcm.reset();
            }
            SupervisorEvent::Ready { .. } => {}
            SupervisorEvent::Event(TapEvent::Start {
                sample_rate,
                channels,
                bits_per_channel,
            }) => {
                tracing::info!(sample_rate, channels, bits_per_channel, "audio tap started");
                if sample_rate != crate::constants::TAP_SAMPLE_RATE || channels != 1 {
                    tracing::warn!(sample_rate, channels, "unexpected tap format");
                }
                let action = self.watchdog.record_started(now);
                if !self.ever_started {
                    self.ever_started = true;
                    self.send(AudioTapOutput::Started).await;
                }
                self.act(action).await;
            }
            SupervisorEvent::Event(TapEvent::Warning {
                code,
                reason,
                message,
            }) => {
                tracing::warn!(%code, ?reason, ?message, "audio tap warning");
                if code == "device_invalidated" {
                    let action = self.watchdog.report_device_invalidated(now);
                    self.act(action).await;
                }
            }
            SupervisorEvent::Event(TapEvent::Error {
                code,
                message,
                operation,
                status,
            }) => {
                tracing::warn!(%code, ?message, ?operation, ?status, "audio tap error");
                if is_fatal_code(&code) {
                    self.last_fatal_code = Some(code);
                }
            }
            SupervisorEvent::Event(TapEvent::Stop) => tracing::debug!("audio tap reported stop"),
            SupervisorEvent::Event(TapEvent::Unknown) => {}
            SupervisorEvent::Stdout(bytes) => {
                if self.done {
                    return;
                }
                let samples = self.pcm.push(&bytes);
                if samples.is_empty() {
                    return;
                }
                let audible = rms_i16(&samples) >= AUDIBLE_RMS;
                self.watchdog.record_chunk(now, audible);
                self.send(AudioTapOutput::Pcm(samples)).await;
            }
            SupervisorEvent::Exited {
                pid,
                code,
                signal,
                during_stop,
            } => {
                tracing::debug!(pid, ?code, ?signal, during_stop, "audio tap exited");
            }
            SupervisorEvent::Restarting { reason, .. } => match reason {
                // The supervisor restarts on its own for these; count them in the watchdog.
                RestartReason::Exited | RestartReason::ReadyTimeout => {
                    let action = if reason == RestartReason::ReadyTimeout {
                        self.watchdog.report_exited(now).relabel(&reason)
                    } else {
                        self.watchdog.report_exited(now)
                    };
                    self.act(action).await;
                }
                // Restarts we requested were already counted when the watchdog asked for them.
                RestartReason::Requested(_) => {}
            },
            SupervisorEvent::GaveUp { reason } => {
                if !self.done {
                    let label = match self.last_fatal_code.clone() {
                        Some(code) => {
                            let action = self.watchdog.report_fatal(fatal_label(&code));
                            self.act(action).await;
                            code
                        }
                        None => {
                            self.done = true;
                            self.send(AudioTapOutput::Interrupted {
                                reason: reason.clone(),
                                recovering: false,
                            })
                            .await;
                            reason.clone()
                        }
                    };
                    tracing::error!(%reason, %label, "audio tap gave up");
                }
                self.done = true;
                self.send(AudioTapOutput::Fatal(reason)).await;
            }
        }
    }

    async fn act(&mut self, action: WatchdogAction) {
        match action {
            WatchdogAction::None => {}
            WatchdogAction::Restart(reason) => {
                let label = reason_label(&reason);
                if let RestartReason::Requested(r) = &reason {
                    tracing::warn!(reason = %r, "watchdog restarts the audio tap");
                    self.watchdog.restart_started();
                    let ok = match &self.sup {
                        Some(sup) => sup.request_restart(r).await.is_ok(),
                        None => false,
                    };
                    if !ok {
                        // The supervisor is gone (stopped or gave up); its GaveUp event reports the loss.
                        let _ = self.watchdog.restart_finished(Instant::now(), false);
                    }
                }
                if !self.interruption_reported {
                    self.interruption_reported = true;
                    self.send(AudioTapOutput::Interrupted {
                        reason: label.to_owned(),
                        recovering: true,
                    })
                    .await;
                }
            }
            WatchdogAction::Interrupted { reason, recovering } => {
                self.interruption_reported = true;
                self.send(AudioTapOutput::Interrupted {
                    reason: reason.to_owned(),
                    recovering,
                })
                .await;
                if !recovering {
                    tracing::error!(%reason, "system audio is lost for this session");
                    self.done = true;
                    if let Err(e) = self.stop_supervisor().await {
                        tracing::warn!(error = %e, "stopping the audio tap failed");
                    }
                }
            }
            WatchdogAction::Resumed => {
                self.interruption_reported = false;
                tracing::info!("system audio recovered");
                self.send(AudioTapOutput::Recovered).await;
            }
        }
    }

    async fn stop_supervisor(&mut self) -> Result<()> {
        match self.sup.take() {
            Some(sup) => sup.stop().await.map(|_| ()),
            None => Ok(()),
        }
    }

    async fn send(&self, out: AudioTapOutput) {
        // A dropped receiver means the session is gone; nothing to do.
        let _ = self.out.send(out).await;
    }
}

trait Relabel {
    fn relabel(self, reason: &RestartReason) -> Self;
}

impl Relabel for WatchdogAction {
    /// The watchdog counts supervisor-initiated restarts as `Exited`; keep the real reason for reporting.
    fn relabel(self, reason: &RestartReason) -> Self {
        match self {
            WatchdogAction::Restart(_) => WatchdogAction::Restart(reason.clone()),
            WatchdogAction::Interrupted { recovering, .. } => WatchdogAction::Interrupted {
                reason: reason_label(reason),
                recovering,
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_matches_spec() {
        let argv: Vec<String> = AudioTapProtocol::default()
            .argv()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(argv, ["--sample-rate", "16000", "--chunk-ms", "100"]);
    }

    #[test]
    fn parses_reference_lines() {
        let mut p = AudioTapProtocol::default();
        let start = p
            .parse_stderr(r#"{"type":"start","sampleRate":16000,"channels":1,"bitsPerChannel":16}"#)
            .expect("start");
        assert_eq!(p.readiness(&start), Readiness::Ready);
        let warn = p.parse_stderr(r#"{"type":"warning","code":"device_invalidated","reason":"default_output_changed","message":"x"}"#);
        assert!(
            matches!(warn, Some(TapEvent::Warning { ref code, .. }) if code == "device_invalidated")
        );
        let denied = p
            .parse_stderr(r#"{"type":"error","code":"permission_denied","message":"Failed to create process tap","operation":"create_process_tap","status":1852797029}"#)
            .expect("error");
        assert_eq!(
            p.readiness(&denied),
            Readiness::Fatal("permission_denied".into())
        );
        let convert = p
            .parse_stderr(r#"{"type":"error","code":"convert_failed","message":null,"operation":null,"status":null}"#)
            .expect("convert");
        assert_eq!(p.readiness(&convert), Readiness::Neutral);
        let op = p
            .parse_stderr(r#"{"type":"error","code":"create_aggregate_device"}"#)
            .expect("op");
        assert!(matches!(p.readiness(&op), Readiness::Fatal(_)));
        assert!(matches!(
            p.parse_stderr(r#"{"type":"stop"}"#),
            Some(TapEvent::Stop)
        ));
        assert!(matches!(
            p.parse_stderr(r#"{"type":"future_thing","x":1}"#),
            Some(TapEvent::Unknown)
        ));
        assert!(p.parse_stderr("Non-JSON diagnostics").is_none());
        assert!(p.parse_stderr("   ").is_none());
    }

    #[test]
    fn restart_policy_matches_watchdog_budget() {
        let p = AudioTapProtocol::default().restart();
        assert_eq!(p.max_restarts, 3);
        assert_eq!(p.backoff, &TAP_BACKOFF);
        assert!(!p.restart_on_fatal_ready);
    }

    fn worker() -> (TapWorker, mpsc::Receiver<AudioTapOutput>) {
        let (tx, rx) = mpsc::channel(4096);
        (
            TapWorker {
                sup: None,
                out: tx,
                watchdog: TapWatchdog::new(),
                pcm: PcmAssembler::default(),
                ever_started: false,
                interruption_reported: false,
                last_fatal_code: None,
                done: false,
            },
            rx,
        )
    }

    fn start_ev() -> SupervisorEvent<TapEvent> {
        SupervisorEvent::Event(TapEvent::Start {
            sample_rate: 16_000,
            channels: 1,
            bits_per_channel: 16,
        })
    }

    fn drain(rx: &mut mpsc::Receiver<AudioTapOutput>) -> Vec<AudioTapOutput> {
        let mut v = Vec::new();
        while let Ok(o) = rx.try_recv() {
            v.push(o);
        }
        v
    }

    #[tokio::test]
    async fn framing_across_arbitrary_read_boundaries() {
        // 2 s of a ramp, delivered in slices of 1..4000 bytes (deterministic pseudo-random sizes).
        let samples: Vec<i16> = (0..32_000).map(|i| (i % 30_000) as i16 - 15_000).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let (mut w, mut rx) = worker();
        w.on_supervisor_event(SupervisorEvent::Spawned { pid: 1, attempt: 0 })
            .await;
        w.on_supervisor_event(start_ev()).await;
        let mut pos = 0usize;
        let mut seed: u32 = 12345;
        while pos < bytes.len() {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let n = (1 + (seed >> 8) as usize % 4000).min(bytes.len() - pos);
            w.on_supervisor_event(SupervisorEvent::Stdout(bytes::Bytes::copy_from_slice(
                &bytes[pos..pos + n],
            )))
            .await;
            pos += n;
        }
        let out = drain(&mut rx);
        assert_eq!(out.first(), Some(&AudioTapOutput::Started));
        let got: Vec<i16> = out
            .into_iter()
            .filter_map(|o| match o {
                AudioTapOutput::Pcm(s) => Some(s),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(got, samples);
    }

    #[tokio::test]
    async fn a_new_generation_drops_the_odd_byte_of_the_old_one() {
        let (mut w, mut rx) = worker();
        w.on_supervisor_event(start_ev()).await;
        // Old process dies after writing half a sample.
        w.on_supervisor_event(SupervisorEvent::Stdout(bytes::Bytes::from_static(&[
            0x01, 0x02, 0x03,
        ])))
        .await;
        w.on_supervisor_event(SupervisorEvent::Spawned { pid: 2, attempt: 1 })
            .await;
        w.on_supervisor_event(SupervisorEvent::Stdout(bytes::Bytes::from_static(&[
            0x10, 0x00,
        ])))
        .await;
        let pcm: Vec<Vec<i16>> = drain(&mut rx)
            .into_iter()
            .filter_map(|o| match o {
                AudioTapOutput::Pcm(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(pcm, vec![vec![0x0201], vec![0x0010]]);
    }

    #[tokio::test]
    async fn interrupted_then_recovered_once_per_outage() {
        let (mut w, mut rx) = worker();
        let t0 = Instant::now();
        w.on_supervisor_event(start_ev()).await;
        w.on_supervisor_event(SupervisorEvent::Stdout(bytes::Bytes::from(vec![0u8; 3200])))
            .await;
        // Stall: the watchdog asks for a restart; without a supervisor the request fails and is reported.
        let stall = w.watchdog.tick(t0 + Duration::from_secs(7));
        w.act(stall).await;
        // A second outage signal while still interrupted is not reported again.
        let again = w
            .watchdog
            .report_device_invalidated(t0 + Duration::from_secs(8));
        w.act(again).await;
        // The supervisor restarts the helper and it starts again.
        w.on_supervisor_event(SupervisorEvent::Spawned { pid: 3, attempt: 1 })
            .await;
        w.on_supervisor_event(start_ev()).await;
        let kinds: Vec<AudioTapOutput> = drain(&mut rx)
            .into_iter()
            .filter(|o| !matches!(o, AudioTapOutput::Pcm(_)))
            .collect();
        assert_eq!(kinds.first(), Some(&AudioTapOutput::Started));
        let interrupted = kinds
            .iter()
            .filter(|o| matches!(o, AudioTapOutput::Interrupted { .. }))
            .count();
        assert_eq!(interrupted, 1, "{kinds:?}");
        assert!(matches!(
            &kinds[1],
            AudioTapOutput::Interrupted { reason, recovering: true } if reason == "no_audio_delivered"
        ));
        assert_eq!(kinds.last(), Some(&AudioTapOutput::Recovered), "{kinds:?}");
        assert_eq!(
            kinds
                .iter()
                .filter(|o| matches!(o, AudioTapOutput::Started))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn fatal_error_then_gave_up_reports_permission_denied_once() {
        let (mut w, mut rx) = worker();
        w.on_supervisor_event(SupervisorEvent::Event(TapEvent::Error {
            code: "permission_denied".into(),
            message: None,
            operation: None,
            status: None,
        }))
        .await;
        w.on_supervisor_event(SupervisorEvent::GaveUp {
            reason: "fatal: permission_denied".into(),
        })
        .await;
        // Late bytes after giving up are ignored.
        w.on_supervisor_event(SupervisorEvent::Stdout(bytes::Bytes::from(vec![0u8; 3200])))
            .await;
        let out = drain(&mut rx);
        assert!(
            matches!(
                out.as_slice(),
                [AudioTapOutput::Interrupted { reason, recovering: false }, AudioTapOutput::Fatal(_)] if reason == "permission_denied"
            ),
            "{out:?}"
        );
    }
}
