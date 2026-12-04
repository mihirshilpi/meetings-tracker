//! Every numeric constant of BACKEND-SPEC 4.1–4.8 that belongs to this crate (single source of truth).
//! Shared values are re-exported from `mt_core::consts`.

use std::time::Duration;

pub use mt_core::consts::{
    CALL_END_CONFIRM_MS, DETECT_DWELL_CONFIRMED_MS, DETECT_DWELL_MIC_ONLY_MS, IGNORE_COOLDOWN_MS,
    LEVELS_HZ, PROMPT_AUTO_DISMISS_MS, RESUME_WINDOW_MS,
};

// activity monitor (4.1)
/// Mic RMS (0..1) at or above which a chunk counts as speech (OpenWhispr).
pub const ACTIVITY_MIC_RMS: f32 = 0.006;
/// System-audio RMS at or above which a chunk counts as remote audio (OpenWhispr).
pub const ACTIVITY_SYSTEM_RMS: f32 = 0.004;
/// Mic stays active this long after the last loud chunk.
pub const ACTIVITY_MIC_TAIL_MS: u64 = 2_000;
/// System audio stays active this long after the last loud chunk.
pub const ACTIVITY_SYSTEM_TAIL_MS: u64 = 1_000;

// auto-end (4.4)
/// Auto-end: silence on both sources for this long ends the call (fallback mode).
pub const SILENCE_WINDOW_MS: u64 = 60_000;
/// Auto-end: after the external mic was released, silence confirms this quickly.
pub const FAST_SILENCE_MS: u64 = 10_000;
/// Auto-end: the external mic must stay released this long.
pub const OWNERSHIP_CONFIRM_MS: u64 = 5_000;
/// Auto-end: the external mic must have been held this long for ownership mode.
pub const OWNERSHIP_MIN_ACTIVE_MS: u64 = 30_000;
/// A tick gap larger than this (sleep) resets the auto-end timers.
pub const TICK_GAP_MS: u64 = 5_000;

// tap watchdog (4.5)
/// Watchdog: RMS above which system audio counts as audible.
pub const AUDIBLE_RMS: f32 = 0.0015;
/// Watchdog: no PCM bytes for this long → restart the tap.
pub const TAP_STALL_MS: u64 = 6_000;
/// Watchdog: audible audio then digital silence this long → one restart.
pub const TAP_GONE_QUIET_MS: u64 = 180_000;
/// Tap restarts allowed within [`TAP_RESTART_WINDOW_MS`].
pub const TAP_MAX_RESTARTS: u32 = 3;
// Revision R2: 1.2.2 says "max 3 restarts per session"; 4.1/4.5 give a 10 min sliding window. The window is used.
/// Sliding window of the tap restart budget.
pub const TAP_RESTART_WINDOW_MS: u64 = 600_000;
/// Tap restart backoff in ms, per attempt.
pub const TAP_BACKOFF_MS: [u64; 3] = [0, 1_000, 3_000];
/// Tap restart backoff, per attempt (last value repeats).
pub const TAP_BACKOFF: [Duration; 3] = [
    Duration::from_millis(0),
    Duration::from_millis(1_000),
    Duration::from_millis(3_000),
];
// Revision R2: 1.2.2 / 3.x mention a 3 s start ack; 4.1 sets 15 s (first-run TCC prompt blocks the tap). 4.1 wins.
/// The tap must report `start` within this long.
pub const TAP_READY_TIMEOUT_MS: u64 = 15_000;
/// SIGTERM grace before SIGKILL when stopping the tap.
pub const TAP_STOP_GRACE_MS: u64 = 5_000;
/// PCM sample rate of every capture source.
pub const TAP_SAMPLE_RATE: u32 = 16_000;
/// Tap chunk length.
pub const TAP_CHUNK_MS: u32 = 100;
/// Tap client output channel (≈ 25 s of 100 ms chunks).
pub const TAP_OUTPUT_CHANNEL_CAPACITY: usize = 256;

// screen frames (1.2.5)
/// Keyframes helper restarts allowed within [`FRAMES_RESTART_WINDOW_MS`].
pub const FRAMES_MAX_RESTARTS: u32 = 3;
/// Sliding window of the keyframes restart budget.
pub const FRAMES_RESTART_WINDOW_MS: u64 = 30_000;
/// Keyframes restart backoff, per attempt.
pub const FRAMES_BACKOFF: [Duration; 3] = [
    Duration::from_millis(0),
    Duration::from_millis(2_000),
    Duration::from_millis(5_000),
];
/// The keyframes helper must report `ready` within this long.
pub const FRAMES_READY_TIMEOUT_MS: u64 = 20_000;
/// Grace after closing stdin (and again after SIGTERM).
pub const FRAMES_STOP_GRACE_MS: u64 = 3_000;
/// `--heartbeat-ms` of the keyframes helper (6.2).
pub const FRAMES_HEARTBEAT_MS: u32 = 300_000;
/// `--max-long-edge` of the keyframes helper.
pub const FRAMES_MAX_LONG_EDGE: u32 = 1920;

