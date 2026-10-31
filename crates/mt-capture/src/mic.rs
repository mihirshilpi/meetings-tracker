//! Microphone sources (BACKEND-SPEC 1.2.9). `CpalMic` is the only `cfg(target_os = "macos")` in the libraries.

use camino::Utf8PathBuf;
use tokio::sync::mpsc;

use crate::Result;

pub trait MicSource: Send + 'static {
    /// Starts delivering 16 kHz mono i16 chunks of ~100 ms (1600 samples) to `tx`. Errors on the stream go to `err`.
    fn start(
        self: Box<Self>,
        tx: mpsc::Sender<Vec<i16>>,
        err: mpsc::Sender<MicError>,
    ) -> Result<MicHandle>;
}

pub struct MicHandle {
    stop: Option<Box<dyn FnOnce() + Send>>,
}

impl MicHandle {
    pub fn new(stop: impl FnOnce() + Send + 'static) -> Self {
        Self {
            stop: Some(Box::new(stop)),
        }
    }

    pub fn stop(mut self) {
        if let Some(f) = self.stop.take() {
            f()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicError {
    DeviceGone,
    Invalidated,
    PermissionDenied,
    Other(String),
}

/// Default input device at its default config; downmix; rubato SincFixedIn to 16 kHz; rebuilt on
/// DeviceNotAvailable/StreamInvalidated and on default-input change (polled every 2 s; UNVERIFIED that cpal exposes
/// a change listener).
#[cfg(all(target_os = "macos", feature = "cpal-mic"))]
pub struct CpalMic;

#[cfg(all(target_os = "macos", feature = "cpal-mic"))]
impl MicSource for CpalMic {
    fn start(
        self: Box<Self>,
        tx: mpsc::Sender<Vec<i16>>,
        err: mpsc::Sender<MicError>,
    ) -> Result<MicHandle> {
        todo!()
    }
}

/// All targets; plays a 16 kHz wav in 100 ms chunks (looping) or silence.
pub struct FakeMic {
    pub wav: Option<Utf8PathBuf>,
    pub realtime: bool,
}

impl MicSource for FakeMic {
    fn start(
        self: Box<Self>,
        tx: mpsc::Sender<Vec<i16>>,
        err: mpsc::Sender<MicError>,
    ) -> Result<MicHandle> {
        todo!()
    }
}

/// `CpalMic` on macOS (feature `cpal-mic`), `FakeMic{None}` elsewhere; `MT_FAKE_MIC_WAV` env selects a file.
pub fn default_mic() -> Box<dyn MicSource> {
    todo!()
}

pub const ENV_FAKE_MIC_WAV: &str = "MT_FAKE_MIC_WAV";
