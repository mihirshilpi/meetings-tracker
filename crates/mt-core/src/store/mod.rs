//! Meeting folder formats and the `MeetingStore` facade (BACKEND-SPEC 1.1.6–1.1.12, 5.1–5.8).

pub mod atomic;
pub mod frames;
pub mod journal;
pub mod layout;
pub mod markdown;
pub mod meeting_json;
pub mod speakers;
pub mod transcript;

use camino::{Utf8Path, Utf8PathBuf};

use crate::Result;
use crate::ids::{MeetingId, SegmentId, SpeakerKey};
use crate::ipc;
use crate::paths::AppPaths;
use frames::FrameIndex;
use meeting_json::MeetingJson;
use speakers::{SpeakerStats, SpeakerTable};
use transcript::TranscriptLine;

/// Facade over one meeting folder: reads everything the UI needs and applies the user edits of UI-SPEC 10.3.
/// Writes go through `atomic`; the SQLite index is updated by the caller (Tauri crate) after each mutation.
// SPEC-GAP: section 1.1 names the facade and 1.5.2 uses `open`, `set_title`, `rename_speaker`; the method list below
// is the minimal set those call sites need.
pub struct MeetingStore {
    paths: AppPaths,
}

/// Everything in a meeting folder, loaded once.
pub struct LoadedMeeting {
    pub id: MeetingId,
    pub dir: Utf8PathBuf,
    pub meeting: MeetingJson,
    pub speakers: SpeakerTable,
    pub lines: Vec<TranscriptLine>,
    /// `transcript.jsonl` ended with a torn line (crash); `lines` holds what parsed.
    pub torn_tail: bool,
    pub frames: FrameIndex,
}

impl MeetingStore {
    pub fn new(paths: AppPaths) -> Self {
        Self { paths }
    }

    pub fn meeting_dir(&self, id: &MeetingId) -> Utf8PathBuf {
        self.paths.meeting_dir(id)
    }

    /// Reads meeting.json, transcript.jsonl and frames.json. Missing folder -> `Error::MeetingNotFound`;
    /// unparseable meeting.json -> `Error::Unreadable`.
    pub fn open(&self, id: &MeetingId) -> Result<LoadedMeeting> {
        todo!()
    }

    /// `MeetingDetail{folder_path, has_audio, speakers}` for `get_meeting`.
    pub fn detail(&self, loaded: &LoadedMeeting) -> ipc::MeetingDetail {
        todo!()
    }

    /// Sets `title` with `title_source = user` and rewrites meeting.json + transcript.md.
    pub fn set_title(&self, id: &MeetingId, title: Option<String>) -> Result<MeetingJson> {
        todo!()
    }

    /// `segment_id = Some`: only that line gets a new/user key; else `SpeakerTable::rename` + rewrite lines.
    /// Re-renders transcript.md. Returns the updated table and the relabels for `meeting://speakers_updated`.
    pub fn rename_speaker(
        &self,
        id: &MeetingId,
        key: &SpeakerKey,
        name: &str,
        segment_id: Option<&SegmentId>,
    ) -> Result<(SpeakerTable, Vec<ipc::Relabel>, Vec<TranscriptLine>)> {
        todo!()
    }

    /// Writes meeting.json (atomic) after a mutation; `participants` are re-derived from `stats` and `roster`.
    pub fn save_meeting_json(
        &self,
        dir: &Utf8Path,
        meeting: &mut MeetingJson,
        speakers: &SpeakerTable,
        stats: &SpeakerStats,
    ) -> Result<()> {
        todo!()
    }

    /// Re-renders `transcript.md` from the folder contents.
    pub fn render_markdown(&self, loaded: &LoadedMeeting) -> Result<()> {
        todo!()
    }

    /// Size of the folder in bytes (for `meetings.folder_bytes` and `get_storage`).
    pub fn folder_bytes(&self, id: &MeetingId) -> Result<u64> {
        todo!()
    }
}
