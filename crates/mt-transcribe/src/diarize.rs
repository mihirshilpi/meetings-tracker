//! Speaker diarization via `sherpa-onnx-diarize` (BACKEND-SPEC 1.3.6).
//!
//! Runs once per meeting on `audio/system.wav` (16 kHz mono PCM16, written during the meeting by
//! `mt_core::audio::WavWriter16k`; its header is repaired first in case the writer never finalised). The binary is
//! spawned through the generic supervisor; stdout lines `start -- end speaker_NN` become [`Cluster`]s, stderr
//! `progress NN%` lines become throttled progress values in `0..=1`.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use camino::Utf8Path;
use mt_capture::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};
use mt_core::paths::{ModelPaths, SIDECAR_SHERPA_DIARIZE, SidecarPaths};
use regex::Regex;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::accumulator::secs_to_ms;
use crate::constants::{
    DIARIZE_MIN_AUDIO_S, DIARIZE_MIN_OFF_S, DIARIZE_MIN_ON_S, DIARIZE_PROGRESS_HZ,
    DIARIZE_STDERR_TAIL_BYTES, DIARIZE_STOP_GRACE_MS, DIARIZE_THRESHOLD,
};
use crate::{Error, Result};

/// Inputs of one diarization run.
#[derive(Clone, Debug)]
pub struct DiarizeConfig {
    /// Where the pyannote + CAM++ models are.
    pub models: ModelPaths,
    /// Where `sherpa-onnx-diarize` is.
    pub sidecars: SidecarPaths,
    /// -1
    pub num_clusters: i32,
    /// 0.55
    pub threshold: f32,
    /// 0.2
    pub min_on: f32,
    /// 0.5
    pub min_off: f32,
}

impl DiarizeConfig {
    /// The 4.1 defaults (`-1` clusters, threshold 0.55, min-on 0.2 s, min-off 0.5 s).
    pub fn new(models: ModelPaths, sidecars: SidecarPaths) -> Self {
        Self {
            models,
            sidecars,
            num_clusters: -1,
            threshold: DIARIZE_THRESHOLD,
            min_on: DIARIZE_MIN_ON_S,
            min_off: DIARIZE_MIN_OFF_S,
        }
    }
}

/// One diarized span.
#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    /// Meeting-relative start (the wav starts at offset 0).
    pub start_ms: u64,
    /// Meeting-relative end.
    pub end_ms: u64,
    /// speaker_00
    pub speaker: String,
}

impl Cluster {
    /// `end_ms - start_ms`.
    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// Result of [`Diarizer::run`].
#[derive(Clone, Debug)]
pub struct DiarizeOutcome {
    /// Empty on non-zero exit, timeout or a too-short recording.
    pub clusters: Vec<Cluster>,
    /// Exit code; `-signal` when killed by a signal, `-1` when unknown or timed out.
    pub exit_code: i32,
    /// Wall time.
    pub elapsed: Duration,
    /// Last 500 bytes of stderr (for `meeting.json.notes` on failure).
    pub stderr_tail: String,
    /// The run was killed by the timeout.
    pub timed_out: bool,
}

/// Runs `sherpa-onnx-diarize`.
pub struct Diarizer {
    cfg: DiarizeConfig,
    timeout_override: Option<Duration>,
}

static LINE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$")
        .map_err(|e| tracing::error!(error = %e, "diarize: line regex failed to compile"))
        .ok()
});

static PROGRESS_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)progress[:\s]+(\d+(?:\.\d+)?)\s*%")
        .map_err(|e| tracing::error!(error = %e, "diarize: progress regex failed to compile"))
        .ok()
});

impl Diarizer {
    /// A diarizer for `cfg`; nothing is checked until `available`/`run`.
    pub fn new(cfg: DiarizeConfig) -> Self {
        Self {
            cfg,
            timeout_override: None,
        }
    }

