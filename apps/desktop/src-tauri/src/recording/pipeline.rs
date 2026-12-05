//! Per-meeting tasks (BACKEND-SPEC 1.5.3): `CaptureEvent::Pcm` fan-out to engine stream (through `Gate`), WAV
//! writers, `LevelsMeter`, `ActivityMonitor`; `EngineEvent::Segment` → `SpeakerResolver` → `TranscriptWriter` →
//! `index.append_segment` → `transcript://segment`; partials rate-limited to 10 Hz; frames → `process_new_frame` →
//! `FrameIndex::upsert` + save → `frames://kept`; journal heartbeat every 5 s.
//!
//! One task owns the transcript writer, the WAV writers and the engine stream handles; everything it shares with
//! the controller (meeting.json, speakers, in-memory lines, frames, stream flags) lives in [`LiveMeta`]. The
//! ActivityMonitor and LevelsMeter are fed inside the capture session; the pipeline forwards activity and mic
//! ownership to the controller as [`PipelineEvent`]s and samples the meter for `recording://levels`.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};
use mt_capture::levels::LevelsMeter;
use mt_capture::screen_frames::{FramesEvent, PresentingMode};
use mt_capture::session::{CaptureEvent, StreamKind};
use mt_core::health::{
    AudioSource, Expected, FindingCode, FinishFacts, GapCause, HealthAction, HealthMonitor,
    HealthStream, NoticeKind, PcmLevel, Severity,
};
use mt_core::ids::{MeetingId, SegmentId, SpeakerKey};
use mt_core::index::Index;
use mt_core::ipc::{self, ProblemCode, Source};
use mt_core::problem::ProblemSet;
use mt_core::store::frames::{FrameEntry, FrameIndex, process_new_frame};
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::speakers::{SpeakerStats, SpeakerTable, normalise_name};
use mt_core::store::transcript::{TranscriptLine, TranscriptWriter, rewrite_transcript};
use mt_transcribe::engine::{Engine, EngineEvent, OpenedStream, SourceStream, StreamHandle};
use mt_transcribe::gate::Gate;
use parking_lot::Mutex;
use tokio::sync::{mpsc, oneshot};

use super::capture::SharedCapture;
use super::speakers::SpeakerResolver;
use crate::events::{self, EventSink};
use crate::hooks::UiHooks;

/// Capacity of the pipeline → controller channel (activity / ownership / faults; lossy when full).
const PIPELINE_EVENT_CAPACITY: usize = 256;
/// Capacity of the merged engine-event channel.
const ENGINE_EVENT_CAPACITY: usize = 512;
/// Roster changes are written to meeting.json at most this often.
const ROSTER_DEBOUNCE_MS: u64 = 5_000;
/// Samples per millisecond at 16 kHz.
const SAMPLES_PER_MS: u64 = 16;
/// Gaps in a WAV shorter than this are not padded (PCM chunk jitter).
const WAV_PAD_SLACK_SAMPLES: u64 = 3_200;
/// Delay before re-opening an engine stream that died for good (its one in-stream reconnect was spent), by
/// consecutive failed attempt; the last value repeats. A long meeting must not lose transcription for its remaining
/// hours because the server hiccuped twice.
#[cfg(not(test))]
const STREAM_REOPEN_BACKOFF_MS: [u64; 5] = [15_000, 30_000, 60_000, 120_000, 300_000];
#[cfg(test)]
const STREAM_REOPEN_BACKOFF_MS: [u64; 5] = [50, 50, 100, 100, 200];
/// Audio kept per source while the engine is still starting (the sherpa server may take up to a minute to load
/// its models); past this the oldest audio is dropped and the meeting is marked truncated.
const ENGINE_WAIT_BUFFER_MS: u64 = 90_000;
/// Audio kept per source for replay after a recogniser restart.
const HEALTH_REPLAY_MS: u64 = 60_000;
/// At finish, how long the pipeline still waits for an engine that is starting (or catching up on buffered audio).
const FINISH_ENGINE_WAIT_MS: u64 = 20_000;

/// Handles of the running per-meeting tasks; dropped/awaited on Finishing.
pub struct Pipeline {
    tasks: Vec<tokio::task::JoinHandle<()>>,
    cmd: Option<mpsc::Sender<PipelineCmd>>,
}

/// What the pipeline reports back to the controller.
#[derive(Debug)]
pub enum PipelineEvent {
    DiskFull,
    StreamLost(mt_core::ipc::Source),
    Activity(mt_capture::activity::Activity),
    ExternalMic(mt_capture::mic_listener::ExternalMicState),
    /// The health monitor asks for one restart of a capture stream that went quiet.
    RestartStream(StreamKind),
}

/// Everything about the live meeting that the pipeline and the controller both read or change.
pub struct LiveMeta {
    /// The meeting (`test` for the onboarding test recording).
    pub meeting_id: MeetingId,
    /// The meeting folder; `None` for the test recording (nothing is written).
    pub dir: Option<Utf8PathBuf>,
    /// meeting.json as it will be written.
    pub meeting: MeetingJson,
    /// The speaker table (mirrored into `meeting.speakers` on every write).
    pub speakers: SpeakerTable,
    /// AX active-speaker timeline and roster.
    pub resolver: SpeakerResolver,
    /// Every final line of this meeting, in arrival order (served to `get_transcript` while live).
    pub lines: Vec<TranscriptLine>,
    /// frames/frames.json.
    pub frames: FrameIndex,
    /// What is delivering right now (`RecordingState.streams`).
    pub streams: ipc::Streams,
    /// End of the newest segment (journal heartbeat).
    pub last_segment_end_ms: u64,
    /// WAV data bytes (journal heartbeat).
    pub system_wav_bytes: u64,
    /// WAV data bytes (journal heartbeat).
    pub mic_wav_bytes: u64,
    /// Last call-window title seen (frames' `window_title`).
    pub window_title: Option<String>,
    /// Some engine stream lost audio (meeting.json `truncated`).
    pub truncated: bool,
    /// The state dot (`RecordingState.health`).
    pub health_status: Option<ipc::HealthStatus>,
    /// Live transcription could not be recovered: processing must not delete this meeting's audio.
    pub keep_audio_for_fallback: bool,
}

impl LiveMeta {
    /// Fresh state for a meeting (or the resumed one: `lines` / `frames` / `speakers` carry over).
    pub fn new(
        meeting: MeetingJson,
        dir: Option<Utf8PathBuf>,
        lines: Vec<TranscriptLine>,
        frames: FrameIndex,
    ) -> Self {
        let speakers = SpeakerTable::from_json(&meeting);
        let mut resolver = SpeakerResolver::new();
        resolver.record_roster(&meeting.roster);
        let last_segment_end_ms = lines.iter().map(TranscriptLine::end_ms).max().unwrap_or(0);
        Self {
            meeting_id: meeting.id.clone(),
            dir,
            meeting,
            speakers,
            resolver,
            lines,
            frames,
            streams: ipc::Streams::default(),
            last_segment_end_ms,
            system_wav_bytes: 0,
            mic_wav_bytes: 0,
            window_title: None,
            truncated: false,
            health_status: None,
            keep_audio_for_fallback: false,
        }
    }

    /// Mirrors speakers/participants into meeting.json and writes it atomically (no-op for the test recording).
    pub fn write_meeting_json(&mut self) -> crate::Result<()> {
        let Some(dir) = self.dir.clone() else {
            return Ok(());
        };
        let stats = SpeakerStats::from_lines(&self.lines);
        self.meeting.speakers = self.speakers.records().to_vec();
        self.meeting.participants = self.speakers.participants(&stats, &self.meeting.roster);
        self.meeting.write(&dir)?;
        Ok(())
    }

    /// The `ipc::Speaker` list of the live meeting.
    pub fn speakers_ipc(&self) -> Vec<ipc::Speaker> {
        self.speakers.to_ipc(&SpeakerStats::from_lines(&self.lines))
    }

    /// Key of an existing speaker named `name` (AX name or display name), without allocating.
    fn existing_key_for(&self, name: &str) -> Option<SpeakerKey> {
        let norm = normalise_name(name);
        self.speakers
            .records()
            .iter()
            .find(|r| {
                [r.name.as_deref(), r.ax_name.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|n| normalise_name(n) == norm)
            })
            .map(|r| r.key.clone())
    }
}

/// Shared handle of the live meeting state.
pub type SharedMeta = Arc<Mutex<LiveMeta>>;

/// Inputs of [`Pipeline::start`].
pub struct PipelineContext {
    /// Event sink for `transcript://*`, `frames://kept`, `speaker://active`, `recording://levels`, `meeting://updated`.
    pub events: Arc<dyn EventSink>,
    /// HUD D for mid-recording problems.
    pub hooks: Arc<dyn UiHooks>,
    /// Live index updates; `None` for the test recording.
    pub index: Option<Arc<Mutex<Index>>>,
    /// Problems raised by the capture session.
    pub problems: Arc<Mutex<ProblemSet>>,
    /// The live meeting.
    pub meta: SharedMeta,
    /// For presenting-mode switches.
    pub capture: SharedCapture,
    /// The capture's levels meter.
    pub levels: Option<Arc<Mutex<LevelsMeter>>>,
    /// `recording://levels` runs while this is `> 0`.
    pub levels_subscribers: Arc<AtomicUsize>,
    /// The transcription engine (`None` when unavailable: wavs still written).
    pub engine: Option<Arc<dyn Engine>>,
    /// Meeting offset where the engine streams start (0, or the resume offset).
    pub source_start_ms: u64,
    /// How long the engine may take to become ready. Capture does not wait for it: audio is buffered meanwhile
    /// (up to 90 s per source) and transcribed once the streams open.
    pub engine_ready_timeout: Duration,
    /// Problem variant raised when the engine does not become ready (`Default` when the models are missing).
    pub engine_unready_variant: mt_core::problem::ProblemVariant,
    /// Next segment sequence numbers `(mic, system)`.
    pub next_seqs: (u32, u32),
    /// Write `audio/system.wav`.
    pub write_system_wav: bool,
    /// Write `audio/mic.wav` (keep_audio).
    pub write_mic_wav: bool,
    /// The meeting clock's monotonic origin.
    pub t0: Instant,
}

