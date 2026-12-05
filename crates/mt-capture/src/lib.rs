//! `mt-capture`: sidecar supervisor, audio tap, mic listener, screen frames, meeting observer, Teams detection,
//! auto-end and the per-meeting `CaptureSession` (BACKEND-SPEC section 1.2). Depends only on `mt-core`.
//!
//! `supervisor` is generic and must stay free of audio-specific code: `mt-transcribe` reuses it (1.3 dependency note).
#![warn(missing_docs)]

pub mod activity;
pub mod adapters;
pub mod audio_tap;
pub mod auto_end;
pub mod constants;
pub mod detector;
pub mod echo;
pub mod frame_ocr;
pub mod levels;
pub mod mic;
pub mod mic_listener;
pub mod observer;
pub mod output_route;
mod pcm;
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

/// Errors of this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// From `mt-core` (paths, store).
    #[error(transparent)]
    Core(#[from] mt_core::Error),
    /// The sidecar binary does not exist.
    #[error("sidecar {name} not found at {path}")]
    SidecarMissing {
        /// Sidecar name.
        name: &'static str,
        /// Where it was looked for.
        path: String,
    },
    /// The sidecar did not become ready in time.
    #[error("sidecar {name} failed to become ready: {reason}")]
    NotReady {
        /// Sidecar name.
        name: &'static str,
        /// Why.
        reason: String,
    },
    /// The restart budget is exhausted or the sidecar reported a fatal error.
    #[error("sidecar {name} gave up: {reason}")]
    GaveUp {
        /// Sidecar name.
        name: &'static str,
        /// Why.
        reason: String,
    },
    /// The sidecar (or its supervisor) is not running.
    #[error("sidecar {name} is not running")]
    NotRunning {
        /// Sidecar name.
        name: &'static str,
    },
    /// A macOS permission is missing.
    #[error("permission denied: {0}")]
    PermissionDenied(&'static str),
    /// Microphone failure.
    #[error("mic: {0:?}")]
    Mic(MicError),
    /// I/O failure.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Result alias of this crate.
pub type Result<T> = std::result::Result<T, Error>;