    /// Replaces the `max(60 min, 2 s × audio_s + 60 s)` timeout (tests and tools; the app keeps the default).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout_override = Some(timeout);
        self
    }

    /// Binary + two models present.
    pub fn available(&self) -> bool {
        self.cfg.sidecars.resolve(SIDECAR_SHERPA_DIARIZE).is_ok()
            && self.cfg.models.speaker_models_installed()
    }

    /// wav must be 16 kHz mono PCM16. Timeout = max(60 min, 2 s per audio second + 60 s). Non-zero exit -> empty
    /// clusters (not an error). Progress (stderr "progress NN%") is reported <= 2 Hz.
    ///
    /// Errors: the wav is missing or not 16 kHz mono PCM16, the binary or models are missing
    /// (`Error::Diarize`), or `cancel` fired (`Error::Cancelled`). A recording shorter than `DIARIZE_MIN_AUDIO_S`
    /// is not run at all and yields empty clusters with exit code 0.
    pub async fn run(
        &self,
        wav: &Utf8Path,
        progress: mpsc::Sender<f32>,
        cancel: CancellationToken,
    ) -> Result<DiarizeOutcome> {
        let started = Instant::now();
        let audio_s = prepare_wav(wav)?;
        if audio_s < DIARIZE_MIN_AUDIO_S {
            tracing::info!(%wav, audio_s, "diarize: recording too short; skipped");
            return Ok(DiarizeOutcome {
                clusters: Vec::new(),
                exit_code: 0,
                elapsed: started.elapsed(),
                stderr_tail: format!(
                    "skipped: {audio_s} s of audio is below the {DIARIZE_MIN_AUDIO_S} s minimum"
                ),
                timed_out: false,
            });
        }
        if !self.cfg.models.speaker_models_installed() {
            return Err(Error::Diarize(format!(
                "speaker models missing ({} / {})",
                self.cfg.models.pyannote(),
                self.cfg.models.campplus()
            )));
        }
        let timeout = self
            .timeout_override
            .unwrap_or_else(|| Self::timeout_for(audio_s));
        let protocol = DiarizeProtocol {
            cfg: self.cfg.clone(),
            wav: wav.to_string(),
            timeout,
        };
        tracing::info!(%wav, audio_s, timeout_s = timeout.as_secs(), "diarize: start");
        let (sup, mut events) = Supervisor::spawn(self.cfg.sidecars.clone(), protocol);
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        let mut clusters = Vec::new();
        let mut tail = TailBuffer::default();
        let mut throttle = ProgressThrottle::new();
        let mut exit: Option<(Option<i32>, Option<i32>)> = None;
        let mut gave_up: Option<String> = None;
        let mut timed_out = false;
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    tracing::info!(%wav, "diarize: cancelled; stopping");
                    if let Err(e) = sup.stop().await {
                        tracing::warn!(error = %e, "diarize: stop after cancel failed");
                    }
                    return Err(Error::Cancelled);
                }
                () = &mut deadline => {
                    tracing::warn!(%wav, timeout_s = timeout.as_secs(), "diarize: timed out; stopping");
                    timed_out = true;
                    break;
                }
                ev = events.recv() => match ev {
                    None => break,
                    Some(SupervisorEvent::Event(DiarizeLine::Segment(c))) => clusters.push(c),
                    Some(SupervisorEvent::Event(DiarizeLine::Progress(p))) => {
                        if let Some(v) = throttle.offer(p) {
                            let _ = progress.try_send(v);
                        }
                    }
                    Some(SupervisorEvent::Event(DiarizeLine::Log(l))) => tail.push(&l),
                    Some(SupervisorEvent::Exited { code, signal, .. }) => {
                        exit = Some((code, signal));
                        break;
                    }
                    Some(SupervisorEvent::GaveUp { reason }) => {
                        gave_up = Some(reason);
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
        if let Err(e) = sup.stop().await {
            tracing::debug!(error = %e, "diarize: supervisor stop reported an error");
        }
        let elapsed = started.elapsed();
        if timed_out {
            return Ok(DiarizeOutcome {
                clusters: Vec::new(),
                exit_code: -1,
                elapsed,
                stderr_tail: tail.text(),
                timed_out: true,
            });
        }
        let Some((code, signal)) = exit else {
            let reason = gave_up.unwrap_or_else(|| "diarizer ended without an exit status".into());
            tracing::error!(%wav, %reason, "diarize: could not run");
            return Err(Error::Diarize(reason));
        };
        let exit_code = code.or(signal.map(|s| -s)).unwrap_or(-1);
        let stderr_tail = tail.text();
        if exit_code != 0 {
            tracing::warn!(%wav, exit_code, %stderr_tail, "diarize: non-zero exit; no clusters");
            return Ok(DiarizeOutcome {
                clusters: Vec::new(),
                exit_code,
                elapsed,
                stderr_tail,
                timed_out: false,
            });
        }
        clusters.sort_by_key(|c| (c.start_ms, c.end_ms));
        let _ = progress.try_send(1.0);
        tracing::info!(
            %wav,
            clusters = clusters.len(),
            speakers = distinct_speakers(&clusters),
            elapsed_ms = elapsed.as_millis() as u64,
            "diarize: done"
        );
        Ok(DiarizeOutcome {
            clusters,
            exit_code,
            elapsed,
            stderr_tail,
            timed_out: false,
        })
    }

    /// `^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$` per trimmed line.
    ///
    /// Other lines (config dump, `Started`, blank) are ignored, as are spans whose end precedes their start.
    pub fn parse_stdout(s: &str) -> Vec<Cluster> {
        s.lines().filter_map(parse_line).collect()
    }

    /// `max(60 min, 2 s × audio_s + 60 s)`.
    pub fn timeout_for(audio_s: u64) -> Duration {
        Duration::from_secs(audio_s.saturating_mul(2).saturating_add(60).max(60 * 60))
    }
}

