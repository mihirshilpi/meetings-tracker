//! Constants of BACKEND-SPEC 4.1 that more than one crate (or the frontend copy, marked ✔) must agree on.
//! Crate-local constants live in `mt_capture::consts`, `mt_transcribe::consts` and `app_lib::consts`.

use std::time::Duration;

// detection
pub const DETECT_DWELL_CONFIRMED_MS: u64 = 3_000; // ✔
pub const DETECT_DWELL_MIC_ONLY_MS: u64 = 10_000;
pub const PROMPT_AUTO_DISMISS_MS: u64 = 20_000; // ✔
pub const IGNORE_COOLDOWN_MS: u64 = 600_000;
pub const CALL_END_CONFIRM_MS: u64 = 5_000;
pub const RESUME_WINDOW_MS: u64 = 60_000;
pub const GRACE_MS: u64 = 60_000;

// recording controller
pub const JOURNAL_HEARTBEAT_MS: u64 = 5_000;
pub const LEVELS_HZ: u32 = 20; // ✔
pub const DISK_LOW_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const DISK_RESUME_BYTES: u64 = 2_684_354_560; // 2.5 GiB
pub const DISK_FULL_BYTES: u64 = 200 * 1024 * 1024;
pub const DISK_CHECK_MS: u64 = 5_000;
pub const SLEEP_GAP_DETECT_MS: u64 = 10_000;
pub const RECENT_SEGMENTS_RING: usize = 50;

// transcription / diarization
pub const SHERPA_READY_TIMEOUT_MS: u64 = 60_000;
/// Loopback ports for our sherpa servers. Deliberately not OpenWhispr's 6006..=6029: its servers run on the same
/// Mac and bind 0.0.0.0, which a 127.0.0.1 bind check alone does not notice on macOS (SO_REUSEADDR).
pub const SHERPA_PORT_RANGE: std::ops::RangeInclusive<u16> = 6146..=6169;
pub const FINISH_IDLE_TIMEOUT_MS: u64 = 10_000;
pub const FINISH_HARD_TIMEOUT_MS: u64 = 30_000;
pub const MAX_SPEAKER_COUNT: u32 = 8; // ✔
pub const SPEAKER_SUGGESTIONS_MAX: usize = 6;

// permissions / HUD / tray (Tauri side, ✔ where the frontend copies them)
pub const PERMISSION_POLL_ACTIVE_MS: u64 = 2_000; // ✔
pub const PERMISSION_POLL_IDLE_MS: u64 = 10_000;
pub const HUD_A_MS: Option<u64> = Some(20_000); // ✔ Detected
pub const HUD_B_MS: Option<u64> = Some(4_000); // ✔ Started
pub const HUD_C_MS: Option<u64> = Some(8_000); // ✔ Saved
pub const HUD_D_MS: Option<u64> = None; // ✔ Problem during recording
pub const HUD_E_MS: Option<u64> = Some(20_000); // ✔ New call while recording
pub const HUD_A_PRIME_MS: Option<u64> = None; // ✔ Blocked
pub const HUD_D_CLEARED_MS: u64 = 3_000;
pub const TRAY_TIMER_MS: u64 = 1_000; // ✔

// frames
pub const THUMB_W: u32 = 192;
pub const THUMB_H: u32 = 120;

pub const fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}