// observer (1.2.6) and mic listener (1.2.4)
/// Observer restarts allowed within [`OBSERVER_RESTART_WINDOW_MS`].
pub const OBSERVER_MAX_RESTARTS: u32 = 5;
/// Sliding window of the observer restart budget.
pub const OBSERVER_RESTART_WINDOW_MS: u64 = 300_000;
/// The observer must say `hello` within this long.
pub const OBSERVER_READY_TIMEOUT_MS: u64 = 10_000;
/// Observer stop grace.
pub const OBSERVER_STOP_GRACE_MS: u64 = 2_000;
/// Mic-listener restarts allowed within [`MIC_LISTENER_RESTART_WINDOW_MS`].
pub const MIC_LISTENER_MAX_RESTARTS: u32 = 5;
/// Sliding window of the mic-listener restart budget.
pub const MIC_LISTENER_RESTART_WINDOW_MS: u64 = 300_000;
/// The mic listener must print `CAPABILITY` within this long.
pub const MIC_LISTENER_READY_TIMEOUT_MS: u64 = 10_000;
/// Mic-listener stop grace.
pub const MIC_LISTENER_STOP_GRACE_MS: u64 = 2_000;
/// Backoff of the app-lifetime helpers (observer, mic listener).
pub const LONG_LIVED_BACKOFF: [Duration; 5] = [
    Duration::from_millis(1_000),
    Duration::from_millis(2_000),
    Duration::from_millis(5_000),
    Duration::from_millis(10_000),
    Duration::from_millis(30_000),
];

/// Capacity of the app-lifetime broadcasts (mic listener, observer).
pub const SHARED_BROADCAST_CAPACITY: usize = 256;

// supervisor (1.2.1)
/// Supervisor event channel capacity.
pub const SUPERVISOR_CHANNEL_CAPACITY: usize = 1024;
/// Longer stderr lines are truncated.
pub const STDERR_MAX_LINE_BYTES: usize = 64 * 1024;
/// Read buffer of `StdoutMode::Bytes`.
pub const STDOUT_READ_BUF_BYTES: usize = 64 * 1024;
/// Stdout `Lines` mode tolerates long NDJSON lines (a big roster); longer lines are truncated.
pub const STDOUT_MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Capacity of the per-child pipe-reader channel.
pub const SUPERVISOR_IO_CHANNEL_CAPACITY: usize = 256;
/// After a child exits, buffered output is still delivered for at most this long (grandchildren may hold the pipe).
pub const SUPERVISOR_DRAIN_MS: u64 = 500;

// permissions probe (1.2.13)
/// Permission probe: wait this long for `start` or `permission_denied`.
pub const PROBE_TIMEOUT_MS: u64 = 60_000;

// mic source (1.2.9)
/// Samples per mic chunk (100 ms at 16 kHz).
pub const MIC_CHUNK_SAMPLES: usize = 1_600;
/// Default-input-device poll period of `CpalMic`.
pub const MIC_DEVICE_POLL_MS: u64 = 2_000;

// levels (1.2.10)
/// Bars in the levels ring.
pub const LEVELS_BARS: usize = 24;

// capture session (1.2.11)
/// `CaptureSession` event channel (≈ 50 s of both PCM sources plus control events).
pub const CAPTURE_EVENT_CHANNEL_CAPACITY: usize = 1_024;
/// Mic chunk channel between the mic source and the session (6.4 s of 100 ms chunks).
pub const MIC_CHANNEL_CAPACITY: usize = 64;

// echo stage (docs/ECHO-CANCELLATION.md)
/// Echo stage input channel (≈ 12 s of both PCM sources).
pub const ECHO_STAGE_CHANNEL_CAPACITY: usize = 256;
/// The echo stage wakes this often to release chunks whose reference never arrived.
pub const ECHO_STAGE_TICK_MS: u64 = 100;
/// The echo stage re-reads the output device this often (speakers or headphones).
pub const ECHO_ROUTE_POLL_MS: u64 = 2_000;
