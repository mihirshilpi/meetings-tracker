//! Connect-to-Claude commands (UI-SPEC 10.2).

use mt_core::ipc::*;
use tauri::State;

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn get_mcp_config(state: State<'_, AppState>) -> CmdResult<McpConfig> {
    todo!()
}

/// Spawns `meetings-mcp --check` (10 s timeout) and parses its JSON line.
#[tauri::command]
pub async fn check_mcp(state: State<'_, AppState>) -> CmdResult<McpCheck> {
    todo!()
}
