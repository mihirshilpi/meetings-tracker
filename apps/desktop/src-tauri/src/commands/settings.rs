//! Settings, UI state, storage and appearance commands (UI-SPEC 10.2/10.3/10.4).

use mt_core::ipc::*;
use tauri::State;

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> CmdResult<Settings> {
    todo!()
}

/// `Partial<Settings>`; returns the full settings after the write and emits `settings://changed`.
// SPEC-GAP: UI-SPEC passes the partial object as the invoke args; WP5/WP6 agree on `{ patch }` here.
#[tauri::command]
pub async fn set_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> CmdResult<Settings> {
    todo!()
}

#[tauri::command]
pub async fn get_ui_state(state: State<'_, AppState>) -> CmdResult<UiState> {
    todo!()
}

/// `Partial<UiState>` (same `{ patch }` convention as `set_settings`).
#[tauri::command]
pub async fn set_ui_state(state: State<'_, AppState>, patch: serde_json::Value) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn get_storage(state: State<'_, AppState>) -> CmdResult<Storage> {
    todo!()
}

/// Native open panel; returns the new path (None when cancelled). Refuses while recording.
#[tauri::command]
pub async fn choose_storage_location(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    todo!()
}

#[tauri::command]
pub async fn get_appearance() -> CmdResult<Appearance> {
    todo!()
}
