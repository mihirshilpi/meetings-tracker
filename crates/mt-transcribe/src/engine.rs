//! The `Engine` trait every transcription backend implements (BACKEND-SPEC 1.3.1). Written up front; frozen surface.

use futures::future::BoxFuture;
use mt_core::ipc::Source;
use mt_core::store::transcript::TranscriptLine;
use tokio::sync::mpsc;

use crate::Result;

#[derive(Clone, Debug)]
pub struct EngineCaps {
    pub streaming_partials: bool,
    /// 2
    pub max_concurrent_streams: u8,
    /// "orukeet/online_ws"
    pub name: &'static str,
}

pub struct SourceStream {
    pub source: Source,
    /// Offset of this stream's first sample within the meeting.
    pub source_start_ms: u64,
    /// First segment sequence number (0 on a fresh meeting; continues on resume/reconnect).
    pub next_seq: u32,
}

/// What `Engine::open` resolves to: the push handle and its event receiver (identical to the 1.3.1 tuple).
pub type OpenedStream = (Box<dyn StreamHandle>, mpsc::Receiver<EngineEvent>);

pub trait Engine: Send + Sync + 'static {
    fn caps(&self) -> EngineCaps;
    /// Make sure the backend is up (spawns/respawns the server if needed). Idempotent. Awaits readiness `(<=` 60 s) or errors.
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, Result<()>>;
    /// Open a recognizer stream for one audio source. Events arrive on the returned receiver.
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, Result<OpenedStream>>;
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()>;
}

pub trait StreamHandle: Send + 'static {
    /// 16 kHz mono i16, any length; returns Err(Backpressure) if more than 10 s of audio is queued unsent.
    fn push(&mut self, offset_ms: u64, samples: &[i16]) -> Result<()>;
    /// Send Done and wait for drain (idle-timeout per BACKEND-SPEC 4.6). Resolves with the truncated flag.
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome>;
    fn abort(self: Box<Self>);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FinishOutcome {
    pub truncated: bool,
    pub segments_emitted: u32,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// "" clears.
    Partial {
        source: Source,
        text: String,
    },
    /// `speaker_key` is a placeholder: `me` for mic, `SpeakerKey::unresolved()` ("s?") for system, replaced by the
    /// Tauri crate's `SpeakerResolver` before the line is written. `id` is assigned here from the per-source
    /// counter seeded by `SourceStream::next_seq`.
    Segment(TranscriptLine),
    StreamError {
        source: Source,
        error: String,
        fatal: bool,
    },
    Drained {
        source: Source,
        truncated: bool,
    },
    /// Server restart budget exhausted (BACKEND-SPEC 4.6): Problem `model_missing`, engine-crashed variant.
    Unavailable {
        reason: String,
    },
}