/// One diarizer line.
#[derive(Debug, Clone, PartialEq)]
pub enum DiarizeLine {
    /// A `start -- end speaker_NN` line.
    Segment(Cluster),
    /// `progress NN%` as `0..=1`.
    Progress(f32),
    /// Anything else.
    Log(String),
}

fn parse_line(line: &str) -> Option<Cluster> {
    let re = LINE_RE.as_ref()?;
    let caps = re.captures(line.trim())?;
    let start: f64 = caps.get(1)?.as_str().parse().ok()?;
    let end: f64 = caps.get(2)?.as_str().parse().ok()?;
    if end < start {
        return None;
    }
    Some(Cluster {
        start_ms: secs_to_ms(start),
        end_ms: secs_to_ms(end),
        speaker: caps.get(3)?.as_str().to_owned(),
    })
}

fn parse_progress(line: &str) -> Option<f32> {
    let re = PROGRESS_RE.as_ref()?;
    let caps = re.captures(line)?;
    let pct: f32 = caps.get(1)?.as_str().parse().ok()?;
    Some((pct / 100.0).clamp(0.0, 1.0))
}

fn distinct_speakers(c: &[Cluster]) -> usize {
    let mut s: Vec<&str> = c.iter().map(|c| c.speaker.as_str()).collect();
    s.sort_unstable();
    s.dedup();
    s.len()
}

/// Validates (and repairs the header of) the input wav; returns its length in whole seconds.
fn prepare_wav(wav: &Utf8Path) -> Result<u64> {
    if !wav.is_file() {
        return Err(Error::Diarize(format!("{wav} does not exist")));
    }
    // Idempotent: patches the RIFF/data sizes from the file length when the writer never finalised.
    mt_core::store::journal::repair_wav_header(wav)?;
    let reader = hound::WavReader::open(wav).map_err(|e| Error::Diarize(format!("{wav}: {e}")))?;
    let spec = reader.spec();
    if spec.sample_rate != 16_000 || spec.channels != 1 || spec.bits_per_sample != 16 {
        return Err(Error::Diarize(format!(
            "{wav}: expected 16 kHz mono PCM16, found {} Hz, {} ch, {} bit",
            spec.sample_rate, spec.channels, spec.bits_per_sample
        )));
    }
    Ok(u64::from(reader.duration()) / 16_000)
}

/// Keeps the last `DIARIZE_STDERR_TAIL_BYTES` of log output.
#[derive(Default)]
struct TailBuffer {
    lines: VecDeque<String>,
    bytes: usize,
}

impl TailBuffer {
    fn push(&mut self, line: &str) {
        self.bytes += line.len() + 1;
        self.lines.push_back(line.to_owned());
        while self.bytes > DIARIZE_STDERR_TAIL_BYTES && self.lines.len() > 1 {
            if let Some(l) = self.lines.pop_front() {
                self.bytes -= l.len() + 1;
            }
        }
    }

