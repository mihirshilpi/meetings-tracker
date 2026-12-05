//! Settings, UI state, storage and appearance commands (UI-SPEC 10.2/10.3/10.4).

use camino::Utf8PathBuf;
use mt_core::ipc::*;
use tauri::{AppHandle, State};

use super::{CmdResult, blocking};
use crate::events;
use crate::state::AppState;

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> CmdResult<Settings> {
    Ok(state.settings.read().clone())
}

/// The storage-location side effect: re-point the paths, open (or rebuild) the index there, emit
/// `storage://changed`. Refused while a recording or processing is running.
async fn move_storage_root(app: &AppHandle, state: &AppState, root: &str) -> crate::Result<()> {
    let root = Utf8PathBuf::from(root);
    if !root.is_absolute() {
        return Err(crate::Error::Internal(format!(
            "storage location must be absolute: {root}"
        )));
    }
    let next = state.paths.read().clone().with_storage_root(root);
    let next2 = next.clone();
    let index = blocking(move || {
        next2.ensure_dirs()?;
        let mut idx = crate::state::open_index(&next2)?;
        // The folders are the truth: a location chosen with meetings in it lists them at once.
        let stats = idx.rebuild(&next2.meetings_dir)?;
        tracing::info!(?stats, root = %next2.storage_root, "index at the new storage location");
        Ok(idx)
    })
    .await?;
    *state.index.lock() = index;
    *state.paths.write() = next.clone();
    crate::state::allow_asset_scope(app, &next.storage_root);
    state.invalidate_recent();
    if let Ok(s) = state.storage_cache.get(&next, std::time::Instant::now()) {
        events::emit_storage_changed(app, &s);
    }
    Ok(())
}

/// `Partial<Settings>`; returns the full settings after the write and emits `settings://changed`.
// Revision R6: UI-SPEC passes the partial object as the invoke args; WP5/WP6 agree on `{ patch }` here.
#[tauri::command]
pub async fn set_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> CmdResult<Settings> {
    let before = state.settings.read().clone();
    let mut next = before.clone();
    let changed = next.merge_partial(patch).map_err(crate::Error::from)?;
    if changed.is_empty() {
        return Ok(before);
    }
    tracing::info!(?changed, "settings change");

    if changed.contains(&"storage_location") {
        if !state.recording.is_idle() || state.processing.busy() {
            return Err(crate::Error::Recording.into());
        }
        move_storage_root(&app, &state, &next.storage_location).await?;
    }
    if changed.contains(&"record_shortcut") {
        // A shortcut the OS refuses is not saved.
        crate::shortcuts::rebind(&app, &before.record_shortcut, &next.record_shortcut)?;
    }

    let paths = state.paths.read().clone();
    let to_save = next.clone();
    blocking(move || Ok(to_save.save(&paths)?)).await?;
    *state.settings.write() = next.clone();

    if changed.contains(&"launch_at_login") {
        crate::state::sync_autostart(&app, next.launch_at_login);
    }
    if changed.contains(&"engine") {
        // Rebuilt by the controller at the next meeting.
        *state.engine.write() = None;
    }
    if changed.contains(&"audio_retention") {
        // The UI has already asked ("Delete audio older than…?") when the new setting removes anything.
        let audio = state.audio.clone();
        tauri::async_runtime::spawn_blocking(move || audio.sweep());
    }
    // read_speaker_names / snapshots_* / diarize / keep_audio apply to the next meeting (read at start).
    events::emit_settings_changed(&app, &next);
    state.tray.refresh(&app);
    Ok(next)
}

#[tauri::command]
pub async fn get_ui_state(state: State<'_, AppState>) -> CmdResult<UiState> {
    Ok(state.ui_state.read().clone())
}

/// `Partial<UiState>` (same `{ patch }` convention as `set_settings`).
#[tauri::command]
pub async fn set_ui_state(state: State<'_, AppState>, patch: serde_json::Value) -> CmdResult<()> {
    let mut next = state.ui_state.read().clone();
    let merged = next.merge_partial(patch);
    // Valid fields were applied even when one was not: keep them, then report the first error.
    *state.ui_state.write() = next.clone();
    let paths = state.paths.read().clone();
    blocking(move || Ok(next.save(&paths)?)).await?;
    merged.map_err(crate::Error::from)?;
    Ok(())
}

#[tauri::command]
pub async fn get_storage(state: State<'_, AppState>) -> CmdResult<Storage> {
    let paths = state.paths.read().clone();
    let state_cache = &state.storage_cache;
    // The du walk can take a moment on a large library; it runs at most once per 30 s.
    let s = tokio::task::block_in_place(|| state_cache.get(&paths, std::time::Instant::now()))?;
    Ok(s)
}

/// Removes snapshots that repeat the one before them, in every meeting that is not being recorded or processed.
/// With `dry_run` nothing is deleted and the result says what would go. Snapshots without text are read first.
#[tauri::command]
pub async fn clean_snapshots(
    app: AppHandle,
    state: State<'_, AppState>,
    dry_run: bool,
) -> CmdResult<mt_core::ipc::SnapshotCleanup> {
    use crate::recording::snapshots::{PassOptions, library_pass};
    let paths = state.paths.read().clone();
    let opts = PassOptions {
        drop_repeats: true,
        dry_run,
    };
    let (stats, meetings) = library_pass(
        paths.clone(),
        state.index.clone(),
        state.frame_text.clone(),
        opts,
        tokio_util::sync::CancellationToken::new(),
    )
    .await;
    if !dry_run && stats.dropped > 0 {
        state.storage_cache.invalidate();
        if let Ok(s) = state.storage_cache.get(&paths, std::time::Instant::now()) {
            events::emit_storage_changed(&app, &s);
        }
        state.invalidate_recent();
    }
    Ok(mt_core::ipc::SnapshotCleanup {
        meetings,
        frames: stats.dropped,
        bytes: stats.bytes_freed,
        unread: stats.unread,
    })
}

/// Native open panel; returns the new path (None when cancelled). Refuses while recording.
#[tauri::command]
pub async fn choose_storage_location(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    if !state.recording.is_idle() || state.processing.busy() {
        return Err(crate::Error::Recording.into());
    }
    let current = state.paths.read().storage_root.clone();
    let Some(dir) =
        super::library::pick_folder(&app, "Choose Storage Location", Some(&current)).await
    else {
        return Ok(None);
    };
    let patch = serde_json::json!({ "storage_location": dir.as_str() });
    set_settings(app.clone(), state, patch).await?;
    Ok(Some(dir.to_string()))
}

#[tauri::command]
pub async fn get_appearance() -> CmdResult<Appearance> {
    Ok(crate::appearance::current())
}
