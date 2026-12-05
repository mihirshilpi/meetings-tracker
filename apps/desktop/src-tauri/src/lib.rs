//! Tauri app crate (`app_lib`, BACKEND-SPEC 1.5). Runtime code (anything touching `tauri`) is behind
//! `#[cfg(feature = "desktop")]` so `cargo test -p app --no-default-features` builds the pure logic on Linux (7.5).
//! macOS APIs live in `macos/` (WP7); `platform_stub` stands in for them elsewhere (WP5).

pub mod appearance;
pub mod audio_keep;
pub mod calendar;
pub mod consts;
pub mod deeplink;
pub mod detection;
pub mod events;
pub mod extras;
pub mod groups;
pub mod hooks;
pub mod hud;
pub mod live;
pub mod logging;
pub mod permissions;
pub mod platform_api;
pub mod recording;
pub mod search;
pub mod state;
pub mod storage;
pub mod tray;

#[cfg(feature = "desktop")]
pub mod commands;
#[cfg(all(feature = "desktop", target_os = "macos"))]
pub mod menu;
#[cfg(feature = "desktop")]
pub mod shortcuts;
#[cfg(feature = "desktop")]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(not(target_os = "macos"))]
pub mod platform_stub;

/// The platform layer of BACKEND-SPEC 1.6: `macos` on macOS, `platform_stub` elsewhere. Same module/function names.
#[cfg(target_os = "macos")]
pub use macos as platform;
#[cfg(not(target_os = "macos"))]
pub use platform_stub as platform;

use mt_core::ipc::InvokeError;

/// The one `Error` enum of the app crate; converts to the `{code, message}` invoke error of BACKEND-SPEC 1.5.2.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Core(#[from] mt_core::Error),
    #[error(transparent)]
    Capture(#[from] mt_capture::Error),
    #[error(transparent)]
    Transcribe(#[from] mt_transcribe::Error),
    #[error("screen recording permission is off")]
    ScreenPermission,
    #[error("a recording is in progress")]
    Recording,
    #[error("busy: {0}")]
    Busy(String),
    #[error("cancelled")]
    Cancelled,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("internal: {0}")]
    Internal(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// `screen_permission`, `recording`, `not_found`, `unreadable`, `busy`, `cancelled`, `io`, `internal`.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Core(mt_core::Error::MeetingNotFound(_)) => "not_found",
            Error::Core(mt_core::Error::Unreadable { .. }) => "unreadable",
            Error::Core(mt_core::Error::Io { .. }) | Error::Io(_) => "io",
            Error::ScreenPermission => "screen_permission",
            Error::Recording => "recording",
            Error::Busy(_) => "busy",
            Error::Cancelled => "cancelled",
            _ => "internal",
        }
    }
}

impl From<Error> for InvokeError {
    fn from(e: Error) -> Self {
        InvokeError {
            code: e.code().to_owned(),
            message: e.to_string(),
        }
    }
}

/// Tauri entry point: logging + panic hook, plugins (single-instance FIRST, deep-link, global-shortcut, autostart,
/// opener, dialog, clipboard, nspanel, notification, os), `setup()` (bootstrap order of 1.5.1), `invoke_handler`,
/// Dock reopen → `main`, and an exit path that finishes a live recording first.
// 6.3 config: the asset protocol is on (`protocol-asset` feature, revision R1) with the default storage location in
// the static scope; `state::allow_asset_scope` adds a user-chosen location at runtime. The macOS-only bundle keys
// (`externalBin`, `bundle.macOS.files`,
// resources, entitlements) live in `tauri.macos.conf.json`, so Linux builds do not require the Mac sidecar binaries.
// `nspanel:default` is not granted: the HUD page never calls nspanel commands and the permission does not exist on
// Linux, where capabilities are validated too.
#[cfg(feature = "desktop")]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri::Manager;

    // Logging first, so bootstrap failures are on disk. The guard lives until `run` returns.
    let _log_guard = match mt_core::paths::AppPaths::discover() {
        Ok(p) => match logging::init(&p.logs_dir, tauri::is_dev()) {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("logging unavailable: {e}");
                None
            }
        },
        Err(e) => {
            eprintln!("app paths unavailable: {e}");
            None
        }
    };
    logging::install_panic_hook();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            deeplink::handle_args(app, &args);
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![deeplink::BACKGROUND_FLAG]),
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_os::init());
    #[cfg(target_os = "macos")]
    let builder = builder
        .plugin(tauri_nspanel::init())
        .on_page_load(|webview, payload| {
            // The page's CSS needs the traffic lights' centreline once it has loaded (and after a reload).
            if payload.event() == tauri::webview::PageLoadEvent::Finished
                && let Some(w) =
                    tauri::Manager::get_webview_window(webview.app_handle(), webview.label())
            {
                crate::macos::titlebar::sync(&w);
            }
        })
        .on_window_event(|window, event| {
            // A closed settings/onboarding window may have been the last visible one: back to the menu bar only.
            if matches!(event, tauri::WindowEvent::Destroyed) {
                crate::windows::sync_dock_presence(tauri::Manager::app_handle(window));
            }
        })
        .on_menu_event(|app, ev| crate::menu::on_menu_event(app, ev.id().as_ref()));

    let app = builder
        .setup(|app| {
            let handle = app.handle().clone();
            // Menu bar app until a window shows (windows::sync_dock_presence flips it to a regular app then).
            #[cfg(target_os = "macos")]
            {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                match menu::build(&handle) {
                    Ok(m) => {
                        if let Err(e) = app.set_menu(m) {
                            tracing::warn!(error = %e, "app menu: set_menu failed");
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "app menu: build failed"),
                }
            }
            let state = state::AppState::bootstrap(&handle).map_err(|e| {
                tracing::error!(error = %e, "bootstrap failed");
                Box::new(e) as Box<dyn std::error::Error>
            })?;
            search::spawn_indexer(state.index.clone(), state.paths.read().models_dir.clone());
            app.manage(state);
            state::post_setup(&handle).map_err(|e| {
                tracing::error!(error = %e, "post-setup failed");
                Box::new(e) as Box<dyn std::error::Error>
            })?;
            Ok(())
        })
        .invoke_handler(commands::handler())
        .build(tauri::generate_context!());
    let app = match app {
        Ok(a) => a,
        Err(e) => {
            tracing::error!(error = %e, "Meetings Tracker could not start");
            eprintln!("Meetings Tracker could not start: {e}");
            std::process::exit(1);
        }
    };
    app.run(|handle, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            if let Err(e) = windows::show_main(handle) {
                tracing::warn!(error = %e, "reopen: main unavailable");
            }
        }
        tauri::RunEvent::Exit => live::shutdown(handle),
        tauri::RunEvent::ExitRequested { api, code, .. } => {
            // `app.exit(0)` from `state::quit` passes through here with `quitting` set.
            let quitting = handle
                .try_state::<state::AppState>()
                .is_none_or(|s| s.quitting.load(std::sync::atomic::Ordering::SeqCst));
            if quitting {
                return;
            }
            // The app lives in the menu bar: closing the last window is not an exit.
            if code.is_none() {
                api.prevent_exit();
                return;
            }
            api.prevent_exit();
            let handle = handle.clone();
            tauri::async_runtime::spawn(async move { state::quit(&handle).await });
        }
        _ => {}
    });
}