    fn text(&self) -> String {
        let joined = self.lines.iter().cloned().collect::<Vec<_>>().join("\n");
        if joined.len() <= DIARIZE_STDERR_TAIL_BYTES {
            return joined;
        }
        let mut start = joined.len() - DIARIZE_STDERR_TAIL_BYTES;
        while !joined.is_char_boundary(start) {
            start += 1;
        }
        joined[start..].to_owned()
    }
}

/// Lets progress through at most `DIARIZE_PROGRESS_HZ` times per second (and never backwards).
struct ProgressThrottle {
    last: Option<Instant>,
    last_value: f32,
}

impl ProgressThrottle {
    fn new() -> Self {
        Self {
            last: None,
            last_value: 0.0,
        }
    }

    fn offer(&mut self, v: f32) -> Option<f32> {
        self.offer_at(v, Instant::now())
    }

    fn offer_at(&mut self, v: f32, now: Instant) -> Option<f32> {
        let min_gap = Duration::from_millis(1_000 / u64::from(DIARIZE_PROGRESS_HZ.max(1)));
        if v < self.last_value {
            return None;
        }
        if self.last.is_some_and(|t| now.duration_since(t) < min_gap) {
            return None;
        }
        self.last = Some(now);
        self.last_value = v;
        Some(v)
    }
}

/// Supervisor protocol of one diarizer run.
struct DiarizeProtocol {
    cfg: DiarizeConfig,
    wav: String,
    timeout: Duration,
}

impl SidecarProtocol for DiarizeProtocol {
    const NAME: &'static str = SIDECAR_SHERPA_DIARIZE;
    type Event = DiarizeLine;

