//! `mt-capture`: sidecar supervisor, audio tap, mic listener, screen frames, meeting observer, Teams detection,
//! auto-end and the per-meeting `CaptureSession` (BACKEND-SPEC section 1.2). Depends only on `mt-core`.
//!
//! `supervisor` is generic and must stay free of audio-specific code: `mt-transcribe` reuses it (1.3 dependency note).
// Stub phase: bodies are `todo!()` until WP2 lands. Remove this allow with the implementation.
#![allow(dead_code, unused)]

pub mod activity;
pub mod audio_tap;
pub mod auto_end;
pub mod constants;
pub mod detector;
pub mod levels;
pub mod mic;
pub mod mic_listener;
pub mod observer;
pub mod permissions;
pub mod screen_frames;
pub mod session;
pub mod supervisor;
pub mod tap_watchdog;

/// Section 4 refers to the constants module as `mt_capture::consts`; section 1.2 names the file `constants.rs`.
pub use constants as consts;

pub use mic::MicError;
pub use supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Core(#[from] mt_core::Error),
    #[error("sidecar {name} not found at {path}")]
    SidecarMissing { name: &'static str, path: String },
    #[error("sidecar {name} failed to become ready: {reason}")]
    NotReady { name: &'static str, reason: String },
    #[error("sidecar {name} gave up: {reason}")]
    GaveUp { name: &'static str, reason: String },
    #[error("sidecar {name} is not running")]
    NotRunning { name: &'static str },
    #[error("permission denied: {0}")]
    PermissionDenied(&'static str),
    #[error("mic: {0:?}")]
    Mic(MicError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
