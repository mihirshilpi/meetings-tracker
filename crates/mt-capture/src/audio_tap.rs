//! Audio tap sidecar client (BACKEND-SPEC 1.2.2).

use std::time::Instant;

use mt_core::paths::{SIDECAR_AUDIO_TAP, SidecarPaths};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::Result;
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
};
use crate::tap_watchdog::TapWatchdog;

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

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TapEvent {
    Start {
        #[serde(rename = "sampleRate")]
        sample_rate: u32,
        channels: u8,
        #[serde(rename = "bitsPerChannel")]
        bits_per_channel: u8,
    },
    Stop,
    Warning {
        /// device_invalidated | listener_unavailable
        code: String,
        reason: Option<String>,
        message: Option<String>,
    },
    Error {
        /// permission_denied | unsupported_os | start_failed | convert_failed | `<coreaudio` op>
        code: String,
        message: Option<String>,
        operation: Option<String>,
        status: Option<i64>,
    },
    #[serde(other)]
    Unknown,
}

impl SidecarProtocol for AudioTapProtocol {
    const NAME: &'static str = SIDECAR_AUDIO_TAP;
    type Event = TapEvent;

    /// ["--sample-rate","16000","--chunk-ms","100"]
    fn argv(&self) -> Vec<std::ffi::OsString> {
        todo!()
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
        todo!()
    }
    /// Start -> Ready; `Error{permission_denied|unsupported_os|start_failed|<op>}` before Ready -> Fatal(code);
    /// Error{convert_failed} -> Neutral.
    fn readiness(&self, ev: &TapEvent) -> Readiness {
        todo!()
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::TAP_READY_TIMEOUT_MS)
    }
    /// { max_restarts: 3, window: whole session, backoff: [0, 1 s, 3 s], restart_on_fatal_ready: false }
    fn restart(&self) -> RestartPolicy {
        todo!()
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: std::time::Duration::from_millis(crate::constants::TAP_STOP_GRACE_MS),
        }
    }
}

/// Owns the supervisor and turns the byte stream into i16 chunks + feeds the watchdog.
pub struct AudioTapClient {
    supervisor: Option<Supervisor<AudioTapProtocol>>,
    watchdog: TapWatchdog,
    generation: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AudioTapOutput {
    /// Exactly what arrived, 1..n chunks.
    Pcm(Vec<i16>),
    Started,
    Interrupted {
        reason: String,
        recovering: bool,
    },
    Recovered,
    Fatal(String),
}

impl AudioTapClient {
    pub fn start(paths: SidecarPaths) -> (Self, mpsc::Receiver<AudioTapOutput>) {
        todo!()
    }

    /// Called by `CaptureSession`'s 1 s ticker; drives `TapWatchdog`.
    pub fn tick(&mut self, now: Instant) {
        todo!()
    }

    pub async fn stop(self) -> Result<()> {
        todo!()
    }
}
