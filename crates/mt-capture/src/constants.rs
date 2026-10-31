//! Every numeric constant of BACKEND-SPEC 4.1–4.8 that belongs to this crate (single source of truth).
//! Shared values are re-exported from `mt_core::consts`.

use std::time::Duration;

pub use mt_core::consts::{
    CALL_END_CONFIRM_MS, DETECT_DWELL_CONFIRMED_MS, DETECT_DWELL_MIC_ONLY_MS, IGNORE_COOLDOWN_MS,
    LEVELS_HZ, PROMPT_AUTO_DISMISS_MS, RESUME_WINDOW_MS,
};

// activity monitor (4.1)
pub const ACTIVITY_MIC_RMS: f32 = 0.006;
pub const ACTIVITY_SYSTEM_RMS: f32 = 0.004;
pub const ACTIVITY_MIC_TAIL_MS: u64 = 2_000;
pub const ACTIVITY_SYSTEM_TAIL_MS: u64 = 1_000;

// auto-end (4.4)
pub const SILENCE_WINDOW_MS: u64 = 60_000;
pub const FAST_SILENCE_MS: u64 = 10_000;
pub const OWNERSHIP_CONFIRM_MS: u64 = 5_000;
pub const OWNERSHIP_MIN_ACTIVE_MS: u64 = 30_000;
pub const TICK_GAP_MS: u64 = 5_000;

// tap watchdog (4.5)
pub const AUDIBLE_RMS: f32 = 0.0015;
pub const TAP_STALL_MS: u64 = 6_000;
pub const TAP_GONE_QUIET_MS: u64 = 180_000;
pub const TAP_MAX_RESTARTS: u32 = 3;
pub const TAP_RESTART_WINDOW_MS: u64 = 600_000;
pub const TAP_BACKOFF_MS: [u64; 3] = [0, 1_000, 3_000];
pub const TAP_BACKOFF: [Duration; 3] = [
    Duration::from_millis(0),
    Duration::from_millis(1_000),
    Duration::from_millis(3_000),
];
pub const TAP_READY_TIMEOUT_MS: u64 = 15_000;
pub const TAP_STOP_GRACE_MS: u64 = 5_000;
pub const TAP_SAMPLE_RATE: u32 = 16_000;
pub const TAP_CHUNK_MS: u32 = 100;

// screen frames (1.2.5)
pub const FRAMES_MAX_RESTARTS: u32 = 3;
pub const FRAMES_RESTART_WINDOW_MS: u64 = 30_000;
pub const FRAMES_BACKOFF: [Duration; 3] = [
    Duration::from_millis(0),
    Duration::from_millis(2_000),
    Duration::from_millis(5_000),
];
pub const FRAMES_READY_TIMEOUT_MS: u64 = 20_000;
pub const FRAMES_STOP_GRACE_MS: u64 = 3_000;
pub const FRAMES_HEARTBEAT_MS: u32 = 300_000;
pub const FRAMES_MAX_LONG_EDGE: u32 = 1920;

// observer (1.2.6) and mic listener (1.2.4)
pub const OBSERVER_MAX_RESTARTS: u32 = 5;
pub const OBSERVER_RESTART_WINDOW_MS: u64 = 300_000;
pub const OBSERVER_READY_TIMEOUT_MS: u64 = 10_000;
pub const OBSERVER_STOP_GRACE_MS: u64 = 2_000;
pub const MIC_LISTENER_MAX_RESTARTS: u32 = 5;
pub const MIC_LISTENER_RESTART_WINDOW_MS: u64 = 300_000;
pub const MIC_LISTENER_READY_TIMEOUT_MS: u64 = 10_000;
pub const MIC_LISTENER_STOP_GRACE_MS: u64 = 2_000;
pub const LONG_LIVED_BACKOFF: [Duration; 5] = [
    Duration::from_millis(1_000),
    Duration::from_millis(2_000),
    Duration::from_millis(5_000),
    Duration::from_millis(10_000),
    Duration::from_millis(30_000),
];

// supervisor (1.2.1)
pub const SUPERVISOR_CHANNEL_CAPACITY: usize = 1024;
pub const STDERR_MAX_LINE_BYTES: usize = 64 * 1024;
pub const STDOUT_READ_BUF_BYTES: usize = 64 * 1024;

// permissions probe (1.2.13)
pub const PROBE_TIMEOUT_MS: u64 = 60_000;

// mic source (1.2.9)
pub const MIC_CHUNK_SAMPLES: usize = 1_600;
pub const MIC_DEVICE_POLL_MS: u64 = 2_000;

// levels (1.2.10)
pub const LEVELS_BARS: usize = 24;
