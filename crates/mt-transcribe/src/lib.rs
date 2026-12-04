//! `mt-transcribe`: the `Engine` trait, sherpa-onnx WebSocket engines, segment accumulation, diarization, speaker
//! merge and the model manager (BACKEND-SPEC section 1.3). Depends on `mt-core` and on `mt_capture::supervisor` only.

pub mod accumulator;
pub mod attribution;
pub mod constants;
pub mod diarize;
pub mod engine;
pub mod gate;
pub mod merge;
pub mod models;
pub mod sherpa;

/// Section 4 refers to the constants module as `mt_transcribe::consts`; section 1.3 names the file `constants.rs`.
pub use constants as consts;

pub use engine::{
    Engine, EngineCaps, EngineEvent, FinishOutcome, OpenedStream, SourceStream, StreamHandle,
};
use mt_core::ipc::EngineKind;

/// The one error type of this crate (BACKEND-SPEC 1.3.9).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Core(#[from] mt_core::Error),
    /// Supervisor errors (mt-transcribe depends on mt-capture ONLY for the supervisor module).
    #[error(transparent)]
    Capture(#[from] mt_capture::Error),
    #[error("model files missing: {0}")]
    ModelMissing(String),
    #[error("server not ready: {0}")]
    ServerNotReady(String),
    #[error("websocket: {0}")]
    WebSocket(String),
    #[error("backpressure: {queued_ms} ms queued")]
    Backpressure { queued_ms: u64 },
    #[error("diarization: {0}")]
    Diarize(String),
    #[error("no download url for {0:?}")]
    NoDownloadUrl(EngineKind),
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    #[error("cancelled")]
    Cancelled,
}

/// `Result` with this crate's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;