/// Commands from the controller.
pub enum PipelineCmd {
    /// Drain the (stopped) capture, finish the engine streams, finalise WAVs.
    Finish(oneshot::Sender<PipelineStats>),
    /// (Re)open the engine stream for a source at the current offset (permission re-grant, wake from sleep).
    OpenStream(Source),
    /// The Mac woke from a sleep of this length.
    Slept(Duration),
    /// The controller's disk check changed level (`low`: snapshots paused; `full`: about to stop).
    Disk {
        /// Under the low limit.
        low: bool,
        /// Under the full limit.
        full: bool,
    },
    /// Rename on the live meeting (the writer must be reopened after the rewrite).
    Rename {
        /// Speaker to rename (ignored when `segment_ids` is not empty).
        key: SpeakerKey,
        /// New name.
        name: String,
        /// Only these lines move to `name`.
        segment_ids: Vec<SegmentId>,
        /// `(speakers, relabels)` for `meeting://speakers_updated`.
        reply: oneshot::Sender<crate::Result<(Vec<ipc::Speaker>, Vec<ipc::Relabel>)>>,
    },
}

impl Pipeline {
    /// A pipeline that only forwards capture activity / ownership / stream loss (no engine, no writers). Used where
    /// nothing must be persisted; the controller uses [`Pipeline::start`].
    pub fn spawn(capture: mpsc::Receiver<CaptureEvent>) -> (Self, mpsc::Receiver<PipelineEvent>) {
        let (tx, rx) = mpsc::channel(PIPELINE_EVENT_CAPACITY);
        let task = tokio::spawn(async move {
            let mut capture = capture;
            while let Some(ev) = capture.recv().await {
                if let Some(pe) = forwardable(&ev) {
                    send_lossy(&tx, pe);
                }
            }
        });
        (
            Self {
                tasks: vec![task],
                cmd: None,
            },
            rx,
        )
    }

    /// Opens the writers and spawns the per-meeting task. The engine streams open in the background (the engine
    /// may still be starting): the capture's audio is buffered until they do.
    pub async fn start(
        ctx: PipelineContext,
        capture: mpsc::Receiver<CaptureEvent>,
    ) -> crate::Result<(Self, mpsc::Receiver<PipelineEvent>)> {
        let (tx, rx) = mpsc::channel(PIPELINE_EVENT_CAPACITY);
        let (cmd_tx, cmd_rx) = mpsc::channel(16);
        let (meeting_id, dir) = {
            let m = ctx.meta.lock();
            (m.meeting_id.clone(), m.dir.clone())
        };
        let writer = match &dir {
            Some(d) => Some(TranscriptWriter::open(d)?),
            None => None,
        };
        let mut wav_system = None;
        let mut wav_mic = None;
        if let Some(d) = &dir {
            let audio = d.join(mt_core::store::layout::AUDIO_DIR);
            if ctx.write_system_wav {
                wav_system = Some(AlignedWav::open(&audio.join("system.wav"))?);
            }
            if ctx.write_mic_wav {
                wav_mic = Some(AlignedWav::open(&audio.join("mic.wav"))?);
            }
        }
        let (eng_tx, eng_rx) = mpsc::channel(ENGINE_EVENT_CAPACITY);
        let (open_tx, open_rx) = mpsc::channel(4);
        // Sources are expected from their first `StreamUp`; a resumed meeting keeps its earlier gaps and findings.
        let health = HealthMonitor::new(
            Expected {
                mic: false,
                system: false,
                transcription: false,
            },
            ctx.source_start_ms,
        )
        .resume_from(ctx.meta.lock().meeting.health.clone());
        let mut task = PipelineTask {
            meeting_id,
            dir,
            ctx,
            out: tx,
            writer,
            wav_system,
            wav_mic,
            streams: [None, None],
            gates: [Gate::new(), Gate::new()],
            eng_tx: Some(eng_tx),
            limiter: PartialLimiter::new(crate::consts::PARTIAL_MAX_HZ),
            presenting: None,
            roster_dirty_since: None,
            segments: 0,
            truncated: false,
            engine_failed: false,
            reopen_at: [None, None],
            reopen_failures: [0, 0],
            reopen_inflight: [false, false],
            open_tx: Some(open_tx),
            stream_gen: [0, 0],
            last_gen: 0,
            awaiting_open: [false, false],
            pending: [
                PendingPcm::new(ENGINE_WAIT_BUFFER_MS * SAMPLES_PER_MS),
                PendingPcm::new(ENGINE_WAIT_BUFFER_MS * SAMPLES_PER_MS),
            ],
            health,
            recent: [
                PendingPcm::new(HEALTH_REPLAY_MS * SAMPLES_PER_MS),
                PendingPcm::new(HEALTH_REPLAY_MS * SAMPLES_PER_MS),
            ],
            last_text_end_ms: [0, 0],
        };
        task.spawn_initial_open();
        let handle = tokio::spawn(task.run(capture, eng_rx, cmd_rx, open_rx));
        Ok((
            Self {
                tasks: vec![handle],
                cmd: Some(cmd_tx),
            },
            rx,
        ))
    }

    /// A command sender for live operations (rename, stream re-open); `None` for a forwarder-only pipeline.
    pub fn commands(&self) -> Option<mpsc::Sender<PipelineCmd>> {
        self.cmd.clone()
    }

    /// Drains engine streams (`finish`) and finalises WAV headers.
    pub async fn finish(self) -> crate::Result<PipelineStats> {
        let mut stats = PipelineStats::default();
        if let Some(cmd) = &self.cmd {
            let (reply_tx, reply_rx) = oneshot::channel();
            if cmd.send(PipelineCmd::Finish(reply_tx)).await.is_ok() {
                let hard = Duration::from_millis(
                    crate::consts::FINISH_HARD_TIMEOUT_MS + FINISH_ENGINE_WAIT_MS + 5_000,
                );
                match tokio::time::timeout(hard, reply_rx).await {
                    Ok(Ok(s)) => stats = s,
                    Ok(Err(_)) => tracing::warn!("pipeline ended without reporting stats"),
                    Err(_) => {
                        tracing::error!("pipeline finish exceeded the hard timeout; aborting");
                        stats.truncated = true;
                    }
                }
            }
        }
        for t in self.tasks {
            if !t.is_finished() {
                t.abort();
            }
            let _ = t.await;
        }
        Ok(stats)
    }
}

#[derive(Clone, Debug, Default)]
pub struct PipelineStats {
    pub segments: u32,
    pub truncated: bool,
    pub system_wav_bytes: u64,
    pub mic_wav_bytes: u64,
}

fn forwardable(ev: &CaptureEvent) -> Option<PipelineEvent> {
    match ev {
        CaptureEvent::Activity(a) => Some(PipelineEvent::Activity(*a)),
        CaptureEvent::ExternalMic(s) => Some(PipelineEvent::ExternalMic(s.clone())),
        CaptureEvent::StreamDown {
            kind,
            permanent: true,
            ..
        } => match kind {
            StreamKind::Mic => Some(PipelineEvent::StreamLost(Source::Mic)),
            StreamKind::System => Some(PipelineEvent::StreamLost(Source::System)),
            _ => None,
        },
        _ => None,
    }
}

fn health_source(s: Source) -> AudioSource {
    match s {
        Source::Mic => AudioSource::Mic,
        Source::System => AudioSource::System,
    }
}

fn health_stream(k: StreamKind) -> HealthStream {
    match k {
        StreamKind::Mic => HealthStream::Mic,
        StreamKind::System => HealthStream::System,
        StreamKind::Snapshots => HealthStream::Snapshots,
        StreamKind::Names => HealthStream::Names,
    }
}

/// Maps the session's machine-readable `StreamDown` reason to a gap cause.
fn gap_cause(reason: &str) -> GapCause {
    let r = reason.to_ascii_lowercase();
    if r.contains("permission") || r.contains("revoked") || r.contains("denied") {
        GapCause::PermissionRevoked
    } else if r.contains("exit") || r.contains("crash") || r.contains("died") {
        GapCause::HelperExited
    } else if r.contains("no_audio") || r.contains("stall") || r.contains("timeout") {
        GapCause::NoData
    } else if r.contains("disk") || r.contains("paused") {
        GapCause::DiskLow
    } else {
        GapCause::Other
    }
}

fn pcm_level(samples: &[i16]) -> PcmLevel {
    if samples.iter().all(|s| *s == 0) {
        PcmLevel::Zero
    } else if mt_core::audio::rms_i16(samples) >= mt_capture::constants::AUDIBLE_RMS {
        PcmLevel::Audible
    } else {
        PcmLevel::Quiet
    }
}

/// Interval of the health tick. Tests shorten it with `MT_HEALTH_TICK_MS`.
fn health_tick_ms() -> u64 {
    std::env::var("MT_HEALTH_TICK_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(mt_core::health::TICK_MS)
}

/// Notices the panel shows. Lost streams, a dead engine and missing snapshots already have their own problem
/// banners (docs/NOTIFICATIONS.md), so the monitor does not announce those a second time.
fn notice_is_shown(code: FindingCode) -> bool {
    use FindingCode as C;
    matches!(
        code,
        C::RecogniserStalled
            | C::CallAudioSilent
            | C::MicSilent
            | C::CallAudioStopped
            | C::MicStopped
            | C::WriteFailed
    )
}

fn send_lossy(tx: &mpsc::Sender<PipelineEvent>, ev: PipelineEvent) {
    match tx.try_send(ev) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(ev)) => {
            tracing::warn!(?ev, "pipeline → controller channel full; event dropped")
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {}
    }
}

fn src_idx(s: Source) -> usize {
    match s {
        Source::Mic => 0,
        Source::System => 1,
    }
}

fn is_disk_full(e: &mt_core::Error) -> bool {
    matches!(e, mt_core::Error::Io { source, .. } if source.kind() == std::io::ErrorKind::StorageFull)
}

/// A WAV writer that keeps the file aligned to the meeting clock: gaps in the PCM (stream restarts, the time
/// between a meeting and its resume) are padded with silence so that `offset_ms` in the transcript equals the
/// position in the file (the diarizer assumes the wav starts at offset 0).
///
/// The padding is written in bounded steps ([`WAV_PAD_STEP_SAMPLES`] per call), with the audio that arrives
/// meanwhile queued behind it: a resume whose wav was deleted after processing can need hours of silence, which
/// must not stall the pipeline task. Whatever is still queued is written by `finish` (off the async runtime).
struct AlignedWav {
    writer: mt_core::audio::WavWriter16k,
    /// Position on the meeting clock, in samples: what the file holds once `queue` is written.
    samples: u64,
    /// Silence and audio not written yet, in order.
    queue: VecDeque<WavPending>,
    /// Samples of audio (not silence) in `queue`.
    queued_pcm: u64,
}

