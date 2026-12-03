//! `app_lib::consts` (BACKEND-SPEC 4.1): constants owned by the Tauri crate plus re-exports of the shared ones.

pub use mt_core::consts::*;

/// `transcript://partial` rate limit per source.
pub const PARTIAL_MAX_HZ: u32 = 10;
/// `ExitRequested` waits at most this long for Finishing.
pub const QUIT_FINISH_TIMEOUT_MS: u64 = 15_000;
/// Onboarding test recording cap (UI-SPEC: 10 s).
pub const TEST_RECORDING_MS: u64 = 10_000;
/// `check_mcp` timeout.
pub const CHECK_MCP_TIMEOUT_MS: u64 = 10_000;
/// `get_storage` du cache.
pub const STORAGE_CACHE_MS: u64 = 30_000;
/// Delay before `ui://open_meeting` when `main` was just created.
pub const OPEN_MEETING_DELAY_MS: u64 = 100;
/// Processing stage attempts before recovery skips the stage.
pub const PROCESSING_MAX_ATTEMPTS: u32 = 3;
/// Unresolved system segments closer than this share one allocated speaker (1.5.4).
// 3 s made a new "Speaker N" for almost every remote utterance (17 in a 12-minute call with one remote voice);
// who is who is only known after clustering, so until then unnamed speech stays one speaker across pauses.
pub const UNRESOLVED_RUN_GAP_MS: u64 = 120_000;
/// Minimum share of a segment an AX active speaker must cover to name it (1.5.4).
pub const SPEAKER_SHARE_MIN: f64 = 0.5;
pub const HUD_WIDTH: f64 = 360.0;
pub const HUD_HEIGHT: f64 = 76.0;
pub const HUD_MARGIN: f64 = 12.0;
pub const REPORT_ISSUE_MAX_BYTES: usize = 6 * 1024;
pub const DEEP_LINK_SCHEME: &str = "meetingstracker";
pub const OWN_BUNDLE_ID: &str = "com.mihirshilpi.meetingstracker";
/// HUD C headline after a disk-full stop (UI-SPEC 2.12 / BACKEND-SPEC 3.6).
pub const HUD_SAVED_DISK_FULL_TITLE: &str = "Saved what fit";
