//! Model commands (UI-SPEC 10.2/10.3).

use mt_core::ipc::*;
use tauri::State;

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn get_models(state: State<'_, AppState>) -> CmdResult<Models> {
    todo!()
}

#[tauri::command]
pub async fn link_external_models(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn copy_external_models(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn download_model(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    engine: EngineKind,
) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn cancel_download(state: State<'_, AppState>) -> CmdResult<()> {
    todo!()
}

#[tauri::command]
pub async fn set_active_engine(state: State<'_, AppState>, engine: EngineKind) -> CmdResult<()> {
    todo!()
}
