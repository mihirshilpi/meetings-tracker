//! `transcript.jsonl` (BACKEND-SPEC 1.1.9, 5.2).

use camino::Utf8Path;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::atomic::AppendLog;
use crate::Result;
use crate::ids::{SegmentId, SpeakerKey};
use crate::ipc::{self, Source, SpeakerSource};

/// One line of transcript.jsonl. Superset of `ipc::Segment`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptLine {
    pub id: SegmentId,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub source: Source,
    pub speaker_key: SpeakerKey,
    /// Display name at write time (denormalised for humans/jq); may be stale, UI uses speaker_key.
    pub speaker: Option<String>,
    pub speaker_source: SpeakerSource,
    pub text: String,
    /// From tokens+timestamps; may be empty.
    pub words: Vec<Word>,
    /// "orukeet/online_ws"
    pub engine: String,
    /// This segment was emitted by the idle-timeout path.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Word {
    pub t: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl TranscriptLine {
    pub fn to_ipc(&self) -> ipc::Segment {
        ipc::Segment::new(
            self.id.clone(),
            self.offset_ms,
            self.duration_ms,
            self.source,
            self.speaker_key.clone(),
            self.text.clone(),
        )
    }

    pub fn end_ms(&self) -> u64 {
        self.offset_ms + self.duration_ms
    }
}

/// Append-only writer; one `serde_json::to_string` line + fsync per segment.
pub struct TranscriptWriter {
    log: AppendLog,
    count: u64,
}

impl TranscriptWriter {
    /// Appends to an existing file (resume/recovery).
    pub fn open(meeting_dir: &Utf8Path) -> Result<Self> {
        todo!()
    }

    pub fn append(&mut self, line: &TranscriptLine) -> Result<()> {
        todo!()
    }

    pub fn count(&self) -> u64 {
        self.count
    }
}

/// `(lines, torn_tail)`.
pub fn read_transcript(meeting_dir: &Utf8Path) -> Result<(Vec<TranscriptLine>, bool)> {
    todo!()
}

/// Atomic rewrite used by diarization/rename. Sorted by (offset_ms, source).
pub fn rewrite_transcript(meeting_dir: &Utf8Path, lines: &[TranscriptLine]) -> Result<()> {
    todo!()
}

/// Lines overlapping `[from_ms, to_ms)`; `None` bounds are open.
pub fn filter_range(
    lines: &[TranscriptLine],
    from_ms: Option<u64>,
    to_ms: Option<u64>,
) -> Vec<&TranscriptLine> {
    todo!()
}
