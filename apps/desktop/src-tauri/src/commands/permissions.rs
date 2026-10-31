//! Permission commands (UI-SPEC 10.2/10.3).

use mt_core::ipc::*;
use tauri::State;

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn get_permissions(state: State<'_, AppState>) -> CmdResult<Permissions> {
    todo!()
}

/// Microphone only.
#[tauri::command]
pub async fn request_permission(state: State<'_, AppState>, kind: PermissionKind) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn open_privacy_pane(app: tauri::AppHandle, kind: PermissionKind) -> CmdResult<()> {
    todo!()
}

/// `app.restart()` after the controller confirms idle, else `Err{code: "recording"}`.
#[tauri::command]
pub async fn relaunch(app: tauri::AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}
