//! Segment accumulator: latest-wins per server segment, partials, finals, truncation (BACKEND-SPEC 1.3.5).

use std::collections::BTreeMap;

use mt_core::ipc::Source;
use mt_core::store::transcript::TranscriptLine;

use crate::sherpa::protocol::SherpaResult;

pub struct SegmentAccumulator {
    source: Source,
    source_start_ms: u64,
    /// Audio ms actually SENT (gate drops).
    stream_time_offset_ms: u64,
    /// (sent_stream_ms, meeting_offset_ms), compacted to the last 600 entries.
    sent_map: Vec<(u64, u64)>,
    segments: BTreeMap<u32, SherpaResult>,
    finalized_upto: u32,
    next_seq: u32,
    engine_name: String,
    last_partial: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AccOutput {
    Partial(String),
    Final(TranscriptLine),
}

impl SegmentAccumulator {
    pub fn new(source: Source, source_start_ms: u64, first_seq: u32, engine_name: &str) -> Self {
        todo!()
    }

    /// Call for every chunk actually sent to the server so server time maps to meeting time.
    pub fn note_sent(&mut self, offset_ms: u64, n_samples: usize) {
        todo!()
    }

    pub fn push(&mut self, r: SherpaResult) -> Vec<AccOutput> {
        todo!()
    }

    /// Emits the current non-final segment as final with truncated=true, if non-empty.
    pub fn flush_truncated(&mut self) -> Option<TranscriptLine> {
        todo!()
    }

    /// Reconnect: server numbering restarts at 0; ids keep counting (BACKEND-SPEC 1.3.3).
    pub fn rebase(&mut self, source_start_ms: u64) {
        todo!()
    }

    pub fn next_seq(&self) -> u32 {
        self.next_seq
    }

    /// Maps the server's `start_time` (seconds of audio received) to a meeting offset.
    pub fn map_stream_time(&self, start_time_s: f64) -> u64 {
        todo!()
    }
}
