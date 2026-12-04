//! Global shortcut registration/rebinding (BACKEND-SPEC 1.5.5): `record_shortcut` and `Control+Alt+Super+M`.
//!
//! The record shortcut acts on the current state: idle → start a manual recording, a call detected → record it,
//! recording → stop, stop grace → keep recording. The search shortcut shows `main` and emits `ui://focus_search`.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

use crate::state::AppState;

pub const FOCUS_SEARCH_SHORTCUT: &str = "Control+Alt+Super+M";

fn plugin_err(e: tauri_plugin_global_shortcut::Error) -> crate::Error {
    crate::Error::Internal(format!("global shortcut: {e}"))
}

fn on_record(app: &AppHandle, _s: &Shortcut, ev: ShortcutEvent) {
    if ev.state() != ShortcutState::Pressed {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        if let Err(e) = state.record_shortcut(&app).await {
            tracing::warn!(error = %e, "record shortcut failed");
        }
    });
}

fn on_mark(app: &AppHandle, _s: &Shortcut, ev: ShortcutEvent) {
    if ev.state() != ShortcutState::Pressed {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        match crate::commands::extras::mark_now(&app, &state).await {
            Ok(Some(_)) => {}
            Ok(None) => tracing::debug!("mark shortcut: nothing is being recorded"),
            Err(e) => tracing::warn!(error = %e, "mark shortcut failed"),
        }
    });
}

/// Registers the mark shortcut. Failure (taken by another app) is logged and returned.
pub fn register_mark(app: &AppHandle, shortcut: &str) -> crate::Result<()> {
    app.global_shortcut()
        .on_shortcut(shortcut, on_mark)
        .map_err(|e| {
            tracing::warn!(shortcut, error = %e, "mark shortcut not registered");
            plugin_err(e)
        })
}

/// Moves the mark shortcut from `old` to `new`; on failure the old binding is restored.
pub fn rebind_mark(app: &AppHandle, old: &str, new: &str) -> crate::Result<()> {
    if old == new {
        return Ok(());
    }
    let gs = app.global_shortcut();
    if gs.is_registered(old)
        && let Err(e) = gs.unregister(old)
    {
        tracing::debug!(shortcut = old, error = %e, "unregister failed");
    }
    match gs.on_shortcut(new, on_mark) {
        Ok(()) => {
            tracing::info!(old, new, "mark shortcut rebound");
            Ok(())
        }
        Err(e) => {
            tracing::warn!(shortcut = new, error = %e, "new mark shortcut rejected; restoring the old one");
            if let Err(e2) = gs.on_shortcut(old, on_mark) {
                tracing::warn!(shortcut = old, error = %e2, "old mark shortcut could not be restored");
            }
            Err(plugin_err(e))
        }
    }
}

fn on_focus_search(app: &AppHandle, _s: &Shortcut, ev: ShortcutEvent) {
    if ev.state() != ShortcutState::Pressed {
        return;
    }
    match crate::windows::show_main(app) {
        Ok(()) => crate::events::emit_ui_focus_search(app),
        Err(e) => tracing::warn!(error = %e, "focus-search shortcut: main unavailable"),
    }
}

/// Registers the record shortcut and the search shortcut. A record shortcut that cannot be registered (taken by
/// another app, unparseable) is logged and returned as an error; the search shortcut is registered regardless.
pub fn register(app: &AppHandle, record_shortcut: &str) -> crate::Result<()> {
    let gs = app.global_shortcut();
    if let Err(e) = gs.on_shortcut(FOCUS_SEARCH_SHORTCUT, on_focus_search) {
        tracing::warn!(shortcut = FOCUS_SEARCH_SHORTCUT, error = %e, "search shortcut not registered");
    }
    gs.on_shortcut(record_shortcut, on_record).map_err(|e| {
        tracing::warn!(shortcut = record_shortcut, error = %e, "record shortcut not registered");
        plugin_err(e)
    })?;
    tracing::info!(record_shortcut, "global shortcuts registered");
    Ok(())
}

/// Moves the record shortcut from `old` to `new`; on failure the old binding is restored.
pub fn rebind(app: &AppHandle, old: &str, new: &str) -> crate::Result<()> {
    if old == new {
        return Ok(());
    }
    let gs = app.global_shortcut();
    if gs.is_registered(old)
        && let Err(e) = gs.unregister(old)
    {
        tracing::debug!(shortcut = old, error = %e, "unregister failed");
    }
    match gs.on_shortcut(new, on_record) {
        Ok(()) => {
            tracing::info!(old, new, "record shortcut rebound");
            Ok(())
        }
        Err(e) => {
            tracing::warn!(shortcut = new, error = %e, "new record shortcut rejected; restoring the old one");
            if let Err(e2) = gs.on_shortcut(old, on_record) {
                tracing::warn!(shortcut = old, error = %e2, "old record shortcut could not be restored");
            }
            Err(plugin_err(e))
        }
    }
}
