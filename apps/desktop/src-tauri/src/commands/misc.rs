//! Window/report/log commands (UI-SPEC 10.3).

use mt_core::ids::MeetingId;
use mt_core::ipc::*;
use tauri::State;

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn show_main_window(
    app: tauri::AppHandle,
    meeting_id: Option<MeetingId>,
) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn report_issue(app: tauri::AppHandle, code: ProblemCode) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn open_logs(app: tauri::AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}
