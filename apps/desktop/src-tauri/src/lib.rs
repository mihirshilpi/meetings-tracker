//! Tauri app crate (`app_lib`, BACKEND-SPEC 1.5). Runtime code (anything touching `tauri`) is behind
//! `#[cfg(feature = "desktop")]` so `cargo test -p app --no-default-features` builds the pure logic on Linux (7.5).
//! macOS APIs live in `macos/` (WP7); `platform_stub` stands in for them elsewhere (WP5).
// Stub phase: bodies are `todo!()` until WP5 lands. Remove this allow with the implementation.
#![allow(dead_code, unused)]

pub mod appearance;
pub mod consts;
pub mod deeplink;
pub mod detection;
pub mod events;
pub mod hud;
pub mod logging;
pub mod permissions;
pub mod platform_api;
pub mod recording;
pub mod state;
pub mod storage;
pub mod tray;

#[cfg(feature = "desktop")]
pub mod commands;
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

/// Tauri entry point: plugins (single-instance FIRST, deep-link, global-shortcut, autostart, opener, dialog,
/// clipboard, nspanel, notification), `setup()` (bootstrap order of 1.5.1), `invoke_handler`.
#[cfg(feature = "desktop")]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(commands::handler())
        .run(tauri::generate_context!())
        .expect("error while running Meetings Tracker");
}
