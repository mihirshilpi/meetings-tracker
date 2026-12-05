//! BACKEND-SPEC 4.1 constants owned by this crate. Shared values are re-exported from `mt_core::consts`.

pub use mt_core::consts::{
    FINISH_HARD_TIMEOUT_MS, FINISH_IDLE_TIMEOUT_MS, MAX_SPEAKER_COUNT, SHERPA_PORT_RANGE,
    SHERPA_READY_TIMEOUT_MS, SPEAKER_SUGGESTIONS_MAX,
};

/// Lazy respawns of a dead server allowed per `SHERPA_RESTART_WINDOW_MS` before `EngineEvent::Unavailable`.
pub const SHERPA_MAX_RESTARTS: u32 = 2;
/// Sliding window of the server restart budget (10 min).
pub const SHERPA_RESTART_WINDOW_MS: u64 = 600_000;
/// SIGTERM grace before SIGKILL when stopping the server.
pub const SHERPA_STOP_GRACE_MS: u64 = 5_000;
/// Ports tried by one `ensure_ready` when the server reports "address in use".
pub const SHERPA_PORT_ATTEMPTS: u32 = 4;
/// Per-stream WebSocket connect timeout.
pub const WS_CONNECT_TIMEOUT_MS: u64 = 5_000;
/// `StreamHandle::push` fails with `Backpressure` above this much queued, unsent audio.
pub const STREAM_BACKPRESSURE_MS: u64 = 10_000;
/// Streams per engine (mic + system).
pub const MAX_CONCURRENT_STREAMS: u8 = 2;

/// f32-scale RMS at or above which a chunk is sent to the server.
pub const GATE_RMS: f32 = 0.001;
/// Audio after the last speech chunk that is still sent.
pub const GATE_HANGOVER_MS: u64 = 800;

/// Silence after speech that closes an offline utterance. Counted on the raw speech decision, not on the gate's
/// hangover, so text is requested 600 ms after someone stops (it used to be hangover + 700 ms = 1.5 s).
pub const OFFLINE_CUT_SILENCE_MS: u64 = 600;
/// Once an utterance is this long, the next short pause closes it, so a long monologue shows up phrase by phrase
/// instead of in `OFFLINE_MAX_UTTERANCE_MS` blocks.
pub const OFFLINE_SOFT_UTTERANCE_MS: u64 = 6_000;
/// The pause that closes an utterance longer than `OFFLINE_SOFT_UTTERANCE_MS` (a breath between phrases).
pub const OFFLINE_SOFT_CUT_SILENCE_MS: u64 = 300;
/// Longest offline utterance (cut mid-speech when no pause came).
pub const OFFLINE_MAX_UTTERANCE_MS: u64 = 15_000;
/// Shortest offline utterance (speech part); shorter ones are dropped. Two 100 ms chunks: a short "yes" survives, a
/// single click does not.
pub const OFFLINE_MIN_UTTERANCE_MS: u64 = 200;
/// Offline requests in flight per source.
pub const OFFLINE_IN_FLIGHT_PER_SOURCE: usize = 2;
/// Largest binary frame of an offline request.
pub const OFFLINE_FRAME_BYTES: usize = 32_000;

/// `--clustering.cluster-threshold`.
pub const DIARIZE_THRESHOLD: f32 = 0.55;
/// `--min-duration-on` (seconds).
pub const DIARIZE_MIN_ON_S: f32 = 0.2;
/// `--min-duration-off` (seconds).
pub const DIARIZE_MIN_OFF_S: f32 = 0.5;
/// Recordings shorter than this are not diarized.
pub const DIARIZE_MIN_AUDIO_S: u64 = 20;
/// Maximum diarization progress reports per second.
pub const DIARIZE_PROGRESS_HZ: u32 = 2;

/// Segment duration rules of 1.3.5.
pub const SEGMENT_TAIL_PAD_MS: u64 = 300;
/// Shortest segment duration.
pub const SEGMENT_MIN_DURATION_MS: u64 = 200;
/// Sent-time map entries kept per stream.
pub const ACCUMULATOR_MAP_ENTRIES: usize = 600;

/// `TranscriptLine::engine` of the online engine.
pub const ENGINE_NAME_ONLINE: &str = "orukeet/online_ws";
/// `TranscriptLine::engine` of the offline engine.
pub const ENGINE_NAME_OFFLINE: &str = "orukeet/offline_ws";
/// Size shown for the (not shipped) Whisper model.
pub const WHISPER_EXPECTED_BYTES: u64 = 1_600_000_000;

/// Reconnect attempts per online stream after a socket failure (BACKEND-SPEC 1.3.3: "reconnect once").
pub const STREAM_MAX_RECONNECTS: u32 = 1;
/// Commands buffered between `StreamHandle::push` and the stream task (well above 10 s of 100 ms chunks).
pub const STREAM_CMD_CAPACITY: usize = 512;
/// Engine events buffered per stream before the stream task waits for the consumer.
pub const STREAM_EVENT_CAPACITY: usize = 256;
/// TCP-connect readiness poll interval (BACKEND-SPEC 4.6).
pub const SHERPA_TCP_POLL_MS: u64 = 250;
/// Upper bound on the warm-up round trip after readiness; a failed warm-up is logged and ignored.
pub const SHERPA_WARMUP_TIMEOUT_MS: u64 = 15_000;
/// Lines of server stderr kept for error messages and `engines.json.last_failure`.
pub const SHERPA_STDERR_TAIL_LINES: usize = 20;
/// Per-request reply timeout of the offline server (one utterance of at most 15 s).
pub const OFFLINE_REPLY_TIMEOUT_MS: u64 = 30_000;
/// Diarizer stop grace (BACKEND-SPEC 1.3.6).
pub const DIARIZE_STOP_GRACE_MS: u64 = 2_000;
/// Bytes of diarizer stderr kept for `DiarizeOutcome::stderr_tail`.
pub const DIARIZE_STDERR_TAIL_BYTES: usize = 500;

/// Approximate size of the Orukeet v0.1.0 int8 file set when nothing is installed or found (UI estimate only).
pub const ORUKEET_EXPECTED_BYTES: u64 = 700_000_000;
/// `tokens.txt` must have at least this many lines for `model_ok` (BACKEND-SPEC 6.4).
pub const TOKENS_MIN_LINES: usize = 100;
/// Each diarization model must be at least 1 MiB for `model_ok` (BACKEND-SPEC 6.4).
pub const DIARIZE_MODEL_MIN_BYTES: u64 = 1024 * 1024;
/// A successful start probe older than this is repeated (BACKEND-SPEC 6.4).
pub const CAPABILITY_REPROBE_DAYS: i64 = 7;
/// The online server is skipped in favour of the offline one after this many consecutive start failures (4.6).
pub const ONLINE_MAX_CONSECUTIVE_FAILURES: u32 = 2;
/// Copy buffer for model installs.
pub const MODEL_COPY_CHUNK_BYTES: usize = 1024 * 1024;
/// Minimum interval between progress events (<= 2 Hz).
pub const PROGRESS_MIN_INTERVAL_MS: u64 = 500;
/// The OpenWhispr development checkout named in `reference/packaging-and-binaries.md` (BACKEND-SPEC 6.4).
pub const OPENWHISPR_DEV_DIARIZATION: &str = "/Users/mihirshilpi/Documents/GitHub/dev-agent-workspace/openwhispr/resources/bin/diarization-models";
/// After a lost connection, how long to wait for the server's death to be noticed (supervisor drain) and a
/// respawned server to accept connections before giving up on the reconnect.
pub const STREAM_RECONNECT_WINDOW_MS: u64 = 3_000;
