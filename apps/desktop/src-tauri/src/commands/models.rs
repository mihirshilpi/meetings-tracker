//! Model commands (UI-SPEC 10.2/10.3; frontend-gaps `cancel_copy_external_models`).
//!
//! Installs and downloads run as background tasks that report through `models://progress`; the command returns
//! once the job is started. One copy and one download may run at a time.

use std::sync::Arc;

use mt_core::ipc::*;
use mt_transcribe::models::InstallMode;
use parking_lot::Mutex;
use tauri::{AppHandle, State};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::CmdResult;
use crate::events;
use crate::state::AppState;

/// Progress events buffered between the model manager and the emitter.
const PROGRESS_CHANNEL: usize = 32;

#[tauri::command]
pub async fn get_models(state: State<'_, AppState>) -> CmdResult<Models> {
    let active = state.settings.read().effective_engine();
    let models = state.models.clone();
    let mut m = tokio::task::spawn_blocking(move || models.status(active))
        .await
        .map_err(|e| crate::Error::Internal(format!("models status: {e}")))?;
    if state.downloads.lock().is_some() {
        for e in &mut m.engines {
            e.downloading = e.engine == active || e.downloading;
        }
    }
    Ok(m)
}

/// Forwards progress to `models://progress` until the sender side closes.
fn spawn_forwarder(app: AppHandle, mut rx: mpsc::Receiver<ModelsProgressEvent>) {
    tauri::async_runtime::spawn(async move {
        while let Some(ev) = rx.recv().await {
            events::emit_models_progress(&app, &ev);
        }
    });
}

/// Claims `slot` with a fresh token, or `Busy` when a job already holds it.
fn claim(
    slot: &Arc<Mutex<Option<CancellationToken>>>,
    what: &str,
) -> crate::Result<CancellationToken> {
    let mut g = slot.lock();
    if g.is_some() {
        return Err(crate::Error::Busy(format!("{what} already running")));
    }
    let t = CancellationToken::new();
    *g = Some(t.clone());
    Ok(t)
}

fn after_install(app: &AppHandle, state: &AppState) {
    // A newly installed engine is picked up at the next meeting.
    *state.engine.write() = None;
    state.tray.refresh(app);
}

async fn install(app: AppHandle, state: &AppState, mode: InstallMode) -> crate::Result<()> {
    let cancel = claim(&state.copy_cancel, "a model install")?;
    let (tx, rx) = mpsc::channel(PROGRESS_CHANNEL);
    spawn_forwarder(app.clone(), rx);
    let models = state.models.clone();
    let slot = state.copy_cancel.clone();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let r = models.install_external(mode, tx, cancel).await;
        *slot.lock() = None;
        match r {
            Ok(()) => {
                tracing::info!(?mode, "external models installed");
                if let Some(s) = tauri::Manager::try_state::<AppState>(&handle) {
                    after_install(&handle, &s);
                }
            }
            Err(mt_transcribe::Error::Cancelled) => tracing::info!("model install cancelled"),
            Err(e) => tracing::error!(?mode, error = %e, "model install failed"),
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn link_external_models(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    install(app, &state, InstallMode::Symlink).await?;
    Ok(())
}

#[tauri::command]
pub async fn copy_external_models(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    install(app, &state, InstallMode::Copy).await?;
    Ok(())
}

/// Stops a running `copy_external_models`; the model manager removes the partial copy and ends with a
/// `models://progress{done, error: "cancelled"}`.
#[tauri::command]
pub async fn cancel_copy_external_models(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(t) = state.copy_cancel.lock().as_ref() {
        tracing::info!("cancelling the model copy");
        t.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn download_model(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: EngineKind,
) -> CmdResult<()> {
    let cancel = claim(&state.downloads, "a download")?;
    let (tx, rx) = mpsc::channel(PROGRESS_CHANNEL);
    spawn_forwarder(app.clone(), rx);
    let models = state.models.clone();
    let slot = state.downloads.clone();
    let r = models.download(engine, tx, cancel).await;
    *slot.lock() = None;
    match r {
        Ok(()) => {
            after_install(&app, &state);
            Ok(())
        }
        // v1: no public URL. The progress event carries the error the row shows; the invoke itself succeeds.
        Err(
            e @ (mt_transcribe::Error::NoDownloadUrl(_) | mt_transcribe::Error::Unsupported(_)),
        ) => {
            tracing::info!(?engine, error = %e, "download unavailable");
            Ok(())
        }
        Err(mt_transcribe::Error::Cancelled) => Err(crate::Error::Cancelled.into()),
        Err(e) => Err(crate::Error::from(e).into()),
    }
}

/// The frontend also sends `{ engine }`; it is ignored (one download at a time).
#[tauri::command]
pub async fn cancel_download(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(t) = state.downloads.lock().as_ref() {
        t.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn set_active_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: EngineKind,
) -> CmdResult<()> {
    let patch = serde_json::json!({ "engine": engine });
    super::settings::set_settings(app, state, patch).await?;
    Ok(())
}
