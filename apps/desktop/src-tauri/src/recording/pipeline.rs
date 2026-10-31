//! Per-meeting tasks (BACKEND-SPEC 1.5.3): `CaptureEvent::Pcm` fan-out to engine stream (through `Gate`), WAV
//! writers, `LevelsMeter`, `ActivityMonitor`; `EngineEvent::Segment` → `SpeakerResolver` → `TranscriptWriter` →
//! `index.append_segment` → `transcript://segment`; partials rate-limited to 10 Hz; frames → `process_new_frame` →
//! `FrameIndex::upsert` + save → `frames://kept`; journal heartbeat every 5 s.

use mt_capture::session::CaptureEvent;
use mt_transcribe::engine::EngineEvent;
use tokio::sync::mpsc;

/// Handles of the running per-meeting tasks; dropped/awaited on Finishing.
pub struct Pipeline {
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

/// What the pipeline reports back to the controller.
#[derive(Debug)]
pub enum PipelineEvent {
    DiskFull,
    StreamLost(mt_core::ipc::Source),
    Activity(mt_capture::activity::Activity),
    ExternalMic(mt_capture::mic_listener::ExternalMicState),
}

impl Pipeline {
    pub fn spawn(capture: mpsc::Receiver<CaptureEvent>) -> (Self, mpsc::Receiver<PipelineEvent>) {
        todo!()
    }

    /// Drains engine streams (`finish`) and finalises WAV headers.
    pub async fn finish(self) -> crate::Result<PipelineStats> {
        todo!()
    }
}

#[derive(Clone, Debug, Default)]
pub struct PipelineStats {
    pub segments: u32,
    pub truncated: bool,
    pub system_wav_bytes: u64,
    pub mic_wav_bytes: u64,
}

/// Last-value-wins rate limiter for `transcript://partial` (10 Hz per source).
pub struct PartialLimiter {
    min_interval_ms: u64,
    last_emit_ms: [Option<u64>; 2],
    pending: [Option<String>; 2],
}

impl PartialLimiter {
    pub fn new(max_hz: u32) -> Self {
        Self {
            min_interval_ms: 1000 / max_hz.max(1) as u64,
            last_emit_ms: [None, None],
            pending: [None, None],
        }
    }

    /// Returns the text to emit now, if any.
    pub fn offer(
        &mut self,
        source: mt_core::ipc::Source,
        now_ms: u64,
        text: String,
    ) -> Option<String> {
        todo!()
    }

    /// Flushes a pending value whose interval has elapsed.
    pub fn poll(&mut self, source: mt_core::ipc::Source, now_ms: u64) -> Option<String> {
        todo!()
    }
}
