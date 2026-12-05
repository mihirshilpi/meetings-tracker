//! Window helpers: `main` from tauri.conf.json, `settings` / `onboarding` on demand, close→hide, Dock reopen,
//! vibrancy fallback (BACKEND-SPEC 1.5.5).

use std::time::Duration;

use mt_core::ids::MeetingId;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::events::{self, WINDOW_HUD};

pub const MAIN: &str = "main";
pub const SETTINGS: &str = "settings";
pub const ONBOARDING: &str = "onboarding";

/// Settings panes the page understands (frontend-gaps `open_settings{pane}`).
pub const SETTINGS_PANES: [&str; 10] = [
    "general",
    "recording",
    "transcription",
    "vocabulary",
    "export",
    "storage",
    "permissions",
    "connect",
    "live",
    "about",
];

fn tauri_err(e: tauri::Error) -> crate::Error {
    crate::Error::Internal(format!("window: {e}"))
}

/// Regular app (Dock icon, menu bar) while `main`, `settings` or `onboarding` is visible; menu bar only
/// (`Accessory`) otherwise (UI-SPEC: regular Dock icon, keeps running when the window is closed).
#[cfg(target_os = "macos")]
pub fn sync_dock_presence(app: &AppHandle) {
    let visible = [MAIN, SETTINGS, ONBOARDING].iter().any(|label| {
        app.get_webview_window(label)
            .is_some_and(|w| w.is_visible().unwrap_or(false))
    });
    let (policy, name) = if visible {
        (tauri::ActivationPolicy::Regular, "regular")
    } else {
        (tauri::ActivationPolicy::Accessory, "accessory")
    };
    if let Err(e) = app.set_activation_policy(policy) {
        tracing::debug!(error = %e, policy = name, "activation policy");
    }
}

fn focus(w: &WebviewWindow) -> crate::Result<()> {
    // Become a regular app before the window comes up, so it gets the Dock icon, the menu bar and focus.
    #[cfg(target_os = "macos")]
    if let Err(e) = w
        .app_handle()
        .set_activation_policy(tauri::ActivationPolicy::Regular)
    {
        tracing::debug!(error = %e, "activation policy: regular");
    }
    w.show().map_err(tauri_err)?;
    if w.is_minimized().unwrap_or(false) {
        w.unminimize().map_err(tauri_err)?;
    }
    w.set_focus().map_err(tauri_err)?;
    Ok(())
}

/// `main` closes to hidden (the app lives in the menu bar). On macOS it also keeps the web titlebar controls on the
/// traffic lights' centreline.
pub fn install_close_to_hide(w: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    crate::macos::titlebar::install(w);
    let handle = w.clone();
    w.on_window_event(move |ev| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
            api.prevent_close();
            if let Err(e) = handle.hide() {
                tracing::warn!(error = %e, "main: hide on close failed");
            }
            #[cfg(target_os = "macos")]
            sync_dock_presence(handle.app_handle());
        }
    });
}

fn build_main(app: &AppHandle) -> crate::Result<WebviewWindow> {
    let mut b = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title("Meetings Tracker")
        .inner_size(1180.0, 760.0)
        .min_inner_size(900.0, 560.0);
    #[cfg(target_os = "macos")]
    {
        b = b
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
        // No traffic-light inset: macos::titlebar gives the window a tall (toolbar) titlebar and AppKit centres the
        // lights in it itself.
    }
    b = b.visible(false);
    let w = b.build().map_err(tauri_err)?;
    install_close_to_hide(&w);
    Ok(w)
}

/// Shows and focuses `main` (recreated if it was destroyed).
pub fn show_main(app: &AppHandle) -> crate::Result<()> {
    let w = match app.get_webview_window(MAIN) {
        Some(w) => w,
        None => build_main(app)?,
    };
    focus(&w)
}

fn settings_url(pane: Option<&str>) -> String {
    match pane.filter(|p| SETTINGS_PANES.contains(p)) {
        Some(p) => format!("index.html?window=settings&pane={p}"),
        None => "index.html?window=settings".to_owned(),
    }
}

