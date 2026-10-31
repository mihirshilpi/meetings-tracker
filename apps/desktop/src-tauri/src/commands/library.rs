//! Library commands (UI-SPEC 10.2/10.3; mapping in BACKEND-SPEC 1.5.2).

use mt_core::ids::{MeetingId, SegmentId, SpeakerKey};
use mt_core::ipc::*;
use tauri::State;

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn list_meetings(
    state: State<'_, AppState>,
    scope: SidebarScope,
) -> CmdResult<MeetingList> {
    todo!()
}

#[tauri::command]
pub async fn get_meeting(state: State<'_, AppState>, id: MeetingId) -> CmdResult<MeetingDetail> {
    todo!()
}

#[tauri::command]
pub async fn get_transcript(
    state: State<'_, AppState>,
    id: MeetingId,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
) -> CmdResult<Vec<Segment>> {
    todo!()
}

#[tauri::command]
pub async fn get_frames(state: State<'_, AppState>, id: MeetingId) -> CmdResult<Vec<Frame>> {
    todo!()
}

#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    query: String,
    scope: SearchScope,
    limit: Option<u32>,
) -> CmdResult<SearchResult> {
    todo!()
}

#[tauri::command]
pub async fn get_recent_segments(
    state: State<'_, AppState>,
    id: MeetingId,
    limit: u32,
) -> CmdResult<Vec<Segment>> {
    todo!()
}

#[tauri::command]
pub async fn get_suggestions(
    state: State<'_, AppState>,
    meeting_id: MeetingId,
) -> CmdResult<Vec<Suggestion>> {
    todo!()
}

#[tauri::command]
pub async fn set_title(
    state: State<'_, AppState>,
    id: MeetingId,
    title: Option<String>,
) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn rename_speaker(
    state: State<'_, AppState>,
    id: MeetingId,
    speaker_key: SpeakerKey,
    name: String,
    segment_id: Option<SegmentId>,
) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn rerun_diarization(state: State<'_, AppState>, id: MeetingId) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn delete_meeting(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<DeleteResult> {
    todo!()
}

/// Returns the written markdown path, or `None` when the save panel was cancelled.
#[tauri::command]
pub async fn export_markdown(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<Option<String>> {
    todo!()
}

#[tauri::command]
pub async fn copy_transcript(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    for_claude: bool,
) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn copy_text(app: tauri::AppHandle, text: String) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn reveal_in_finder(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<()> {
    todo!()
}

/// Copies the JPEG to `~/Downloads/<title or "Meeting"> — mm-ss.jpg`; returns the path.
#[tauri::command]
pub async fn save_frame(
    state: State<'_, AppState>,
    id: MeetingId,
    index: u32,
) -> CmdResult<String> {
    todo!()
}
