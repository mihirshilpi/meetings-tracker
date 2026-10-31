//! Tool parameter and result types + handlers (BACKEND-SPEC 1.4 tool table).

use chrono::{DateTime, Utc};
use mt_core::ids::{MeetingId, SpeakerKey};
use mt_core::ipc::{App, SearchHitKind, Speaker};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::server::MeetingsServer;

pub const LIST_DEFAULT_LIMIT: u32 = 50;
pub const LIST_MAX_LIMIT: u32 = 500;
pub const SEARCH_DEFAULT_LIMIT: u32 = 20;
pub const SEARCH_MAX_LIMIT: u32 = 100;

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct ListMeetingsParams {
    /// Only meetings started at or after this ISO 8601 instant.
    pub from: Option<String>,
    /// Only meetings started before this ISO 8601 instant.
    pub to: Option<String>,
    /// Filters title/participants (FTS prefix match).
    pub query: Option<String>,
    /// Default 50, max 500.
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingFormat {
    Json,
    #[default]
    Markdown,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMeetingParams {
    /// Meeting id (folder name).
    pub id: String,
    pub from_ms: Option<u64>,
    pub to_ms: Option<u64>,
    /// "json" | "markdown" (default markdown).
    pub format: Option<MeetingFormat>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SearchTranscriptsParams {
    pub query: String,
    /// Default 20, max 100.
    pub limit: Option<u32>,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetFramesParams {
    pub id: String,
    pub from_ms: Option<u64>,
    pub to_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetFrameParams {
    pub id: String,
    /// Index into `get_frames`.
    pub frame: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpMeetingSummary {
    pub id: MeetingId,
    pub title: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: u64,
    pub participants: Vec<String>,
    pub frame_count: u32,
    pub app: App,
    pub recovered: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpSegment {
    pub id: String,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub speaker_key: SpeakerKey,
    pub speaker: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpMeeting {
    pub summary: McpMeetingSummary,
    pub speakers: Vec<Speaker>,
    pub segments: Vec<McpSegment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpSearchHit {
    pub meeting_id: MeetingId,
    pub title: Option<String>,
    pub started_at: DateTime<Utc>,
    pub offset_ms: u64,
    pub speaker: String,
    /// Plain text with **bold** markers.
    pub snippet: String,
    pub kind: SearchHitKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpFrame {
    pub index: u32,
    pub offset_ms: u64,
    pub mm_ss: String,
    pub window_title: Option<String>,
    pub width: u32,
    pub height: u32,
    pub file: String,
}

impl MeetingsServer {
    pub async fn list_meetings(
        &self,
        p: ListMeetingsParams,
    ) -> Result<Vec<McpMeetingSummary>, rmcp::ErrorData> {
        todo!()
    }

    pub async fn get_meeting(
        &self,
        p: GetMeetingParams,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        todo!()
    }

    pub async fn search_transcripts(
        &self,
        p: SearchTranscriptsParams,
    ) -> Result<Vec<McpSearchHit>, rmcp::ErrorData> {
        todo!()
    }

    pub async fn get_frames(&self, p: GetFramesParams) -> Result<Vec<McpFrame>, rmcp::ErrorData> {
        todo!()
    }

    /// `[text "frame <n> of <id> at mm:ss — <window_title>", image/jpeg base64]`.
    pub async fn get_frame(&self, p: GetFrameParams) -> Result<CallToolResult, rmcp::ErrorData> {
        todo!()
    }
}
