//! BACKEND-SPEC 4.1 constants owned by this crate. Shared values are re-exported from `mt_core::consts`.

pub use mt_core::consts::{
    FINISH_HARD_TIMEOUT_MS, FINISH_IDLE_TIMEOUT_MS, MAX_SPEAKER_COUNT, SHERPA_PORT_RANGE,
    SHERPA_READY_TIMEOUT_MS, SPEAKER_SUGGESTIONS_MAX,
};

pub const SHERPA_MAX_RESTARTS: u32 = 2;
pub const SHERPA_RESTART_WINDOW_MS: u64 = 600_000;
pub const SHERPA_STOP_GRACE_MS: u64 = 5_000;
pub const SHERPA_PORT_ATTEMPTS: u32 = 4;
pub const WS_CONNECT_TIMEOUT_MS: u64 = 5_000;
pub const STREAM_BACKPRESSURE_MS: u64 = 10_000;
pub const MAX_CONCURRENT_STREAMS: u8 = 2;

pub const GATE_RMS: f32 = 0.001;
pub const GATE_HANGOVER_MS: u64 = 800;

pub const OFFLINE_CUT_SILENCE_MS: u64 = 700;
pub const OFFLINE_MAX_UTTERANCE_MS: u64 = 15_000;
pub const OFFLINE_MIN_UTTERANCE_MS: u64 = 400;
pub const OFFLINE_IN_FLIGHT_PER_SOURCE: usize = 2;
pub const OFFLINE_FRAME_BYTES: usize = 32_000;

pub const DIARIZE_THRESHOLD: f32 = 0.55;
pub const DIARIZE_MIN_ON_S: f32 = 0.2;
pub const DIARIZE_MIN_OFF_S: f32 = 0.5;
pub const DIARIZE_MIN_AUDIO_S: u64 = 20;
pub const DIARIZE_PROGRESS_HZ: u32 = 2;

/// Segment duration rules of 1.3.5.
pub const SEGMENT_TAIL_PAD_MS: u64 = 300;
pub const SEGMENT_MIN_DURATION_MS: u64 = 200;
pub const ACCUMULATOR_MAP_ENTRIES: usize = 600;

pub const ENGINE_NAME_ONLINE: &str = "orukeet/online_ws";
pub const ENGINE_NAME_OFFLINE: &str = "orukeet/offline_ws";
pub const WHISPER_EXPECTED_BYTES: u64 = 1_600_000_000;