    /// BACKEND-SPEC 6.2.
    fn argv(&self) -> Vec<OsString> {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let threads = ((threads * 3) / 4).clamp(1, 4);
        [
            format!(
                "--segmentation.pyannote-model={}",
                self.cfg.models.pyannote()
            ),
            format!("--embedding.model={}", self.cfg.models.campplus()),
            format!("--clustering.num-clusters={}", self.cfg.num_clusters),
            format!("--clustering.cluster-threshold={}", self.cfg.threshold),
            format!("--min-duration-on={}", self.cfg.min_on),
            format!("--min-duration-off={}", self.cfg.min_off),
            // The diarization binary has no global `--num-threads` (the ASR servers do): it exits 255 with
            // "Invalid option --num-threads=4", which failed diarization after every real meeting.
            format!("--segmentation.num-threads={threads}"),
            format!("--embedding.num-threads={threads}"),
            self.wav.clone(),
        ]
        .into_iter()
        .map(OsString::from)
        .collect()
    }
    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![(
            "DYLD_LIBRARY_PATH".into(),
            self.cfg.sidecars.dylib_dir().into_string().into(),
        )]
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Null
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Lines
    }
    fn parse_stderr(&mut self, line: &str) -> Option<DiarizeLine> {
        let t = line.trim();
        if t.is_empty() {
            return None;
        }
        Some(match parse_progress(t) {
            Some(p) => DiarizeLine::Progress(p),
            None => DiarizeLine::Log(t.to_owned()),
        })
    }
    fn parse_stdout(&mut self, line: &str) -> Option<DiarizeLine> {
        let t = line.trim();
        if t.is_empty() {
            return None;
        }
        Some(match parse_line(t) {
            Some(c) => DiarizeLine::Segment(c),
            None => DiarizeLine::Log(t.to_owned()),
        })
    }
    /// Any output means the process is up; the run's own deadline is enforced by `Diarizer::run`.
    fn readiness(&self, _ev: &DiarizeLine) -> Readiness {
        Readiness::Ready
    }
    fn ready_timeout(&self) -> Duration {
        self.timeout.saturating_add(Duration::from_secs(60))
    }
    fn restart(&self) -> RestartPolicy {
        RestartPolicy::NEVER
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::SigTerm {
            grace: Duration::from_millis(DIARIZE_STOP_GRACE_MS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reference_lines_and_ignores_noise() {
        let out = "OfflineSpeakerDiarizationConfig(...)\nStarted\n0.031 -- 1.985 speaker_00\n  2.012 -- 5.489 speaker_01 \n\
                   5.600 -- 7.344 speaker_00\nbad -- line speaker_x\n9 -- 8 speaker_02\n10 -- 12 speaker_02\n";
        let c = Diarizer::parse_stdout(out);
        assert_eq!(c.len(), 4);
        assert_eq!(
            c[0],
            Cluster {
                start_ms: 31,
                end_ms: 1_985,
                speaker: "speaker_00".into()
            }
        );
        assert_eq!(c[1].speaker, "speaker_01");
        assert_eq!(c[3].start_ms, 10_000);
        assert_eq!(c[3].duration_ms(), 2_000);
    }

    /// Every `--name=` we pass must be an option `sherpa-onnx-offline-speaker-diarization` 1.13 has. The list is
    /// its `--help` output; `--num-threads` (an ASR-server flag) is not in it and made every real run exit 255.
    #[test]
    fn argv_uses_only_options_the_real_binary_has() {
        const KNOWN: [&str; 15] = [
            "--min-duration-on",
            "--min-duration-off",
            "--clustering.cluster-threshold",
            "--clustering.num-clusters",
            "--clustering.compute-confidence",
            "--embedding.model",
            "--embedding.provider",
            "--embedding.debug",
            "--embedding.num-threads",
            "--segmentation.pyannote-model",
            "--segmentation.pyannote-window-shift-ratio",
            "--segmentation.provider",
            "--segmentation.debug",
            "--segmentation.num-threads",
            "--print-args",
        ];
        let root = camino::Utf8Path::new("/r");
        let p = DiarizeProtocol {
            cfg: DiarizeConfig::new(
                mt_core::paths::AppPaths::for_root(root).model_paths(),
                SidecarPaths::discover_with(root, None),
            ),
            wav: "/r/system.wav".into(),
            timeout: Duration::from_secs(1),
        };
        let argv: Vec<String> = p
            .argv()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        for arg in argv.iter().filter(|a| a.starts_with("--")) {
            let name = arg.split('=').next().unwrap_or(arg);
            assert!(KNOWN.contains(&name), "unknown diarizer option {arg}");
        }
        assert!(
            argv.iter()
                .any(|a| a.starts_with("--segmentation.num-threads="))
        );
        assert!(
            argv.iter()
                .any(|a| a.starts_with("--embedding.num-threads="))
        );
        assert_eq!(argv.last().map(String::as_str), Some("/r/system.wav"));
    }

    #[test]
    fn timeout_floor_and_growth() {
        assert_eq!(Diarizer::timeout_for(0), Duration::from_secs(3_600));
        assert_eq!(Diarizer::timeout_for(600), Duration::from_secs(3_600));
        assert_eq!(Diarizer::timeout_for(3_600), Duration::from_secs(7_260));
    }

    #[test]
    fn progress_parsing() {
        assert_eq!(parse_progress("progress 12%"), Some(0.12));
        assert_eq!(parse_progress("Progress: 50.5 %"), Some(0.505));
        assert_eq!(parse_progress("progress 140%"), Some(1.0));
        assert_eq!(parse_progress("loading"), None);
    }

    #[test]
    fn progress_throttle_is_at_most_2_hz_and_monotonic() {
        let mut t = ProgressThrottle::new();
        let t0 = Instant::now();
        assert_eq!(t.offer_at(0.1, t0), Some(0.1));
        assert_eq!(t.offer_at(0.2, t0 + Duration::from_millis(100)), None);
        assert_eq!(t.offer_at(0.3, t0 + Duration::from_millis(499)), None);
        assert_eq!(t.offer_at(0.4, t0 + Duration::from_millis(500)), Some(0.4));
        assert_eq!(t.offer_at(0.3, t0 + Duration::from_millis(2_000)), None);
    }

    #[test]
    fn tail_keeps_last_500_bytes() {
        let mut t = TailBuffer::default();
        for i in 0..200 {
            t.push(&format!("line number {i}"));
        }
        let s = t.text();
        assert!(s.len() <= DIARIZE_STDERR_TAIL_BYTES);
        assert!(s.ends_with("line number 199"));
    }
}
