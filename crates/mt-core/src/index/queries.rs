//! Query layer of the index (BACKEND-SPEC 1.1.13, search semantics 1.1.14).

use camino::Utf8Path;
use chrono::{DateTime, Utc};

use super::Index;
use crate::Result;
use crate::ids::MeetingId;
use crate::ipc::{self, ProcessingStage, SidebarScope};
use crate::store::frames::FrameIndex;
use crate::store::meeting_json::MeetingJson;
use crate::store::speakers::SpeakerTable;
use crate::store::transcript::TranscriptLine;

pub const DEFAULT_SEARCH_LIMIT: u32 = 50;
pub const RECENT_SPEAKER_MEETINGS: u32 = 30;

impl Index {
    pub fn upsert_meeting(
        &mut self,
        m: &MeetingJson,
        folder: &Utf8Path,
        unreadable: bool,
    ) -> Result<()> {
        todo!()
    }

    /// One transaction; triggers keep FTS in sync.
    pub fn replace_segments(
        &mut self,
        id: &MeetingId,
        lines: &[TranscriptLine],
        speakers: &SpeakerTable,
    ) -> Result<()> {
        todo!()
    }

    /// Live path.
    pub fn append_segment(
        &mut self,
        id: &MeetingId,
        line: &TranscriptLine,
        speaker_name: &str,
    ) -> Result<()> {
        todo!()
    }

    pub fn replace_frames(&mut self, id: &MeetingId, frames: &FrameIndex) -> Result<()> {
        todo!()
    }

    pub fn delete_meeting(&mut self, id: &MeetingId) -> Result<()> {
        todo!()
    }

    /// Newest first; today/week computed in local time from `tz_offset_minutes`.
    pub fn list_meetings(
        &self,
        scope: SidebarScope,
        now: DateTime<Utc>,
        tz_offset_minutes: i32,
    ) -> Result<Vec<ipc::MeetingSummary>> {
        todo!()
    }

    /// `(count, bytes)`; bytes from `meetings.folder_bytes` (updated at finish/reindex).
    pub fn count_and_bytes(&self) -> Result<(u64, u64)> {
        todo!()
    }

    pub fn get_summary(&self, id: &MeetingId) -> Result<ipc::MeetingSummary> {
        todo!()
    }

    /// FTS5 search per BACKEND-SPEC 1.1.14.
    pub fn search(
        &self,
        query: &str,
        scope: SidebarScope,
        limit: u32,
        now: DateTime<Utc>,
        tz_offset_minutes: i32,
    ) -> Result<ipc::SearchResult> {
        todo!()
    }

    /// `(name, meetings)` over the last `limit_meetings` meetings, for `Suggestion{origin: recent}`.
    pub fn recent_speaker_names(&self, limit_meetings: u32) -> Result<Vec<(String, u32)>> {
        todo!()
    }

    pub fn mark_processing(
        &mut self,
        id: &MeetingId,
        stage: Option<ProcessingStage>,
    ) -> Result<()> {
        todo!()
    }

    pub fn set_folder_bytes(&mut self, id: &MeetingId, bytes: u64) -> Result<()> {
        todo!()
    }

    /// `(id, indexed_mtime)` for every row.
    pub fn all_ids(&self) -> Result<Vec<(MeetingId, i64)>> {
        todo!()
    }
}

/// Sanitises a user query into an FTS5 MATCH expression: whitespace-split tokens, each `"quoted"*` (inner quotes
/// doubled), implicit AND.
pub fn fts_match_expression(query: &str) -> String {
    todo!()
}