/// Silence padding written per step; about 10 s of audio (320 KB).
const WAV_PAD_STEP_SAMPLES: u64 = 160_000;
/// Audio held behind padding that cannot be written (the disk keeps failing) is capped at 5 minutes; past that new
/// audio is kept only as its length in silence, so the file stays aligned and memory stays bounded.
const WAV_QUEUE_MAX_PCM_SAMPLES: u64 = 5 * 60 * 16_000;

enum WavPending {
    Silence(u64),
    Pcm(Vec<i16>),
}

impl AlignedWav {
    /// Creates the file, carrying over the samples of an existing file at `path` (resume).
    ///
    /// A finalised file is appended to in place. Only a file whose header is stale is read back and rewritten
    /// (that rewrite truncates first, so it is the exception: a crash during it, or the memory of a three-hour
    /// file, would otherwise be paid on every resume).
    fn open(path: &Utf8Path) -> crate::Result<Self> {
        if path.exists() {
            match mt_core::audio::WavWriter16k::append(path) {
                Ok(writer) => {
                    let samples = writer.data_bytes() / 2;
                    return Ok(Self {
                        writer,
                        samples,
                        queue: VecDeque::new(),
                        queued_pcm: 0,
                    });
                }
                Err(e) => tracing::warn!(%path, error = %e, "wav not appendable; rewriting it"),
            }
        }
        let previous = if path.exists() {
            match read_wav_samples(path) {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::warn!(%path, error = %e, "existing wav unreadable; starting a new one");
                    None
                }
            }
        } else {
            None
        };
        let mut writer = mt_core::audio::WavWriter16k::create(path)?;
        let mut samples = 0;
        if let Some(prev) = previous {
            for chunk in prev.chunks(16_000) {
                writer.write(chunk)?;
            }
            samples = prev.len() as u64;
        }
        Ok(Self {
            writer,
            samples,
            queue: VecDeque::new(),
            queued_pcm: 0,
        })
    }

    /// Places `chunk` at `offset_ms`, padding a gap before it with silence. Writes at most one padding step now;
    /// the rest follows on later calls and [`AlignedWav::pump`].
    fn write_at(&mut self, offset_ms: u64, chunk: &[i16]) -> mt_core::Result<()> {
        let target = offset_ms.saturating_mul(SAMPLES_PER_MS);
        if target > self.samples + WAV_PAD_SLACK_SAMPLES {
            let missing = target - self.samples;
            self.push_silence(missing);
        }
        let n = chunk.len() as u64;
        if self.queued_pcm + n > WAV_QUEUE_MAX_PCM_SAMPLES {
            self.push_silence(n);
        } else if n > 0 {
            self.queue.push_back(WavPending::Pcm(chunk.to_vec()));
            self.queued_pcm += n;
            self.samples += n;
        }
        self.pump(WAV_PAD_STEP_SAMPLES)
    }

    fn push_silence(&mut self, n: u64) {
        if let Some(WavPending::Silence(left)) = self.queue.back_mut() {
            *left += n;
        } else {
            self.queue.push_back(WavPending::Silence(n));
        }
        self.samples += n;
    }

    /// Writes queued items in order, at most `budget` samples of silence. A failed write keeps the item (and what is
    /// behind it) for the next call.
    fn pump(&mut self, budget: u64) -> mt_core::Result<()> {
        static ZEROS: [i16; 16_000] = [0; 16_000];
        let mut budget = budget;
        while let Some(front) = self.queue.front_mut() {
            match front {
                WavPending::Silence(left) => {
                    while *left > 0 && budget > 0 {
                        let n = (*left).min(budget).min(ZEROS.len() as u64);
                        self.writer.write(&ZEROS[..n as usize])?;
                        *left -= n;
                        budget -= n;
                    }
                    if *left > 0 {
                        return Ok(());
                    }
                }
                WavPending::Pcm(c) => {
                    self.writer.write(c)?;
                    self.queued_pcm -= c.len() as u64;
                }
            }
            self.queue.pop_front();
        }
        Ok(())
    }

    /// Everything placed so far is on disk.
    fn caught_up(&self) -> bool {
        self.queue.is_empty()
    }

    fn data_bytes(&self) -> u64 {
        self.writer.data_bytes()
    }

    /// Writes what is still queued and finalises the header; returns the data bytes on disk. Blocking: the pipeline
    /// runs it on the blocking pool.
    fn finish(mut self) -> (u64, mt_core::Result<()>) {
        let drained = self.pump(u64::MAX);
        let bytes = self.data_bytes();
        let r = drained.and_then(|()| self.writer.finalize());
        (bytes, r)
    }

    #[cfg(test)]
    fn finalize(self) -> mt_core::Result<()> {
        self.finish().1
    }
}

/// PCM16 samples of a WAV written by `WavWriter16k` (header sizes may be stale: the data runs to end of file).
fn read_wav_samples(path: &Utf8Path) -> std::io::Result<Vec<i16>> {
    let bytes = std::fs::read(path)?;
    let pos = bytes
        .windows(4)
        .take(4096)
        .position(|w| w == b"data")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "no data chunk"))?;
    let start = pos + 8;
    let data = bytes.get(start..).unwrap_or_default();
    Ok(data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect())
}

struct PipelineTask {
    meeting_id: MeetingId,
    dir: Option<Utf8PathBuf>,
    ctx: PipelineContext,
    out: mpsc::Sender<PipelineEvent>,
    writer: Option<TranscriptWriter>,
    wav_system: Option<AlignedWav>,
    wav_mic: Option<AlignedWav>,
    streams: [Option<Box<dyn StreamHandle>>; 2],
    gates: [Gate; 2],
    /// Engine events, tagged with the generation of the stream that produced them.
    eng_tx: Option<mpsc::Sender<(u64, EngineEvent)>>,
    /// Generation of the live stream per source (a replaced stream keeps finishing in the background, and its
    /// errors must not take down its replacement).
    stream_gen: [u64; 2],
    /// Last generation handed out.
    last_gen: u64,
    limiter: PartialLimiter,
    presenting: Option<bool>,
    roster_dirty_since: Option<Instant>,
    segments: u32,
    truncated: bool,
    engine_failed: bool,
    /// When to re-open a dead engine stream, per source.
    reopen_at: [Option<Instant>; 2],
    /// Consecutive failed re-opens, per source (backoff index).
    reopen_failures: [u32; 2],
    /// A re-open is running in the background, per source.
    reopen_inflight: [bool; 2],
    /// Background opens (the first one, and re-opens) report here.
    open_tx: Option<mpsc::Sender<OpenResult>>,
    /// The first stream of a source is still opening (the engine may be starting); its audio goes to `pending`.
    awaiting_open: [bool; 2],
    /// Audio waiting for its stream, per source (oldest first).
    pending: [PendingPcm; 2],
    /// Capture health: rules, gaps and findings of this recording.
    health: HealthMonitor,
    /// The last minute of audio per source, replayed into a recogniser stream that had to be restarted.
    recent: [PendingPcm; 2],
    /// End of the newest segment per source (where a replay starts).
    last_text_end_ms: [u64; 2],
}

/// A stream opened in the background.
struct OpenResult {
    source: Source,
    /// The first stream of the meeting (or resume), opened while the capture was already running.
    initial: bool,
    /// The engine did not become ready (rather than the stream failing to open).
    unready: bool,
    result: mt_transcribe::Result<OpenedStream>,
}

/// PCM held while a source's engine stream is not open yet (bounded; drops the oldest audio first).
struct PendingPcm {
    chunks: VecDeque<(u64, Vec<i16>)>,
    samples: u64,
    cap_samples: u64,
    dropped_samples: u64,
}