/// Shows `settings` (720×520, fixed), on `pane` when given.
pub fn show_settings(app: &AppHandle, pane: Option<&str>) -> crate::Result<()> {
    if let Some(w) = app.get_webview_window(SETTINGS) {
        if let Some(p) = pane.filter(|p| SETTINGS_PANES.contains(p)) {
            // The page reads `?pane=` on load; an open window is navigated in place.
            let js = format!(
                "window.history.replaceState(null,'','?window=settings&pane={p}');window.dispatchEvent(new PopStateEvent('popstate'));"
            );
            if let Err(e) = w.eval(&js) {
                tracing::debug!(error = %e, "settings: pane switch failed");
            }
        }
        return focus(&w);
    }
    let b = WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App(settings_url(pane).into()))
        .title("Settings")
        .inner_size(720.0, 520.0)
        .resizable(false)
        .maximizable(false);
    #[cfg(target_os = "macos")]
    let b = b
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    let w = b.build().map_err(tauri_err)?;
    focus(&w)
}

/// Shows `onboarding` (560×440, fixed).
pub fn show_onboarding(app: &AppHandle) -> crate::Result<()> {
    if let Some(w) = app.get_webview_window(ONBOARDING) {
        return focus(&w);
    }
    let b = WebviewWindowBuilder::new(
        app,
        ONBOARDING,
        WebviewUrl::App("index.html?window=onboarding".into()),
    )
    .title("Welcome to Meetings Tracker")
    .inner_size(560.0, 440.0)
    .resizable(false)
    .maximizable(false)
    .minimizable(false);
    #[cfg(target_os = "macos")]
    let b = b
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    let w = b.build().map_err(tauri_err)?;
    focus(&w)
}

/// Closes `onboarding` and shows `main` (frontend-gaps `close_onboarding`).
pub fn close_onboarding(app: &AppHandle) -> crate::Result<()> {
    if let Some(w) = app.get_webview_window(ONBOARDING)
        && let Err(e) = w.close()
    {
        tracing::warn!(error = %e, "onboarding: close failed");
    }
    show_main(app)
}

/// Shows `main` and emits `ui://open_meeting` (delayed 100 ms when `main` was hidden or just created, so the page
/// has its listener).
pub fn open_meeting(app: &AppHandle, meeting_id: MeetingId, offset_ms: Option<u64>) {
    let was_visible = app
        .get_webview_window(MAIN)
        .is_some_and(|w| w.is_visible().unwrap_or(false));
    if let Err(e) = show_main(app) {
        tracing::warn!(error = %e, "open_meeting: main unavailable");
        return;
    }
    let payload = mt_core::ipc::UiOpenMeetingEvent {
        meeting_id,
        offset_ms,
    };
    if was_visible {
        events::emit_ui_open_meeting(app, &payload);
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(crate::consts::OPEN_MEETING_DELAY_MS)).await;
        events::emit_ui_open_meeting(&handle, &payload);
    });
}

/// `HudWindow` vibrancy on the HUD panel (runtime fallback for the config `windowEffects`).
pub fn apply_hud_vibrancy(w: &WebviewWindow) -> crate::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use window_vibrancy::{NSVisualEffectMaterial, NSVisualEffectState, apply_vibrancy};
        apply_vibrancy(
            w,
            // Follows light and dark, like a system notification banner (HudWindow is always dark).
            NSVisualEffectMaterial::Popover,
            Some(NSVisualEffectState::Active),
            Some(16.0),
        )
        .map_err(|e| crate::Error::Internal(format!("vibrancy: {e}")))?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = w;
    Ok(())
}

/// Any app window other than the HUD is visible (drives the 2 s / 10 s permission poll).
pub fn any_visible(app: &AppHandle) -> bool {
    app.webview_windows()
        .values()
        .any(|w| w.label() != WINDOW_HUD && w.is_visible().unwrap_or(false))
}

/// `main` is visible and focused (HUD D is skipped then, UI-SPEC 2.12).
pub fn main_frontmost(app: &AppHandle) -> bool {
    app.get_webview_window(MAIN)
        .is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_urls() {
        assert_eq!(settings_url(None), "index.html?window=settings");
        assert_eq!(
            settings_url(Some("storage")),
            "index.html?window=settings&pane=storage"
        );
        assert_eq!(settings_url(Some("bogus")), "index.html?window=settings");
    }
}
