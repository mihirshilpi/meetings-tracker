//! `mt-core`: shared types, on-disk formats, SQLite index, settings, paths and problems for Meetings Tracker.
//!
//! Depends on nothing else in the workspace (BACKEND-SPEC section 1.0). The public API is the contract in
//! BACKEND-SPEC section 1.1; `ipc` is frozen (Appendix B). Everything else is WP1's to implement.

pub mod audio;
pub mod audio_codec;
pub mod autoexport;
pub mod automation;
pub mod calendar;
pub mod consts;
pub mod error;
pub mod export;
pub mod groups;
pub mod health;
pub mod ids;
pub mod index;
// ipc.rs is frozen verbatim from BACKEND-SPEC Appendix B; rustfmt must not reflow it.
#[rustfmt::skip]
pub mod ipc;
pub mod ipc_ext;
pub mod kept_audio;
pub mod logging;
pub mod paths;
pub mod people;
pub mod problem;
pub mod settings;
pub mod store;
pub mod time;
pub mod ui_state;
pub mod vocabulary;

/// Deterministic fixture storage root (feature `test-util`; always compiled for this crate's own tests).
#[cfg(any(test, feature = "test-util"))]
pub mod fixture_builder;

pub use error::{Error, Result};
pub use ids::{CallId, MeetingId, SegmentId, SpeakerKey, shortid};
pub use paths::{AppPaths, ModelPaths, SidecarPaths};