impl PendingPcm {
    fn new(cap_samples: u64) -> Self {
        Self {
            chunks: VecDeque::new(),
            samples: 0,
            cap_samples,
            dropped_samples: 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Offset of the oldest chunk held.
    fn first_offset_ms(&self) -> Option<u64> {
        self.chunks.front().map(|c| c.0)
    }

    /// Queues a chunk; returns how many samples of older audio had to be dropped to stay within the cap.
    fn push(&mut self, offset_ms: u64, samples: &[i16]) -> u64 {
        self.chunks.push_back((offset_ms, samples.to_vec()));
        self.samples += samples.len() as u64;
        let mut dropped = 0;
        while self.samples > self.cap_samples {
            let Some((_, old)) = self.chunks.pop_front() else {
                break;
            };
            self.samples -= old.len() as u64;
            dropped += old.len() as u64;
        }
        self.dropped_samples += dropped;
        dropped
    }

    fn pop_front(&mut self) {
        if let Some((_, c)) = self.chunks.pop_front() {
            self.samples -= c.len() as u64;
        }
    }

    /// Forgets everything held; returns the samples dropped.
    fn clear(&mut self) -> u64 {
        let n = self.samples;
        self.chunks.clear();
        self.samples = 0;
        n
    }
}

impl PipelineTask {
    fn now_ms(&self) -> u64 {
        self.ctx.t0.elapsed().as_millis() as u64
    }

    fn next_seq(&self, source: Source) -> u32 {
        let meta = self.ctx.meta.lock();
        meta.lines
            .iter()
            .filter(|l| l.source == source)
            .map(|l| l.id.seq().saturating_add(1))
            .max()
            .unwrap_or(0)
            .max(match source {
                Source::Mic => self.ctx.next_seqs.0,
                Source::System => self.ctx.next_seqs.1,
            })
    }

    async fn open_stream(&mut self, source: Source, start_ms: u64) {
        let Some(engine) = self.ctx.engine.clone() else {
            return;
        };
        if self.eng_tx.is_none() {
            return;
        }
        if self.awaiting_open[src_idx(source)] {
            // The first stream is still opening (the engine is starting); it will be a fresh one anyway.
            tracing::debug!(meeting_id = %self.meeting_id, ?source, "stream re-open skipped: still opening");
            return;
        }
        let next_seq = self.next_seq(source);
        // Audio still waiting for this source's stream is older than `start_ms`; the stream starts with it.
        let start_ms = self.pending[src_idx(source)]
            .first_offset_ms()
            .map_or(start_ms, |o| o.min(start_ms));
        if let Some(old) = self.streams[src_idx(source)].take() {
            // Keep what the old stream already has: finish it in the background, its events still arrive.
            tokio::spawn(old.finish());
        }
        match engine
            .open(SourceStream {
                source,
                source_start_ms: start_ms,
                next_seq,
            })
            .await
        {
            Ok(opened) => {
                self.install_stream(source, opened);
                tracing::info!(meeting_id = %self.meeting_id, ?source, start_ms, next_seq, "engine stream opened");
            }
            Err(e) => {
                tracing::warn!(meeting_id = %self.meeting_id, ?source, error = %e, "engine stream failed to open");
                if !self.awaiting_open[src_idx(source)] {
                    self.pending[src_idx(source)].clear();
                }
                self.raise_engine_problem();
            }
        }
    }

    /// Opens the first engine streams in the background: the engine may still be loading its models (up to a
    /// minute), and the capture must not wait for it. Audio arriving meanwhile is buffered in `pending`.
    fn spawn_initial_open(&mut self) {
        let (Some(engine), Some(tx)) = (self.ctx.engine.clone(), self.open_tx.clone()) else {
            return;
        };
        self.awaiting_open = [true, true];
        let timeout = self.ctx.engine_ready_timeout;
        let reqs = [Source::Mic, Source::System].map(|source| SourceStream {
            source,
            source_start_ms: self.ctx.source_start_ms,
            next_seq: self.next_seq(source),
        });
        tokio::spawn(async move {
            let ready = match tokio::time::timeout(timeout, engine.ensure_ready()).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("engine did not become ready in time".to_owned()),
            };
            for req in reqs {
                let source = req.source;
                let (unready, result) = match &ready {
                    Ok(()) => (false, engine.open(req).await),
                    Err(e) => (true, Err(mt_transcribe::Error::ServerNotReady(e.clone()))),
                };
                let msg = OpenResult {
                    source,
                    initial: true,
                    unready,
                    result,
                };
                if let Err(mpsc::error::SendError(msg)) = tx.send(msg).await {
                    if let Ok((h, _)) = msg.result {
                        h.abort();
                    }
                    break;
                }
            }
        });
    }

    fn on_opened(&mut self, msg: OpenResult) {
        if !msg.initial {
            self.on_reopened(msg.source, msg.result);
            return;
        }
        let source = msg.source;
        let i = src_idx(source);
        self.awaiting_open[i] = false;
        match msg.result {
            Ok(opened) => {
                if self.streams[i].is_some() || self.eng_tx.is_none() {
                    // Opened meanwhile by a command (wake, permission re-grant), or finishing.
                    opened.0.abort();
                    self.flush_pending(source);
                    return;
                }
                let held_ms = self.pending[i].samples / SAMPLES_PER_MS;
                self.install_stream(source, opened);
                tracing::info!(meeting_id = %self.meeting_id, ?source, held_ms, "engine stream opened; buffered audio flushed");
            }
            Err(e) => {
                let dropped_ms = self.pending[i].clear() / SAMPLES_PER_MS;
                tracing::warn!(meeting_id = %self.meeting_id, ?source, error = %e, dropped_ms, "engine not ready; recording without transcription");
                let variant = if msg.unready {
                    self.ctx.engine_unready_variant
                } else {
                    mt_core::problem::ProblemVariant::EngineCrashed
                };
                self.raise_engine_problem_variant(variant);
            }
        }
    }

    /// Hands buffered audio of `source` to its stream, oldest first. Stops at backpressure (retried on the next
    /// tick, so nothing is lost while the stream catches up).
    fn flush_pending(&mut self, source: Source) {
        let i = src_idx(source);
        loop {
            let Some((offset_ms, samples)) = self.pending[i].chunks.front() else {
                return;
            };
            let Some(h) = self.streams[i].as_mut() else {
                return;
            };
            if !self.gates[i].should_send(*offset_ms, samples) {
                self.pending[i].pop_front();
                continue;
            }
            match h.push(*offset_ms, samples) {
                Ok(()) => self.pending[i].pop_front(),
                Err(mt_transcribe::Error::Backpressure { .. }) => return,
                Err(other) => {
                    tracing::warn!(?source, error = %other, "engine push failed; stream closed");
                    if let Some(h) = self.streams[i].take() {
                        h.abort();
                    }
                    self.pending[i].clear();
                    self.truncated = true;
                    self.schedule_reopen(source);
                    return;
                }
            }
        }
    }

    /// Makes `opened` the live stream of `source` and forwards its events.
    fn install_stream(&mut self, source: Source, (handle, mut rx): OpenedStream) {
        let Some(eng_tx) = self.eng_tx.clone() else {
            handle.abort();
            return;
        };
        let i = src_idx(source);
        self.last_gen += 1;
        let generation = self.last_gen;
        self.stream_gen[i] = generation;
        self.streams[i] = Some(handle);
        self.gates[i].reset();
        self.reopen_at[i] = None;
        self.reopen_failures[i] = 0;
        self.awaiting_open[i] = false;
        let now = self.now_ms();
        self.health
            .set_transcribing(health_source(source), true, now);
        self.health.text(health_source(source), now);
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                if eng_tx.send((generation, ev)).await.is_err() {
                    break;
                }
            }
        });
        self.flush_pending(source);
    }

    /// The stream of `source` died for good: try a fresh one after a backoff (in the background, so the capture
    /// keeps flowing while the server restarts).
    fn schedule_reopen(&mut self, source: Source) {
        if self.ctx.engine.is_none() || self.eng_tx.is_none() {
            return;
        }
        let i = src_idx(source);
        let n = (self.reopen_failures[i] as usize).min(STREAM_REOPEN_BACKOFF_MS.len() - 1);
        let delay = Duration::from_millis(STREAM_REOPEN_BACKOFF_MS[n]);
        self.reopen_at[i] = Some(Instant::now() + delay);
        tracing::info!(meeting_id = %self.meeting_id, ?source, delay_ms = delay.as_millis() as u64, "engine stream will be re-opened");
    }

    fn start_due_reopens(&mut self) {
        let (Some(engine), Some(tx)) = (self.ctx.engine.clone(), self.open_tx.clone()) else {
            return;
        };
        if self.eng_tx.is_none() {
            return;
        }
        for source in [Source::Mic, Source::System] {
            let i = src_idx(source);
            let due = self.reopen_at[i].is_some_and(|at| Instant::now() >= at);
            if !due || self.reopen_inflight[i] || self.awaiting_open[i] || self.streams[i].is_some()
            {
                continue;
            }
            self.reopen_at[i] = None;
            self.reopen_inflight[i] = true;
            let req = SourceStream {
                source,
                source_start_ms: self.now_ms(),
                next_seq: self.next_seq(source),
            };
            let engine = engine.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                let result = engine.open(req).await;
                let _ = tx
                    .send(OpenResult {
                        source,
                        initial: false,
                        unready: false,
                        result,
                    })
                    .await;
            });
        }
    }

    fn on_reopened(&mut self, source: Source, r: mt_transcribe::Result<OpenedStream>) {
        let i = src_idx(source);
        self.reopen_inflight[i] = false;
        match r {
            Ok(opened) => {
                if self.streams[i].is_some() || self.eng_tx.is_none() {
                    // Re-opened meanwhile (wake, permission) or finishing: not needed.
                    opened.0.abort();
                    return;
                }
                self.install_stream(source, opened);
                tracing::info!(meeting_id = %self.meeting_id, ?source, "engine stream re-opened");
                if self.engine_failed {
                    self.engine_failed = false;
                    let ev = self.ctx.problems.lock().clear(ProblemCode::ModelMissing);
                    if let Some(ev) = ev {
                        events::emit_problem_cleared(self.ctx.events.as_ref(), &ev);
                        self.ctx.hooks.problem_cleared(ProblemCode::ModelMissing);
                    }
                }
            }
            Err(e) => {
                tracing::warn!(meeting_id = %self.meeting_id, ?source, error = %e, "engine stream re-open failed");
                self.reopen_failures[i] = self.reopen_failures[i].saturating_add(1);
                self.schedule_reopen(source);
            }
        }
    }

    fn raise_engine_problem(&mut self) {
        self.raise_engine_problem_variant(mt_core::problem::ProblemVariant::EngineCrashed);
    }

    fn on_health_tick(&mut self) {
        let now = self.now_ms();
        let actions = self.health.tick(now);
        self.apply_health(actions);
        // Keep the gaps on disk as they grow, so a crash still leaves them in meeting.json.
        let block = self.health.snapshot(now);
        let mut meta = self.ctx.meta.lock();
        if meta.meeting.health != block {
            meta.meeting.health = block;
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json health write failed");
            }
        }
    }

    fn apply_health_pending(&mut self) {
        let actions = self.health.drain();
        if !actions.is_empty() {
            self.apply_health(actions);
        }
    }

    fn apply_health(&mut self, actions: Vec<HealthAction>) {
        for action in actions {
            match action {
                HealthAction::RestartRecogniser(source) => {
                    let source = match source {
                        AudioSource::Mic => Source::Mic,
                        AudioSource::System => Source::System,
                    };
                    self.restart_recogniser(source);
                }
                HealthAction::RestartHelper(HealthStream::Mic) => {
                    tracing::warn!(meeting_id = %self.meeting_id, "health: microphone went quiet; asking for a restart");
                    send_lossy(&self.out, PipelineEvent::RestartStream(StreamKind::Mic));
                }
                // The capture session supervises the snapshots and names helpers itself.
                HealthAction::RestartHelper(_) => {}
                HealthAction::KeepAudioForFallback => {
                    tracing::warn!(meeting_id = %self.meeting_id, "health: live transcription lost; keeping this meeting's audio");
                    self.ctx.meta.lock().keep_audio_for_fallback = true;
                }
                HealthAction::Notify {
                    code,
                    severity,
                    kind,
                } => {
                    tracing::warn!(meeting_id = %self.meeting_id, ?code, ?severity, ?kind, "health notice");
                    if !notice_is_shown(code) {
                        continue;
                    }
                    let (text, recovered) = match kind {
                        NoticeKind::Raised => (code.line().to_owned(), false),
                        NoticeKind::Recovered { lost_ms } => {
                            (mt_core::health::recovered_line(code, lost_ms), true)
                        }
                    };
                    let ev = ipc::HealthNoticeEvent {
                        meeting_id: self.meeting_id.clone(),
                        severity,
                        text,
                        recovered,
                    };
                    events::emit_health_notice(self.ctx.events.as_ref(), &ev);
                    self.ctx.hooks.health_notice(&ev);
                }
                HealthAction::StateChanged(state) => {
                    let status = ipc::HealthStatus {
                        state,
                        headline: self.health.headline().map(str::to_owned),
                    };
                    tracing::info!(meeting_id = %self.meeting_id, ?state, headline = ?status.headline, "health state changed");
                    self.ctx.meta.lock().health_status = Some(status.clone());
                    events::emit_health_changed(
                        self.ctx.events.as_ref(),
                        &ipc::HealthChangedEvent {
                            meeting_id: self.meeting_id.clone(),
                            status,
                        },
                    );
                    self.ctx.hooks.state_changed();
                }
            }
        }
    }

    /// The stream of `source` is open but silent while audio is audible: replace it. Audio since the last
    /// segment (up to a minute) is replayed into the new stream, and audio arriving meanwhile is held, so a
    /// restart that works loses nothing.
    fn restart_recogniser(&mut self, source: Source) {
        let (Some(engine), Some(tx)) = (self.ctx.engine.clone(), self.open_tx.clone()) else {
            return;
        };
        let i = src_idx(source);
        if self.eng_tx.is_none() || self.awaiting_open[i] || self.reopen_inflight[i] {
            return;
        }
        tracing::warn!(meeting_id = %self.meeting_id, ?source, "health: recogniser stalled; restarting its stream");
        if let Some(old) = self.streams[i].take() {
            old.abort();
        }
        self.reopen_at[i] = None;
        let from_ms = self.last_text_end_ms[i];
        let replay: Vec<(u64, Vec<i16>)> = self.recent[i]
            .chunks
            .iter()
            .filter(|(offset, _)| *offset >= from_ms)
            .cloned()
            .collect();
        self.pending[i].clear();
        for (offset, samples) in &replay {
            self.pending[i].push(*offset, samples);
        }
        self.awaiting_open[i] = true;
        let req = SourceStream {
            source,
            source_start_ms: self.pending[i]
                .first_offset_ms()
                .unwrap_or_else(|| self.now_ms()),
            next_seq: self.next_seq(source),
        };
        tokio::spawn(async move {
            let result = engine.open(req).await;
            let msg = OpenResult {
                source,
                initial: true,
                unready: false,
                result,
            };
            if let Err(mpsc::error::SendError(msg)) = tx.send(msg).await
                && let Ok((h, _)) = msg.result
            {
                h.abort();
            }
        });
    }

    fn raise_engine_problem_variant(&mut self, variant: mt_core::problem::ProblemVariant) {
        if self.engine_failed {
            return;
        }
        self.engine_failed = true;
        let now = self.now_ms();
        if variant == mt_core::problem::ProblemVariant::Default {
            // No speech model: there is nothing to fall back to after the call either.
            self.health.set_transcribing(AudioSource::Mic, false, now);
            self.health
                .set_transcribing(AudioSource::System, false, now);
            self.health
                .note(FindingCode::ModelMissing, Severity::Amber, now, None);
        } else {
            self.health.engine_unavailable(now, "speech engine failed");
        }
        let ev = self.ctx.problems.lock().raise_variant(
            ProblemCode::ModelMissing,
            variant,
            Some(self.meeting_id.clone()),
        );
        if let Some(ev) = ev {
            events::emit_problem_raised(self.ctx.events.as_ref(), &ev);
            self.ctx.hooks.problem_raised(&ev, true);
        }
    }

    async fn run(
        mut self,
        mut capture: mpsc::Receiver<CaptureEvent>,
        mut eng_rx: mpsc::Receiver<(u64, EngineEvent)>,
        mut cmd_rx: mpsc::Receiver<PipelineCmd>,
        mut open_rx: mpsc::Receiver<OpenResult>,
    ) {
        let mut partial_tick = tokio::time::interval(Duration::from_millis(100));
        partial_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let level_ms = 1000 / u64::from(crate::consts::LEVELS_HZ.max(1));
        let mut levels_tick = tokio::time::interval(Duration::from_millis(level_ms));
        levels_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut health_tick = tokio::time::interval(Duration::from_millis(health_tick_ms()));
        health_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut capture_open = true;
        let finish_reply = loop {
            tokio::select! {
                ev = capture.recv(), if capture_open => match ev {
                    Some(ev) => {
                        self.on_capture(ev).await;
                        self.apply_health_pending();
                    }
                    None => capture_open = false,
                },
                Some((generation, ev)) = eng_rx.recv() => {
                    self.on_engine(generation, ev);
                    self.apply_health_pending();
                }
                Some(msg) = open_rx.recv() => {
                    self.on_opened(msg);
                    self.apply_health_pending();
                }
                _ = health_tick.tick() => self.on_health_tick(),
                cmd = cmd_rx.recv() => match cmd {
                    Some(PipelineCmd::Finish(reply)) => break Some(reply),
                    Some(PipelineCmd::OpenStream(source)) => {
                        let at = self.now_ms();
                        self.open_stream(source, at).await;
                    }
                    Some(PipelineCmd::Slept(dur)) => {
                        let at = self.now_ms();
                        self.health.slept(at, dur.as_millis() as u64);
                        self.apply_health_pending();
                    }
                    Some(PipelineCmd::Disk { low, full }) => {
                        let at = self.now_ms();
                        self.health.disk(at, low, full);
                        self.apply_health_pending();
                    }
                    Some(PipelineCmd::Rename { key, name, segment_ids, reply }) => {
                        let r = self.rename(&key, &name, &segment_ids);
                        let _ = reply.send(r);
                    }
                    None => break None,
                },
                _ = partial_tick.tick() => {
                    self.on_partial_tick();
                    self.pump_wavs();
                    self.start_due_reopens();
                    self.flush_pending(Source::Mic);
                    self.flush_pending(Source::System);
                }
                _ = levels_tick.tick() => self.on_levels_tick(),
            }
        };
        let stats = self.finish(capture, eng_rx, open_rx).await;
        if let Some(reply) = finish_reply {
            let _ = reply.send(stats);
        }
    }

    async fn finish(
        mut self,
        mut capture: mpsc::Receiver<CaptureEvent>,
        mut eng_rx: mpsc::Receiver<(u64, EngineEvent)>,
        mut open_rx: mpsc::Receiver<OpenResult>,
    ) -> PipelineStats {
        // 1. Whatever the stopped capture still had buffered.
        let drain_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            match tokio::time::timeout_at(drain_deadline, capture.recv()).await {
                Ok(Some(ev)) => self.on_capture(ev).await,
                Ok(None) => break,
                Err(_) => {
                    tracing::warn!(meeting_id = %self.meeting_id, "capture did not close within 5 s; continuing");
                    break;
                }
            }
        }
        // 1b. A short meeting can end while the engine is still starting: wait for it (bounded) so the audio held
        //     meanwhile is still transcribed, then hand everything held to the streams.
        self.drain_pending(&mut eng_rx, &mut open_rx).await;
        // 2. Engine streams: finish in parallel while their remaining finals are consumed.
        self.eng_tx = None;
        self.open_tx = None;
        let finishes: Vec<_> = self
            .streams
            .iter_mut()
            .filter_map(Option::take)
            .map(|h| h.finish())
            .collect();
        let mut all = Box::pin(futures::future::join_all(finishes));
        let hard = tokio::time::sleep(Duration::from_millis(crate::consts::FINISH_HARD_TIMEOUT_MS));
        tokio::pin!(hard);
        let mut finished = false;
        // Once every stream reported its outcome, late events get a short quiet window (the engines close their
        // channels on finish; this only bounds a misbehaving one).
        let quiet = Duration::from_secs(2);
        loop {
            let idle = tokio::time::sleep(if finished {
                quiet
            } else {
                Duration::from_secs(86_400)
            });
            tokio::select! {
                outcomes = &mut all, if !finished => {
                    finished = true;
                    for o in outcomes {
                        self.truncated |= o.truncated;
                    }
                }
                ev = eng_rx.recv() => match ev {
                    Some((generation, ev)) => self.on_engine(generation, ev),
                    None => break,
                },
                _ = idle => break,
                _ = &mut hard => {
                    tracing::warn!(meeting_id = %self.meeting_id, "engine finish hit the hard timeout");
                    self.truncated = true;
                    break;
                }
            }
        }
        while let Ok((generation, ev)) = eng_rx.try_recv() {
            self.on_engine(generation, ev);
        }
        for source in [Source::Mic, Source::System] {
            if let Some(text) = self.limiter.flush(source) {
                self.emit_partial(source, text);
            }
        }
        // 3. WAV headers.
        let mut stats = PipelineStats {
            segments: self.segments,
            truncated: self.truncated,
            ..Default::default()
        };
        // Capture report: close open gaps at the end of the recording and derive the verdict.
        {
            let now = self.now_ms();
            let pending = self.health.drain();
            self.apply_health(pending);
            let monitor = std::mem::replace(
                &mut self.health,
                HealthMonitor::new(Expected::default(), now),
            );
            let mut meta = self.ctx.meta.lock();
            let facts = FinishFacts {
                segments: meta.lines.len() as u32,
                frames: meta.frames.len() as u32,
            };
            meta.meeting.health = monitor.finish(now, facts);
            meta.health_status = None;
            tracing::info!(meeting_id = %self.meeting_id, verdict = ?meta.meeting.health.verdict, summary = ?meta.meeting.health.summary(), "capture report");
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json health write failed");
            }
        }
        // Padding still queued (a resume after a long gap) is written on the blocking pool, not on this task.
        let wavs = (self.wav_system.take(), self.wav_mic.take());
        let finished = tokio::task::spawn_blocking(move || {
            (
                wavs.0.map(AlignedWav::finish),
                wavs.1.map(AlignedWav::finish),
            )
        })
        .await;
        match finished {
            Ok((system, mic)) => {
                for (name, out, r) in [
                    ("system.wav", &mut stats.system_wav_bytes, system),
                    ("mic.wav", &mut stats.mic_wav_bytes, mic),
                ] {
                    if let Some((bytes, r)) = r {
                        *out = bytes;
                        if let Err(e) = r {
                            tracing::error!(error = %e, "{name} finalize failed");
                        }
                    }
                }
            }
            Err(e) => tracing::error!(error = %e, "wav finalize task failed"),
        }
        {
            let mut meta = self.ctx.meta.lock();
            meta.truncated |= self.truncated;
            meta.system_wav_bytes = stats.system_wav_bytes;
            meta.mic_wav_bytes = stats.mic_wav_bytes;
            if let Err(e) = meta.write_meeting_json() {
                tracing::error!(error = %e, "meeting.json write at finish failed");
            }
        }
        tracing::info!(meeting_id = %self.meeting_id, ?stats, "pipeline finished");
        stats
    }

    async fn drain_pending(
        &mut self,
        eng_rx: &mut mpsc::Receiver<(u64, EngineEvent)>,
        open_rx: &mut mpsc::Receiver<OpenResult>,
    ) {
        let deadline = tokio::time::Instant::now()
            + self
                .ctx
                .engine_ready_timeout
                .min(Duration::from_millis(FINISH_ENGINE_WAIT_MS));
        loop {
            for source in [Source::Mic, Source::System] {
                let i = src_idx(source);
                if !self.awaiting_open[i] && self.streams[i].is_none() {
                    // No stream will take it (failed, or waiting for a re-open that will not come now).
                    if self.pending[i].clear() > 0 {
                        self.truncated = true;
                    }
                }
                self.flush_pending(source);
            }
            let waiting = self.awaiting_open.iter().any(|w| *w);
            if !waiting && self.pending.iter().all(PendingPcm::is_empty) {
                return;
            }
            tokio::select! {
                msg = open_rx.recv(), if waiting => match msg {
                    Some(msg) => self.on_opened(msg),
                    None => self.awaiting_open = [false, false],
                },
                Some((generation, ev)) = eng_rx.recv() => self.on_engine(generation, ev),
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
                _ = tokio::time::sleep_until(deadline) => {
                    let dropped: u64 = self.pending.iter_mut().map(PendingPcm::clear).sum();
                    tracing::warn!(meeting_id = %self.meeting_id, dropped_ms = dropped / SAMPLES_PER_MS, "engine never took the buffered audio");
                    if dropped > 0 && self.streams.iter().any(Option::is_some) {
                        self.truncated = true;
                    }
                    self.awaiting_open = [false, false];
                    return;
                }
            }
        }
    }

    async fn on_capture(&mut self, ev: CaptureEvent) {
        if let Some(pe) = forwardable(&ev) {
            send_lossy(&self.out, pe);
        }
        match ev {
            CaptureEvent::Pcm {
                source,
                offset_ms,
                samples,
            } => self.on_pcm(source, offset_ms, &samples),
            CaptureEvent::FrameKept { entry_raw } => self.on_frame(entry_raw).await,
            CaptureEvent::StreamUp(kind) => {
                let now = self.now_ms();
                match kind {
                    StreamKind::Mic => self.health.expect(AudioSource::Mic, now),
                    StreamKind::System => self.health.expect(AudioSource::System, now),
                    StreamKind::Snapshots | StreamKind::Names => {}
                }
                self.health.stream_up(health_stream(kind), now);
                self.set_stream(kind, true)
            }
            CaptureEvent::StreamDown {
                kind,
                reason,
                permanent,
            } => {
                tracing::info!(meeting_id = %self.meeting_id, ?kind, %reason, permanent, "stream down");
                let now = self.now_ms();
                let cause = gap_cause(&reason);
                if permanent {
                    self.health
                        .stream_lost(health_stream(kind), now, cause, &reason);
                    self.set_stream(kind, false);
                } else {
                    self.health
                        .stream_down(health_stream(kind), now, cause, &reason);
                }
            }
            CaptureEvent::Observer(ev) => self.on_observer(ev),
            CaptureEvent::Problem(code) => {
                let ev = self
                    .ctx
                    .problems
                    .lock()
                    .raise(code, Some(self.meeting_id.clone()));
                if let Some(ev) = ev {
                    events::emit_problem_raised(self.ctx.events.as_ref(), &ev);
                    self.ctx.hooks.problem_raised(&ev, true);
                }
            }
            CaptureEvent::ProblemCleared(code) => {
                let ev = self.ctx.problems.lock().clear(code);
                if let Some(ev) = ev {
                    events::emit_problem_cleared(self.ctx.events.as_ref(), &ev);
                    self.ctx.hooks.problem_cleared(code);
                }
            }
            CaptureEvent::Activity(_) | CaptureEvent::ExternalMic(_) => {}
        }
    }

    fn set_stream(&mut self, kind: StreamKind, up: bool) {
        let mut meta = self.ctx.meta.lock();
        match kind {
            StreamKind::Mic => meta.streams.mic = up,
            StreamKind::System => meta.streams.system = up,
            StreamKind::Snapshots => meta.streams.snapshots = up,
            StreamKind::Names => meta.streams.names = up,
        }
        if up {
            let seen = &mut meta.meeting.streams;
            match kind {
                StreamKind::Mic => seen.mic = true,
                StreamKind::System => seen.system = true,
                StreamKind::Snapshots => seen.snapshots = true,
                StreamKind::Names => seen.names = true,
            }
        }
        drop(meta);
        self.ctx.hooks.state_changed();
    }

    /// Continues padding that is still queued (one bounded step per wav).
    fn pump_wavs(&mut self) {
        for source in [Source::System, Source::Mic] {
            let wav = match source {
                Source::System => self.wav_system.as_mut(),
                Source::Mic => self.wav_mic.as_mut(),
            };
            let Some(w) = wav.filter(|w| !w.caught_up()) else {
                continue;
            };
            if let Err(e) = w.pump(WAV_PAD_STEP_SAMPLES) {
                if is_disk_full(&e) {
                    send_lossy(&self.out, PipelineEvent::DiskFull);
                } else {
                    tracing::error!(?source, error = %e, "wav padding failed");
                }
            }
            let bytes = w.data_bytes();
            let mut meta = self.ctx.meta.lock();
            match source {
                Source::System => meta.system_wav_bytes = bytes,
                Source::Mic => meta.mic_wav_bytes = bytes,
            }
        }
    }

    fn on_pcm(&mut self, source: Source, offset_ms: u64, samples: &[i16]) {
        self.health.pcm(
            health_source(source),
            self.ctx.t0.elapsed().as_millis() as u64,
            samples.len() as u64 / SAMPLES_PER_MS,
            pcm_level(samples),
        );
        self.recent[src_idx(source)].push(offset_ms, samples);
        let wav = match source {
            Source::System => self.wav_system.as_mut(),
            Source::Mic => self.wav_mic.as_mut(),
        };
        if let Some(w) = wav {
            if let Err(e) = w.write_at(offset_ms, samples) {
                if is_disk_full(&e) {
                    send_lossy(&self.out, PipelineEvent::DiskFull);
                } else {
                    tracing::error!(?source, error = %e, "wav write failed");
                    self.health
                        .write_failed(offset_ms, &format!("{source:?} audio: {e}"));
                }
            }
            let bytes = w.data_bytes();
            let mut meta = self.ctx.meta.lock();
            match source {
                Source::System => meta.system_wav_bytes = bytes,
                Source::Mic => meta.mic_wav_bytes = bytes,
            }
        }
        let i = src_idx(source);
        if self.awaiting_open[i] || !self.pending[i].is_empty() {
            // The stream is still opening (or catching up): keep the audio, in order, until it can take it.
            let dropped = self.pending[i].push(offset_ms, samples);
            if dropped > 0 {
                if self.pending[i].dropped_samples == dropped {
                    tracing::warn!(meeting_id = %self.meeting_id, ?source, "engine still not open after {} s; dropping the oldest buffered audio", ENGINE_WAIT_BUFFER_MS / 1000);
                }
                self.truncated = true;
                self.ctx.meta.lock().truncated = true;
            }
            if !self.awaiting_open[i] {
                self.flush_pending(source);
            }
            return;
        }
        if self.streams[i].is_some() && self.gates[i].should_send(offset_ms, samples) {
            let failed = self.streams[i]
                .as_mut()
                .map(|h| h.push(offset_ms, samples))
                .and_then(Result::err);
            if let Some(e) = failed {
                match e {
                    mt_transcribe::Error::Backpressure { queued_ms } => {
                        tracing::warn!(?source, queued_ms, "engine backpressure; chunk dropped");
                        self.truncated = true;
                    }
                    other => {
                        tracing::warn!(?source, error = %other, "engine push failed; stream closed");
                        if let Some(h) = self.streams[i].take() {
                            h.abort();
                        }
                        self.truncated = true;
                        self.schedule_reopen(source);
                    }
                }
            }
        }
    }

    async fn on_frame(&mut self, raw: FramesEvent) {
        let FramesEvent::Frame {
            path,
            offset_ms,
            source,
            reason,
            change_score,
            width,
            height,
        } = raw
        else {
            return;
        };
        let Some(dir) = self.dir.clone() else { return };
        let jpg = Utf8PathBuf::from(path);
        let dir2 = dir.clone();
        let jpg2 = jpg.clone();
        let processed =
            match tokio::task::spawn_blocking(move || process_new_frame(&dir2, &jpg2)).await {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!(error = %e, "frame processing task failed");
                    return;
                }
            };
        let (thumb, phash) = match processed {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(%jpg, error = %e, "frame dropped: thumbnail failed");
                return;
            }
        };
        let source_enum = serde_json::from_value(serde_json::Value::String(source))
            .unwrap_or(mt_core::store::frames::FrameSource::Display);
        let reason_enum = serde_json::from_value(serde_json::Value::String(reason))
            .unwrap_or(mt_core::store::frames::FrameReason::Change);
        let is_teams = source_enum == mt_core::store::frames::FrameSource::TeamsWindow;
        let (frame_ipc, frames_snapshot) = {
            let mut meta = self.ctx.meta.lock();
            let entry = FrameEntry {
                offset_ms,
                file: jpg.file_name().unwrap_or_default().to_owned(),
                thumb,
                source: source_enum,
                reason: reason_enum,
                change_score,
                width,
                height,
                window_title: meta.window_title.clone(),
                app: is_teams.then(|| "Microsoft Teams".to_owned()),
                phash: Some(phash),
                ocr_text: None,
                ocr_words: None,
            };
            let idx = meta.frames.upsert(entry);
            if let Err(e) = meta.frames.save_live(&dir) {
                tracing::error!(error = %e, "frames.json write failed");
            }
            meta.meeting.frame_count = meta.frames.len() as u32;
            meta.streams.snapshots = true;
            meta.meeting.streams.snapshots = true;
            let ipc_frames = meta.frames.to_ipc(&dir);
            (ipc_frames.get(idx).cloned(), meta.frames.clone())
        };
        if let Some(index) = &self.ctx.index
            && let Err(e) = index
                .lock()
                .replace_frames(&self.meeting_id, &frames_snapshot)
        {
            tracing::warn!(error = %e, "index: replace_frames failed");
        }
        if let Some(frame) = frame_ipc {
            events::emit_frames_kept(
                self.ctx.events.as_ref(),
                &ipc::FramesKeptEvent {
                    meeting_id: self.meeting_id.clone(),
                    frame,
                },
            );
        }
    }

    fn on_observer(&mut self, ev: mt_capture::observer::ObserverEvent) {
        use mt_capture::observer::ObserverEvent as O;
        match ev {
            O::Windows(w) => {
                if let Some(title) = w.meeting_title() {
                    self.apply_title(&title);
                }
                let presenting = w.is_presenting();
                if self.presenting != Some(presenting) {
                    let first = self.presenting.is_none();
                    self.presenting = Some(presenting);
                    if !(first && !presenting) {
                        let capture = self.ctx.capture.clone();
                        let mode = if presenting {
                            PresentingMode::On
                        } else {
                            PresentingMode::Off
                        };
                        tokio::spawn(async move {
                            if let Some(c) = capture.lock().await.as_mut()
                                && let Err(e) = c.set_presenting(mode).await
                            {
                                tracing::debug!(error = %e, "set_presenting failed");
                            }
                        });
                    }
                }
            }
            O::Roster { participants, .. } => {
                let names: Vec<String> = participants.into_iter().map(|p| p.name).collect();
                let changed = {
                    let mut meta = self.ctx.meta.lock();
                    meta.resolver.record_roster(&names);
                    meta.meeting
                        .add_roster_names(names.iter().map(String::as_str))
                };
                if changed && self.roster_dirty_since.is_none() {
                    self.roster_dirty_since = Some(Instant::now());
                }
            }
            O::ActiveSpeaker {
                name, available, ..
            } => {
                // "Shared content view" and the like are parts of the window, not a person speaking.
                let name = name
                    .as_deref()
                    .and_then(mt_core::store::speakers::clean_participant_name);
                let at = self.now_ms();
                self.ctx
                    .meta
                    .lock()
                    .resolver
                    .record_active_speaker(at, name.clone());
                events::emit_speaker_active(
                    self.ctx.events.as_ref(),
                    &ipc::SpeakerActiveEvent {
                        meeting_id: self.meeting_id.clone(),
                        name,
                        available,
                    },
                );
            }
            O::AxStatus { available, .. } => {
                self.set_stream(StreamKind::Names, available);
                if !available {
                    events::emit_speaker_active(
                        self.ctx.events.as_ref(),
                        &ipc::SpeakerActiveEvent {
                            meeting_id: self.meeting_id.clone(),
                            name: None,
                            available: false,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    fn apply_title(&mut self, title: &str) {
        let summary = {
            let mut meta = self.ctx.meta.lock();
            meta.window_title = Some(title.to_owned());
            if !meta.meeting.apply_observed_title(title) {
                return;
            }
            if let Err(e) = meta.write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json title write failed");
            }
            meta.meeting.to_summary(None)
        };
        self.upsert_index_row();
        events::emit_meeting_updated(self.ctx.events.as_ref(), &summary);
    }

    fn upsert_index_row(&self) {
        let (Some(index), Some(dir)) = (&self.ctx.index, &self.dir) else {
            return;
        };
        let meeting = self.ctx.meta.lock().meeting.clone();
        if let Err(e) = index.lock().upsert_meeting(&meeting, dir, false) {
            tracing::warn!(error = %e, "index: live upsert failed");
        }
    }

    fn on_engine(&mut self, generation: u64, ev: EngineEvent) {
        // Any answer from the live stream of a source (a partial, even an empty one, or a segment) shows the
        // recogniser is working. A replaced stream finishing in the background does not count.
        let alive = match &ev {
            EngineEvent::Partial { source, .. } => Some(*source),
            EngineEvent::Segment(line) => Some(line.source),
            _ => None,
        };
        if let Some(source) = alive.filter(|s| generation == self.stream_gen[src_idx(*s)]) {
            let now = self.now_ms();
            self.health.text(health_source(source), now);
        }
        match ev {
            EngineEvent::Partial { source, text } => {
                let now = self.now_ms();
                if let Some(text) = self.limiter.offer(source, now, text) {
                    self.emit_partial(source, text);
                }
            }
            EngineEvent::Segment(line) => self.on_segment(line),
            EngineEvent::StreamError {
                source,
                error,
                fatal,
            } => {
                tracing::warn!(meeting_id = %self.meeting_id, ?source, %error, fatal, generation, "engine stream error");
                if fatal && generation != self.stream_gen[src_idx(source)] {
                    // A replaced stream (wake, permission re-grant) failing while it finishes in the background.
                    self.truncated = true;
                } else if fatal {
                    if let Some(h) = self.streams[src_idx(source)].take() {
                        h.abort();
                    }
                    self.pending[src_idx(source)].clear();
                    self.truncated = true;
                    self.raise_engine_problem();
                    self.schedule_reopen(source);
                }
            }
            EngineEvent::Drained { source, truncated } => {
                tracing::debug!(?source, truncated, "engine stream drained");
                self.truncated |= truncated;
            }
            EngineEvent::Unavailable { reason } => {
                tracing::warn!(%reason, "engine unavailable");
                self.raise_engine_problem();
            }
        }
    }

    fn emit_partial(&self, source: Source, text: String) {
        let speaker_key = match source {
            Source::Mic => SpeakerKey::me(),
            Source::System => {
                let meta = self.ctx.meta.lock();
                meta.resolver
                    .name_at(self.now_ms())
                    .and_then(|n| meta.existing_key_for(n))
                    .unwrap_or_else(SpeakerKey::unresolved)
            }
        };
        events::emit_transcript_partial(
            self.ctx.events.as_ref(),
            &ipc::TranscriptPartialEvent {
                meeting_id: self.meeting_id.clone(),
                partial: ipc::Partial {
                    source,
                    speaker_key,
                    text,
                },
            },
        );
    }

    fn on_segment(&mut self, mut line: TranscriptLine) {
        if line.text.trim().is_empty() {
            return;
        }
        let new_speaker = {
            let mut meta = self.ctx.meta.lock();
            let before = meta.speakers.records().len();
            let LiveMeta {
                resolver, speakers, ..
            } = &mut *meta;
            resolver.resolve(&mut line, speakers);
            meta.lines.push(line.clone());
            meta.last_segment_end_ms = meta.last_segment_end_ms.max(line.end_ms());
            let i = src_idx(line.source);
            self.last_text_end_ms[i] = self.last_text_end_ms[i].max(line.end_ms());
            meta.truncated |= line.truncated;
            meta.speakers.records().len() != before
        };
        if let Some(w) = self.writer.as_mut()
            && let Err(e) = w.append(&line)
        {
            if is_disk_full(&e) {
                send_lossy(&self.out, PipelineEvent::DiskFull);
            } else {
                self.health
                    .write_failed(line.offset_ms, &format!("transcript: {e}"));
            }
            tracing::error!(segment = %line.id, error = %e, "transcript append failed");
        }
        if new_speaker && let Err(e) = self.ctx.meta.lock().write_meeting_json() {
            tracing::warn!(error = %e, "meeting.json speaker write failed");
        }
        if let Some(index) = &self.ctx.index {
            let name = line.speaker.clone().unwrap_or_default();
            if let Err(e) = index.lock().append_segment(&self.meeting_id, &line, &name) {
                tracing::warn!(error = %e, "index: append_segment failed");
            }
        }
        self.segments += 1;
        events::emit_feed_segment(self.ctx.events.as_ref(), &self.meeting_id, &line);
        events::emit_transcript_segment(
            self.ctx.events.as_ref(),
            &ipc::TranscriptSegmentEvent {
                meeting_id: self.meeting_id.clone(),
                segment: line.to_ipc(),
            },
        );
    }

    fn on_partial_tick(&mut self) {
        let now = self.now_ms();
        for source in [Source::Mic, Source::System] {
            if let Some(text) = self.limiter.poll(source, now) {
                self.emit_partial(source, text);
            }
        }
        if let Some(since) = self.roster_dirty_since
            && since.elapsed() >= Duration::from_millis(ROSTER_DEBOUNCE_MS)
        {
            self.roster_dirty_since = None;
            if let Err(e) = self.ctx.meta.lock().write_meeting_json() {
                tracing::warn!(error = %e, "meeting.json roster write failed");
            }
        }
    }

    fn on_levels_tick(&mut self) {
        if self.ctx.levels_subscribers.load(Ordering::Relaxed) == 0 {
            return;
        }
        let Some(levels) = &self.ctx.levels else {
            return;
        };
        let sample = levels.lock().sample();
        events::emit_recording_levels(self.ctx.events.as_ref(), &sample);
    }

    fn rename(
        &mut self,
        key: &SpeakerKey,
        name: &str,
        segment_ids: &[SegmentId],
    ) -> crate::Result<(Vec<ipc::Speaker>, Vec<ipc::Relabel>)> {
        let mut meta = self.ctx.meta.lock();
        let mut relabels = Vec::new();
        if segment_ids.is_empty() {
            let (surviving, removed) = meta.speakers.rename(key, name)?;
            if let Some(removed) = removed {
                for l in meta.lines.iter_mut().filter(|l| l.speaker_key == removed) {
                    l.speaker_key = surviving.clone();
                    l.speaker_source = ipc::SpeakerSource::User;
                    relabels.push(ipc::Relabel {
                        segment_id: l.id.clone(),
                        speaker_key: surviving.clone(),
                    });
                }
            }
        } else {
            if let Some(missing) = segment_ids
                .iter()
                .find(|s| !meta.lines.iter().any(|l| &l.id == *s))
            {
                return Err(mt_core::Error::InvalidId(missing.to_string()).into());
            }
            let target = meta.speakers.key_for_user_name(name)?;
            let mut vacated = Vec::new();
            for l in meta
                .lines
                .iter_mut()
                .filter(|l| segment_ids.contains(&l.id) && l.speaker_key != target)
            {
                vacated.push(l.speaker_key.clone());
                l.speaker_key = target.clone();
                l.speaker_source = ipc::SpeakerSource::User;
                relabels.push(ipc::Relabel {
                    segment_id: l.id.clone(),
                    speaker_key: target.clone(),
                });
            }
            let stats = SpeakerStats::from_lines(&meta.lines);
            for k in vacated {
                meta.speakers.remove_unused(&k, &stats);
            }
        }
        let LiveMeta {
            lines, speakers, ..
        } = &mut *meta;
        for l in lines.iter_mut() {
            l.speaker = Some(speakers.display_name(&l.speaker_key));
        }
        if let Some(dir) = self.dir.clone() {
            // The writer appends to the inode it opened: reopen it after the atomic rewrite.
            self.writer = None;
            rewrite_transcript(&dir, &meta.lines)?;
            self.writer = Some(TranscriptWriter::open(&dir)?);
            meta.write_meeting_json()?;
            if let Some(index) = &self.ctx.index {
                index
                    .lock()
                    .replace_segments(&self.meeting_id, &meta.lines, &meta.speakers)?;
            }
        }
        Ok((meta.speakers_ipc(), relabels))
    }
}

/// Last-value-wins rate limiter for `transcript://partial` (10 Hz per source).
pub struct PartialLimiter {
    min_interval_ms: u64,
    last_emit_ms: [Option<u64>; 2],
    pending: [Option<String>; 2],
}

impl PartialLimiter {
    pub fn new(max_hz: u32) -> Self {
        Self {
            min_interval_ms: 1000 / max_hz.max(1) as u64,
            last_emit_ms: [None, None],
            pending: [None, None],
        }
    }

    /// Returns the text to emit now, if any.
    pub fn offer(
        &mut self,
        source: mt_core::ipc::Source,
        now_ms: u64,
        text: String,
    ) -> Option<String> {
        let i = src_idx(source);
        if self.due(i, now_ms) {
            self.last_emit_ms[i] = Some(now_ms);
            self.pending[i] = None;
            Some(text)
        } else {
            self.pending[i] = Some(text);
            None
        }
    }

    /// Flushes a pending value whose interval has elapsed.
    pub fn poll(&mut self, source: mt_core::ipc::Source, now_ms: u64) -> Option<String> {
        let i = src_idx(source);
        if self.pending[i].is_some() && self.due(i, now_ms) {
            self.last_emit_ms[i] = Some(now_ms);
            self.pending[i].take()
        } else {
            None
        }
    }

    /// Takes a pending value regardless of the interval (stream end).
    pub fn flush(&mut self, source: mt_core::ipc::Source) -> Option<String> {
        self.pending[src_idx(source)].take()
    }

    fn due(&self, i: usize, now_ms: u64) -> bool {
        self.last_emit_ms[i].is_none_or(|t| now_ms.saturating_sub(t) >= self.min_interval_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_pcm_keeps_order_and_drops_the_oldest_past_its_cap() {
        let mut p = PendingPcm::new(3 * 1_600);
        for i in 0..3 {
            assert_eq!(p.push(i * 100, &[1; 1_600]), 0);
        }
        assert_eq!(p.first_offset_ms(), Some(0));
        assert_eq!(p.push(300, &[1; 1_600]), 1_600, "the oldest chunk goes");
        assert_eq!(p.first_offset_ms(), Some(100));
        assert_eq!(p.samples, 3 * 1_600);
        assert_eq!(p.dropped_samples, 1_600);
        let offsets: Vec<u64> = p.chunks.iter().map(|c| c.0).collect();
        assert_eq!(offsets, vec![100, 200, 300]);
        p.pop_front();
        assert_eq!(p.samples, 2 * 1_600);
        assert_eq!(p.clear(), 2 * 1_600);
        assert!(p.is_empty());
        assert_eq!(p.samples, 0);
    }

    #[test]
    fn partial_limiter_last_value_wins() {
        let mut l = PartialLimiter::new(10);
        assert_eq!(l.offer(Source::Mic, 0, "a".into()).as_deref(), Some("a"));
        assert_eq!(l.offer(Source::Mic, 30, "ab".into()), None);
        assert_eq!(l.offer(Source::Mic, 60, "abc".into()), None);
        // Independent per source.
        assert_eq!(
            l.offer(Source::System, 60, "x".into()).as_deref(),
            Some("x")
        );
        assert_eq!(l.poll(Source::Mic, 90), None, "interval not elapsed");
        assert_eq!(l.poll(Source::Mic, 100).as_deref(), Some("abc"));
        assert_eq!(l.poll(Source::Mic, 300), None, "nothing pending");
        assert_eq!(l.offer(Source::Mic, 150, "d".into()), None);
        assert_eq!(l.flush(Source::Mic).as_deref(), Some("d"));
        assert_eq!(l.flush(Source::Mic), None);
    }

    #[test]
    fn partial_limiter_zero_hz_is_clamped() {
        let mut l = PartialLimiter::new(0);
        assert!(l.offer(Source::Mic, 0, "a".into()).is_some());
        assert!(l.offer(Source::Mic, 999, "b".into()).is_none());
        assert!(l.poll(Source::Mic, 1000).is_some());
    }

    #[test]
    fn aligned_wav_pads_gaps_and_carries_over() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = Utf8PathBuf::from_path_buf(tmp.path().join("system.wav")).expect("utf8");
        let mut w = AlignedWav::open(&path).expect("open");
        w.write_at(0, &[1; 1600]).expect("w");
        // 1 s gap: padded with silence.
        w.write_at(1_100, &[2; 1600]).expect("w");
        assert_eq!(w.samples, 1_100 * 16 + 1600);
        // Small jitter is not padded.
        w.write_at(1_250, &[3; 1600]).expect("w");
        assert_eq!(w.samples, 1_100 * 16 + 3200);
        w.finalize().expect("finalize");
        let samples = read_wav_samples(&path).expect("read");
        assert_eq!(samples.len() as u64, 1_100 * 16 + 3200);
        assert_eq!(samples[0], 1);
        assert_eq!(samples[1600], 0);
        assert_eq!(samples[1_100 * 16], 2);
        // Resume: the old samples are kept and the clock continues.
        let mut w = AlignedWav::open(&path).expect("reopen");
        assert_eq!(w.samples, 1_100 * 16 + 3200);
        w.write_at(5_000, &[4; 160]).expect("w");
        w.finalize().expect("finalize");
        let samples = read_wav_samples(&path).expect("read");
        assert_eq!(samples.len(), 5_000 * 16 + 160);
        assert_eq!(samples[5_000 * 16], 4);
    }

    /// A resume whose wav was deleted after processing starts hours into the meeting: the silence before it is
    /// written in bounded steps, not in the call that places the first chunk.
    #[test]
    fn aligned_wav_pads_a_long_gap_in_steps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = Utf8PathBuf::from_path_buf(tmp.path().join("system.wav")).expect("utf8");
        let mut w = AlignedWav::open(&path).expect("open");
        // 10 minutes into the meeting (hours in the real case; kept small for the test's disk).
        let gap_ms = 600_000;
        w.write_at(gap_ms, &[5; 1600]).expect("w");
        assert_eq!(
            w.samples,
            gap_ms * 16 + 1600,
            "the clock position is known at once"
        );
        assert_eq!(
            w.data_bytes(),
            WAV_PAD_STEP_SAMPLES * 2,
            "only one padding step was written"
        );
        assert!(!w.caught_up());
        // More audio queues behind the padding, in order.
        w.write_at(gap_ms + 100, &[6; 1600]).expect("w");
        assert_eq!(w.data_bytes(), 2 * WAV_PAD_STEP_SAMPLES * 2);
        let mut steps = 2;
        while !w.caught_up() {
            w.pump(WAV_PAD_STEP_SAMPLES).expect("pump");
            steps += 1;
            assert!(steps < 100, "padding never finished");
        }
        assert_eq!(w.data_bytes(), (gap_ms * 16 + 3200) * 2);
        w.finalize().expect("finalize");
        let samples = read_wav_samples(&path).expect("read");
        assert_eq!(samples.len() as u64, gap_ms * 16 + 3200);
        let at = (gap_ms * 16) as usize;
        assert!(samples[..at].iter().all(|s| *s == 0));
        assert_eq!(samples[at], 5);
        assert_eq!(samples[at + 1600], 6);
    }

    /// `finish` writes whatever padding is still queued (the pipeline runs it on the blocking pool).
    #[test]
    fn aligned_wav_finish_writes_the_queued_padding() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = Utf8PathBuf::from_path_buf(tmp.path().join("mic.wav")).expect("utf8");
        let mut w = AlignedWav::open(&path).expect("open");
        w.write_at(120_000, &[7; 160]).expect("w");
        assert!(!w.caught_up());
        let (bytes, r) = w.finish();
        r.expect("finish");
        assert_eq!(bytes, (120_000 * 16 + 160) * 2);
        let samples = read_wav_samples(&path).expect("read");
        assert_eq!(samples[120_000 * 16], 7);
    }

    #[test]
    fn forwarder_reports_activity_and_permanent_loss() {
        let ev = CaptureEvent::StreamDown {
            kind: StreamKind::System,
            reason: "x".into(),
            permanent: true,
        };
        assert!(matches!(
            forwardable(&ev),
            Some(PipelineEvent::StreamLost(Source::System))
        ));
        let ev = CaptureEvent::StreamDown {
            kind: StreamKind::System,
            reason: "x".into(),
            permanent: false,
        };
        assert!(forwardable(&ev).is_none());
        let ev = CaptureEvent::Activity(mt_capture::activity::Activity {
            mic_active: true,
            system_active: false,
        });
        assert!(matches!(forwardable(&ev), Some(PipelineEvent::Activity(_))));
    }
}
