//! Recording/processing journals, the active pointer and the recovery scan (BACKEND-SPEC 1.1.12, 5.7, 5.8).

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::meeting_json::StreamsSeen;
use crate::Result;
use crate::ids::{CallId, MeetingId};
use crate::index::Index;
use crate::ipc::{App, ProcessingStage};
use crate::paths::AppPaths;

pub const JOURNAL_SCHEMA_VERSION: u32 = 1;
pub use crate::consts::JOURNAL_HEARTBEAT_MS;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordingJournal {
    pub schema_version: u32,
    pub meeting_id: MeetingId,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub app: App,
    pub call_id: Option<CallId>,
    pub state: JournalState,
    /// Rewritten every `JOURNAL_HEARTBEAT_MS`.
    pub last_heartbeat: DateTime<Utc>,
    /// max(offset+duration) flushed so far.
    pub last_segment_offset_ms: u64,
    /// Data bytes written so far (for header repair).
    pub system_wav_bytes: u64,
    pub mic_wav_bytes: u64,
    pub streams: StreamsSeen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalState {
    Recording,
    Grace,
    Finishing,
}

/// `.processing.json`: `{stage, started_at, attempt}`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProcessingJournal {
    pub stage: ProcessingStage,
    pub started_at: DateTime<Utc>,
    pub attempt: u32,
}

/// `state/active.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActivePointer {
    pub meeting_id: MeetingId,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
}

impl RecordingJournal {
    /// Atomic.
    pub fn write(&self, meeting_dir: &Utf8Path) -> Result<()> {
        todo!()
    }

    pub fn read(meeting_dir: &Utf8Path) -> Result<Option<Self>> {
        todo!()
    }

    pub fn remove(meeting_dir: &Utf8Path) -> Result<()> {
        todo!()
    }
}

impl ProcessingJournal {
    pub fn write(&self, meeting_dir: &Utf8Path) -> Result<()> {
        todo!()
    }

    pub fn read(meeting_dir: &Utf8Path) -> Result<Option<Self>> {
        todo!()
    }

    pub fn remove(meeting_dir: &Utf8Path) -> Result<()> {
        todo!()
    }
}

impl ActivePointer {
    pub fn write(&self, paths: &AppPaths) -> Result<()> {
        todo!()
    }

    pub fn read(paths: &AppPaths) -> Result<Option<Self>> {
        todo!()
    }

    pub fn clear(paths: &AppPaths) -> Result<()> {
        todo!()
    }
}

#[derive(Clone, Debug)]
pub enum RecoveryItem {
    /// .recording.json present and (pid dead or pid == ours after restart). Finish it.
    UnfinishedRecording {
        id: MeetingId,
        journal: RecordingJournal,
    },
    /// .processing.json present. Re-run processing from that stage.
    UnfinishedProcessing {
        id: MeetingId,
        stage: ProcessingStage,
        attempt: u32,
    },
    /// Folder exists, index row missing or stale (mtime newer). Reindex.
    Unindexed { id: MeetingId },
    /// Folder exists but meeting.json unreadable. Mark unreadable in index.
    Unreadable { id: MeetingId, reason: String },
    /// Index row exists but folder is gone. Delete row.
    Orphan { id: MeetingId },
}

/// Scans meetings_dir and the index. Pure listing; the Tauri crate acts on it (BACKEND-SPEC 3.4, 5.8).
pub fn scan_for_recovery(
    paths: &AppPaths,
    index: &Index,
    pid_alive: &dyn Fn(u32) -> bool,
) -> Result<Vec<RecoveryItem>> {
    todo!()
}

/// Repairs a WAV whose header says 0 data bytes: patches RIFF/data sizes from file length. Idempotent.
/// Returns the data byte count.
pub fn repair_wav_header(path: &Utf8Path) -> Result<u64> {
    todo!()
}

/// Deletes `.tmp-*` files older than one hour anywhere under `meetings_dir` (recovery table, last row).
pub fn purge_stale_tmp_files(paths: &AppPaths, now: DateTime<Utc>) -> Result<u32> {
    todo!()
}
