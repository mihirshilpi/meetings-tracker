//! Recording commands (UI-SPEC 10.2/10.3; BACKEND-SPEC 1.5.2, 4.3).

use mt_core::ids::CallId;
use mt_core::ipc::*;
use tauri::State;

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn get_recording_state(state: State<'_, AppState>) -> CmdResult<RecordingState> {
    todo!()
}

/// Rejected with `{code: "screen_permission"}` when Screen Recording is off.
#[tauri::command]
pub async fn start_recording(state: State<'_, AppState>, call_id: Option<CallId>) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn stop_recording(state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn keep_recording(state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn ignore_call(state: State<'_, AppState>, call_id: CallId) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn switch_recording(state: State<'_, AppState>, call_id: CallId) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn subscribe_levels(state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn unsubscribe_levels(state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn start_test_recording(state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn hud_action(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    variant: HudVariant,
    action: HudAction,
) -> CmdResult<()> {
    todo!()
}
