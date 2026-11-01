//! Permission commands (UI-SPEC 10.2/10.3).

use mt_core::ipc::*;
use tauri::{AppHandle, State};

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn get_permissions(state: State<'_, AppState>) -> CmdResult<Permissions> {
    Ok(state.permissions.current())
}

/// Microphone shows the system prompt (`AVCaptureDevice requestAccess`); the answer arrives as
/// `permission://changed`. Screen Recording and Accessibility have no in-app prompt that reports back: their
/// request calls register the app in System Settings and the poll picks the change up.
#[tauri::command]
pub async fn request_permission(
    app: AppHandle,
    _state: State<'_, AppState>,
    kind: PermissionKind,
) -> CmdResult<()> {
    tracing::info!(?kind, "permission requested");
    match kind {
        PermissionKind::Microphone => {
            let handle = app.clone();
            crate::platform::tcc::request_microphone(move |granted| {
                tracing::info!(granted, "microphone prompt answered");
                tauri::async_runtime::spawn(async move {
                    crate::state::refresh_permissions(&handle).await;
                });
            });
        }
        PermissionKind::Screen => {
            let granted = crate::platform::tcc::request_screen_recording();
            tracing::debug!(granted, "screen recording request");
            crate::state::refresh_permissions(&app).await;
        }
        PermissionKind::Accessibility => {
            let trusted = crate::platform::tcc::request_accessibility();
            tracing::debug!(trusted, "accessibility request");
            crate::state::refresh_permissions(&app).await;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn open_privacy_pane(app: AppHandle, kind: PermissionKind) -> CmdResult<()> {
    crate::state::open_privacy_pane(&app, kind)?;
    Ok(())
}

/// `app.restart()` after the controller confirms idle, else `Err{code: "recording"}`.
#[tauri::command]
pub async fn relaunch(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    if !state.recording.is_idle() {
        return Err(crate::Error::Recording.into());
    }
    tracing::info!("relaunch requested");
    state
        .quitting
        .store(true, std::sync::atomic::Ordering::SeqCst);
    state.recording.shutdown();
    state.detection.shutdown();
    state.sherpa.stop().await;
    app.restart();
}
