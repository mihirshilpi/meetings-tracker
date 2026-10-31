//! `mt-core`: shared types, on-disk formats, SQLite index, settings, paths and problems for Meetings Tracker.
//!
//! Depends on nothing else in the workspace (BACKEND-SPEC section 1.0). The public API is the contract in
//! BACKEND-SPEC section 1.1; `ipc` is frozen (Appendix B). Everything else is WP1's to implement.
// Stub phase: every body below is `todo!()` until WP1 lands. Remove this allow with the implementation.
#![allow(dead_code, unused, clippy::ptr_arg)]

pub mod audio;
pub mod consts;
pub mod error;
pub mod export;
pub mod ids;
pub mod index;
// ipc.rs is frozen verbatim from BACKEND-SPEC Appendix B; rustfmt must not reflow it.
#[rustfmt::skip]
pub mod ipc;
pub mod logging;
pub mod paths;
pub mod problem;
pub mod settings;
pub mod store;
pub mod time;
pub mod ui_state;

#[cfg(feature = "test-util")]
pub mod fixture_builder;

pub use error::{Error, Result};
pub use ids::{CallId, MeetingId, SegmentId, SpeakerKey, shortid};
pub use paths::{AppPaths, ModelPaths, SidecarPaths};
