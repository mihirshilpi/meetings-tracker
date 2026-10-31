//! `meeting.json` (BACKEND-SPEC 1.1.8, 5.1; schema_version 1).

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use super::speakers::SpeakerRecord;
use crate::Result;
use crate::ids::{CallId, MeetingId};
use crate::ipc::{App, EngineKind};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct MeetingJson {
    /// 1
    pub schema_version: u32,
    pub id: MeetingId,
    pub title: Option<String>,
    pub title_source: TitleSource,
    pub app: App,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    /// ended_at - started_at, or last segment end while recording.
    pub duration_ms: u64,
    pub call_id: Option<CallId>,
    pub speakers: Vec<SpeakerRecord>,
    /// Derived: display names in speaking-time order, "Me" last; AX roster names seen are appended even if silent.
    pub participants: Vec<String>,
    /// Raw AX roster names seen during the call (deduped), may be empty.
    pub roster: Vec<String>,
    /// Which streams ever delivered data.
    pub streams: StreamsSeen,
    pub frame_count: u32,
    pub recovered: bool,
    /// Any source stream finished with truncated=true (BACKEND-SPEC 1.3.5).
    pub truncated: bool,
    pub engine: EngineKind,
    /// "online_ws" | "offline_ws"
    pub engine_mode: Option<String>,
    pub diarization: DiarizationInfo,
    /// UI-SPEC row 12.
    pub resumed_count: u32,
    /// Free-form provenance lines ("recovered at launch 2026-…", "diarization failed: …").
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TitleSource {
    None,
    AxWindow,
    User,
}

/// Which streams ever delivered data during the meeting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StreamsSeen {
    pub mic: bool,
    pub system: bool,
    pub snapshots: bool,
    pub names: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DiarizationInfo {
    pub status: DiarizationStatus,
    pub clusters: u32,
    pub ran_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiarizationStatus {
    #[default]
    None,
    Done,
    Failed,
    Skipped,
}

impl MeetingJson {
    /// A fresh record at recording start (`ended_at = None`, speakers = ["me"], everything else empty/false).
    pub fn new(
        id: MeetingId,
        app: App,
        started_at: DateTime<Utc>,
        call_id: Option<CallId>,
        engine: EngineKind,
    ) -> Self {
        todo!()
    }

    /// `<meeting_dir>/meeting.json`; unknown extra fields are tolerated.
    pub fn read(meeting_dir: &Utf8Path) -> Result<Self> {
        todo!()
    }

    /// Atomic write of `<meeting_dir>/meeting.json`.
    pub fn write(&self, meeting_dir: &Utf8Path) -> Result<()> {
        todo!()
    }

    /// `ipc::MeetingSummary` view (`unreadable = false`, `processing` supplied by the caller).
    pub fn to_summary(
        &self,
        processing: Option<crate::ipc::ProcessingStage>,
    ) -> crate::ipc::MeetingSummary {
        todo!()
    }
}
