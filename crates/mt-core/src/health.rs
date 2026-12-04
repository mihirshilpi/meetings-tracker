//! Capture health: the monitor that watches a live recording, and the `health` block of `meeting.json`.
//!
//! The monitor is a pure state machine. It owns no timers, processes or I/O: the recording pipeline feeds it facts
//! (`pcm`, `text`, `helper_exited`, ...) and calls [`HealthMonitor::tick`] every [`TICK_MS`]. The monitor answers
//! with [`HealthAction`]s for the pipeline to carry out (restart a recogniser stream, restart a helper, show a
//! notice). All times are meeting offsets in milliseconds, so gaps can be shown in place in the transcript.
//!
//! Rule of thumb for severities: silence alone is never red. Red means audio or transcript is being lost and the
//! user has to act; amber means degraded, either repairing itself or not critical.

use std::collections::{BTreeSet, VecDeque};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How often the pipeline calls [`HealthMonitor::tick`].
pub const TICK_MS: u64 = 10_000;

/// Tunable limits. One place, so they can be adjusted from real meetings without touching the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thresholds {
    /// No PCM from a source for this long counts as "stopped".
    pub no_data_ms: u64,
    /// The mic must be back within this long after it stopped, or it is lost.
    pub mic_recover_ms: u64,
    /// Window over which recogniser output is expected.
    pub stall_window_ms: u64,
    /// Audible audio needed inside the window before missing text counts as a stall.
    pub stall_min_audible_ms: u64,
    /// A second stall within this long after a restart means the recogniser will not recover.
    pub stall_repeat_ms: u64,
    /// Call audio that was never audible for this long from the start is reported.
    pub system_silent_ms: u64,
    /// Exact digital silence from the mic for this long is reported.
    pub mic_zero_ms: u64,
    /// An amber repair still open after this long is shown as a notice.
    pub quiet_repair_ms: u64,
    /// Restarts allowed for the snapshots and names helpers within `helper_window_ms`.
    pub helper_max_restarts: u32,
    /// Window of the helper restart budget.
    pub helper_window_ms: u64,
    /// A tick this late means the Mac slept.
    pub sleep_gap_ms: u64,
    /// Gaps shorter than this are not worth reporting.
    pub min_gap_ms: u64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            no_data_ms: 6_000,
            mic_recover_ms: 15_000,
            stall_window_ms: 45_000,
            stall_min_audible_ms: 20_000,
            stall_repeat_ms: 300_000,
            system_silent_ms: 120_000,
            mic_zero_ms: 60_000,
            quiet_repair_ms: 15_000,
            helper_max_restarts: 3,
            helper_window_ms: 600_000,
            sleep_gap_ms: 30_000,
            min_gap_ms: 1_000,
        }
    }
}

/// The state dot.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// All good, or informational.
    #[default]
    Green,
    /// Degraded: repairing itself, or not critical.
    Amber,
    /// Audio or transcript is being lost; the user has to act.
    Red,
}

/// An audio source.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AudioSource {
    /// The user's microphone.
    Mic,
    /// Call audio (the system audio tap).
    System,
}

impl AudioSource {
    fn idx(self) -> usize {
        match self {
            Self::Mic => 0,
            Self::System => 1,
        }
    }

    fn audio(self) -> HealthStream {
        match self {
            Self::Mic => HealthStream::Mic,
            Self::System => HealthStream::System,
        }
    }

    fn text(self) -> HealthStream {
        match self {
            Self::Mic => HealthStream::MicText,
            Self::System => HealthStream::SystemText,
        }
    }
}

/// What a gap or a restart refers to.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum HealthStream {
    /// Microphone audio.
    Mic,
    /// Call audio.
    System,
    /// Transcript of the microphone.
    MicText,
    /// Transcript of the call audio.
    SystemText,
    /// Screen-share snapshots.
    Snapshots,
    /// Speaker names read from the meeting app.
    Names,
    /// Everything (the Mac slept).
    All,
}

/// Why a gap happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GapCause {
    /// The helper was alive but delivered nothing.
    NoData,
    /// The helper process exited.
    HelperExited,
    /// A macOS permission was turned off.
    PermissionRevoked,
    /// The recogniser stopped producing text and could not be restarted.
    RecogniserUnavailable,
    /// The Mac was asleep.
    Slept,
    /// Paused because the disk is nearly full.
    DiskLow,
    /// Anything else; see the finding's detail.
    Other,
}

/// A stretch of the meeting that was not captured, as a meeting-offset range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Gap {
    /// What is missing.
    pub stream: HealthStream,
    /// Offset where capture stopped.
    pub from_ms: u64,
    /// Offset where capture came back, or the end of the meeting.
    pub to_ms: u64,
    /// Why.
    pub cause: GapCause,
    /// false: it never came back before the meeting ended.
    pub recovered: bool,
}

impl Gap {
    /// Length of the gap.
    pub fn len_ms(&self) -> u64 {
        self.to_ms.saturating_sub(self.from_ms)
    }

    /// The divider shown in the transcript and written to `transcript.md`:
    /// "2 min 10 s not captured (call audio restarted)".
    pub fn label(&self) -> String {
        let what = match (self.stream, self.cause) {
            (_, GapCause::Slept) => "Mac was asleep",
            (HealthStream::System, GapCause::PermissionRevoked) => "Screen Recording was off",
            (HealthStream::Mic, GapCause::PermissionRevoked) => "Microphone access was off",
            (HealthStream::System, _) if self.recovered => "call audio restarted",
            (HealthStream::System, _) => "call audio stopped",
            (HealthStream::Mic, _) if self.recovered => "microphone restarted",
            (HealthStream::Mic, _) => "microphone stopped",
            (HealthStream::MicText | HealthStream::SystemText, _) => "transcription stopped",
            (HealthStream::Snapshots, GapCause::DiskLow) => "snapshots paused, disk nearly full",
            (HealthStream::Snapshots, _) => "snapshots stopped",
            (HealthStream::Names, _) => "speaker names unavailable",
            (HealthStream::All, _) => "recording interrupted",
        };
        format!("{} not captured ({what})", fmt_duration(self.len_ms()))
    }
}

/// Everything the monitor, processing or recovery can report about one meeting.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FindingCode {
    /// Call audio stopped arriving; a restart is under way.
    CallAudioStopped,
    /// Call audio is off for the rest of the meeting.
    CallAudioLost,
    /// Call audio arrives but has never been audible.
    CallAudioSilent,
    /// The microphone stopped arriving; a restart is under way.
    MicStopped,
    /// The microphone is off for the rest of the meeting.
    MicLost,
    /// The microphone delivers exact digital silence.
    MicSilent,
    /// A recogniser stream went quiet while audio was audible; it was restarted.
    RecogniserStalled,
    /// Live transcription could not be recovered.
    RecogniserUnavailable,
    /// The snapshots helper exited; a restart is under way.
    SnapshotsDown,
    /// Snapshots are off for the rest of the meeting.
    SnapshotsOff,
    /// The names reader exited; a restart is under way.
    NamesDown,
    /// Speaker names are off for the rest of the meeting.
    NamesOff,
    /// Less than 2 GB free; snapshots paused.
    DiskLow,
    /// The disk filled up and recording stopped.
    DiskFull,
    /// A transcript or audio write failed.
    WriteFailed,
    /// The Mac slept during the recording.
    Slept,
    /// Speaker separation failed after the call.
    DiarizationFailed,
    /// Speaker separation was skipped (models missing, too little audio).
    DiarizationSkipped,
    /// No speech model was available.
    ModelMissing,
    /// Live transcription failed; the audio was transcribed after the call.
    TranscribedAfterCall,
    /// The app crashed mid-recording and the meeting was recovered at the next launch.
    RecoveredAfterCrash,
}

impl FindingCode {
    /// Whether a finding of this kind means something was lost or left undone (drives the verdict).
    fn is_loss(self) -> bool {
        use FindingCode as C;
        matches!(
            self,
            C::CallAudioLost
                | C::MicLost
                | C::RecogniserUnavailable
                | C::SnapshotsOff
                | C::NamesOff
                | C::DiskFull
                | C::WriteFailed
                | C::DiarizationFailed
                | C::ModelMissing
        )
    }

    /// Amber findings that are shown as a notice at once instead of waiting out `quiet_repair_ms`.
    fn notifies_at_once(self) -> bool {
        use FindingCode as C;
        matches!(
            self,
            C::RecogniserStalled | C::CallAudioSilent | C::MicSilent | C::SnapshotsOff
        )
    }

    /// Findings that never produce a notice on their own.
    fn is_silent(self) -> bool {
        use FindingCode as C;
        matches!(
            self,
            C::NamesDown
                | C::NamesOff
                | C::Slept
                | C::DiskLow
                | C::DiskFull
                | C::DiarizationFailed
                | C::DiarizationSkipped
                | C::ModelMissing
                | C::TranscribedAfterCall
                | C::RecoveredAfterCrash
        )
    }

    /// One line for the menu, the dot's tooltip and the report.
    pub fn line(self) -> &'static str {
        use FindingCode as C;
        match self {
            C::CallAudioStopped => "Restarting call audio",
            C::CallAudioLost => "Call audio could not be captured",
            C::CallAudioSilent => "No sound from the call yet",
            C::MicStopped => "Restarting the microphone",
            C::MicLost => "The microphone could not be captured",
            C::MicSilent => "Your microphone is sending silence",
            C::RecogniserStalled => "Transcription paused and was restarted",
            C::RecogniserUnavailable => {
                "Live transcription stopped; audio is kept and transcribed after the call"
            }
            C::SnapshotsDown => "Restarting snapshots",
            C::SnapshotsOff => "Snapshots are off for the rest of this meeting",
            C::NamesDown => "Restarting the speaker name reader",
            C::NamesOff => "Speaker names are unavailable",
            C::DiskLow => "Less than 2 GB free; snapshots are paused",
            C::DiskFull => "The disk is almost full, so recording stopped",
            C::WriteFailed => "Could not write to the meetings folder",
            C::Slept => "The Mac was asleep",
            C::DiarizationFailed => "Speakers could not be separated",
            C::DiarizationSkipped => "Speaker separation was skipped",
            C::ModelMissing => "No speech model was available",
            C::TranscribedAfterCall => "Transcribed after the call",
            C::RecoveredAfterCrash => "Recovered after the app quit unexpectedly",
        }
    }
}

/// One thing that went wrong (or was repaired) during a meeting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Finding {
    /// What.
    pub code: FindingCode,
    /// How bad it was at its worst.
    pub severity: Severity,
    /// Offset at which it was raised.
    pub at_ms: u64,
    /// Offset at which it cleared; `None` when it was still open at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_at_ms: Option<u64>,
    /// What the app did about it ("restarted_helper", "restarted_recogniser", "kept_audio").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Machine detail for the log reader ("exit code 6").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The overall outcome of a meeting's capture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Recorded before health checks existed.
    #[default]
    NotChecked,
    /// Everything expected was captured.
    Complete,
    /// Something was lost or skipped.
    Partial,
    /// No transcript and no snapshots.
    Nothing,
}

/// Milliseconds per audio source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PerSourceMs {
    /// Microphone.
    pub mic: u64,
    /// Call audio.
    pub system: u64,
}

/// How many times each part was restarted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Repairs {
    /// Call audio helper.
    pub audio_helper: u32,
    /// Microphone.
    pub mic: u32,
    /// Recogniser streams.
    pub recogniser: u32,
    /// Snapshots helper.
    pub snapshots: u32,
    /// Names reader.
    pub names: u32,
}

/// The `health` block of `meeting.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct HealthBlock {
    /// Outcome.
    pub verdict: Verdict,
    /// Audio delivered per source.
    pub captured_ms: PerSourceMs,
    /// Audio above the audible threshold per source.
    pub audible_ms: PerSourceMs,
    /// Stretches that were not captured.
    pub gaps: Vec<Gap>,
    /// What went wrong or was repaired, in order.
    pub findings: Vec<Finding>,
    /// Restart counts.
    pub repairs: Repairs,
}

/// Facts only the pipeline knows when a recording ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FinishFacts {
    /// Final transcript segments written.
    pub segments: u32,
    /// Snapshots kept.
    pub frames: u32,
}

impl HealthBlock {
    /// Adds a finding raised after the recording (processing, recovery) and re-derives the verdict.
    pub fn add_after_call(&mut self, code: FindingCode, at_ms: u64, detail: Option<String>) {
        let severity = if code.is_loss() {
            Severity::Amber
        } else {
            Severity::Green
        };
        self.findings.retain(|f| f.code != code);
        self.findings.push(Finding {
            code,
            severity,
            at_ms,
            cleared_at_ms: None,
            action: None,
            detail,
        });
        self.rederive_verdict();
    }

    /// Removes an after-call finding (a retry succeeded) and re-derives the verdict.
    pub fn clear_after_call(&mut self, code: FindingCode) {
        self.findings.retain(|f| f.code != code);
        self.rederive_verdict();
    }

    /// The audio of `source` was transcribed after the call: its transcript gaps are gone.
    pub fn transcribed_after_call(&mut self, source: AudioSource, at_ms: u64) {
        let stream = source.text();
        self.gaps.retain(|g| g.stream != stream);
        if !self
            .gaps
            .iter()
            .any(|g| matches!(g.stream, HealthStream::MicText | HealthStream::SystemText))
        {
            self.findings
                .retain(|f| f.code != FindingCode::RecogniserUnavailable);
        }
        self.add_after_call(FindingCode::TranscribedAfterCall, at_ms, None);
    }

    /// The report the meeting page shows.
    pub fn report(&self) -> crate::ipc::HealthReport {
        crate::ipc::HealthReport {
            verdict: self.verdict,
            summary: self.summary(),
            gaps: self
                .transcript_gaps()
                .map(|g| crate::ipc::HealthGap {
                    from_ms: g.from_ms,
                    to_ms: g.to_ms,
                    label: g.label(),
                })
                .collect(),
            findings: self
                .findings
                .iter()
                .map(|f| crate::ipc::HealthFinding {
                    severity: f.severity,
                    at_ms: f.at_ms,
                    text: f.code.line().to_owned(),
                    detail: f.detail.clone(),
                })
                .collect(),
        }
    }

    /// Gaps worth a divider in the transcript: lost audio or text (not snapshots or names), in order.
    pub fn transcript_gaps(&self) -> impl Iterator<Item = &Gap> {
        self.gaps.iter().filter(|g| {
            !matches!(g.stream, HealthStream::Snapshots | HealthStream::Names) && g.len_ms() > 0
        })
    }

    /// Live transcription was lost for good: the audio must survive processing so it can be transcribed later.
    pub fn needs_audio_kept(&self) -> bool {
        self.has(FindingCode::RecogniserUnavailable)
    }

    /// Closes the block of a recording that ended in a crash and was recovered at launch.
    pub fn finalise_recovered(&mut self, end_ms: u64, facts: FinishFacts) {
        self.findings
            .retain(|f| f.code != FindingCode::RecoveredAfterCrash);
        self.findings.push(Finding {
            code: FindingCode::RecoveredAfterCrash,
            severity: Severity::Amber,
            at_ms: end_ms,
            cleared_at_ms: None,
            action: None,
            detail: None,
        });
        self.verdict = if facts.segments == 0 && facts.frames == 0 {
            Verdict::Nothing
        } else {
            Verdict::Partial
        };
    }

    fn rederive_verdict(&mut self) {
        if matches!(self.verdict, Verdict::NotChecked | Verdict::Nothing) {
            return;
        }
        self.verdict = self.derive_verdict();
    }

    fn derive_verdict(&self) -> Verdict {
        let lost_gap = self
            .gaps
            .iter()
            .any(|g| !matches!(g.stream, HealthStream::Names) && g.len_ms() > 0);
        let lost_finding = self.findings.iter().any(|f| {
            f.code.is_loss()
                || f.code == FindingCode::Slept
                || (f.cleared_at_ms.is_none()
                    && matches!(
                        f.code,
                        FindingCode::CallAudioSilent | FindingCode::MicSilent
                    ))
        });
        if lost_gap || lost_finding {
            Verdict::Partial
        } else {
            Verdict::Complete
        }
    }

    fn gap_total(&self, streams: &[HealthStream]) -> u64 {
        self.gaps
            .iter()
            .filter(|g| streams.contains(&g.stream))
            .map(Gap::len_ms)
            .sum()
    }

    fn has(&self, code: FindingCode) -> bool {
        self.findings.iter().any(|f| f.code == code)
    }

    fn has_open(&self, code: FindingCode) -> bool {
        self.findings
            .iter()
            .any(|f| f.code == code && f.cleared_at_ms.is_none())
    }

    /// The banner line on the meeting page; `None` when the capture was complete or never checked.
    ///
    /// "Partial capture: 2 min 10 s of call audio missing, snapshots stopped."
    pub fn summary(&self) -> Option<String> {
        use FindingCode as C;
        let mut parts: Vec<String> = Vec::new();
        let slept = self.gap_total(&[HealthStream::All]);
        if slept > 0 {
            parts.push(format!("Mac asleep for {}", fmt_duration(slept)));
        }
        if slept == 0 && self.has(C::Slept) {
            parts.push("the Mac was asleep for part of the meeting".into());
        }
        let system = self.gap_total(&[HealthStream::System]);
        if system > 0 {
            parts.push(format!("{} of call audio missing", fmt_duration(system)));
        }
        let mic = self.gap_total(&[HealthStream::Mic]);
        if mic > 0 {
            parts.push(format!("{} of your microphone missing", fmt_duration(mic)));
        }
        let text = self.gap_total(&[HealthStream::MicText, HealthStream::SystemText]);
        if text > 0 {
            parts.push(format!("{} of transcript missing", fmt_duration(text)));
        }
        if self.has_open(C::CallAudioSilent) {
            parts.push("no sound came from the call".into());
        }
        if self.has_open(C::MicSilent) {
            parts.push("your microphone sent silence".into());
        }
        if self.has(C::ModelMissing) {
            parts.push("no speech model was available".into());
        }
        if self.has(C::DiskFull) {
            parts.push("the disk filled up".into());
        }
        if self.has(C::WriteFailed) {
            parts.push("some data could not be written".into());
        }
        if self.has(C::SnapshotsOff) {
            parts.push("snapshots stopped".into());
        }
        if self.has(C::NamesOff) {
            parts.push("speaker names unavailable".into());
        }
        if self.has(C::DiarizationFailed) {
            parts.push("speakers not separated".into());
        }
        if self.has(C::RecoveredAfterCrash) {
            parts.push("the app quit unexpectedly before the meeting ended".into());
        }
        match self.verdict {
            Verdict::NotChecked | Verdict::Complete => None,
            Verdict::Partial => Some(format!("Partial capture: {}.", parts.join(", "))),
            Verdict::Nothing if parts.is_empty() => {
                Some("Nothing was captured. No speech was heard during this meeting.".into())
            }
            Verdict::Nothing => {
                let mut reasons = parts.join(", ");
                if let Some(first) = reasons.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                Some(format!("Nothing was captured. {reasons}."))
            }
        }
    }
}

/// The text of a "recovered" notice: "Call audio is back. 40 s were not captured."
pub fn recovered_line(code: FindingCode, lost_ms: u64) -> String {
    use FindingCode as C;
    let what = match code {
        C::CallAudioStopped | C::CallAudioLost => "Call audio is back",
        C::CallAudioSilent => "Call audio can be heard now",
        C::MicStopped | C::MicLost | C::MicSilent => "Your microphone is back",
        C::RecogniserStalled | C::RecogniserUnavailable => "Transcription is running again",
        C::SnapshotsDown | C::SnapshotsOff => "Snapshots are back",
        C::WriteFailed => "Saving works again",
        _ => "Back to full recording",
    };
    if lost_ms >= 1_000 {
        format!("{what}. {} were not captured.", fmt_duration(lost_ms))
    } else {
        format!("{what}.")
    }
}

/// "40 s", "2 min 10 s", "1 h 5 min".
pub fn fmt_duration(ms: u64) -> String {
    let total = (ms + 500) / 1_000;
    let (h, m, s) = (total / 3_600, (total % 3_600) / 60, total % 60);
    match (h, m, s) {
        (0, 0, s) => format!("{s} s"),
        (0, m, 0) => format!("{m} min"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, 0, _) => format!("{h} h"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// How loud a PCM chunk was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmLevel {
    /// At or above the audible threshold.
    Audible,
    /// Below the threshold but not exact zeros (a quiet room).
    Quiet,
    /// Every sample is zero (muted device, wrong device).
    Zero,
}

/// Whether a notice announces a finding or its recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    /// The finding was raised (or got worse).
    Raised,
    /// A finding that was shown has cleared; `lost_ms` of that stream were not captured.
    Recovered {
        /// Length of the gap it left; 0 when nothing was lost.
        lost_ms: u64,
    },
}

/// What the pipeline must do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HealthAction {
    /// Reopen the recogniser stream of this source and replay the buffered audio.
    RestartRecogniser(AudioSource),
    /// Restart the helper behind this stream (mic, snapshots or names; the call-audio helper has its own
    /// watchdog).
    RestartHelper(HealthStream),
    /// Keep the audio of this meeting even when "keep audio" is off, and transcribe it after the call.
    KeepAudioForFallback,
    /// Show (or update) a notice. At most one `Raised` per code per meeting.
    Notify {
        /// What.
        code: FindingCode,
        /// How bad.
        severity: Severity,
        /// Raised or recovered.
        kind: NoticeKind,
    },
    /// The state dot changed.
    StateChanged(Severity),
}

#[derive(Debug, Default)]
struct SourceState {
    /// The stream is expected to deliver (permission granted, source configured).
    enabled: bool,
    /// The recogniser is expected to produce text for it.
    transcribing: bool,
    /// Off for the rest of the meeting.
    lost: bool,
    since_ms: u64,
    last_pcm_ms: Option<u64>,
    captured_ms: u64,
    audible_ms: u64,
    /// (offset, audible milliseconds) inside the stall window.
    audible_window: VecDeque<(u64, u64)>,
    last_text_ms: Option<u64>,
    /// Text is expected to be newer than this.
    text_baseline_ms: u64,
    stall_from_ms: Option<u64>,
    recogniser_restarts: Vec<u64>,
    unavailable: bool,
    last_nonzero_ms: u64,
}

/// Watches one recording. See the module documentation.
#[derive(Debug)]
pub struct HealthMonitor {
    t: Thresholds,
    src: [SourceState; 2],
    last_tick_ms: Option<u64>,
    open_gaps: Vec<Gap>,
    block: HealthBlock,
    notified: BTreeSet<FindingCode>,
    helper_restarts: Vec<(HealthStream, u64)>,
    keep_audio_sent: bool,
    state: Severity,
    out: Vec<HealthAction>,
}

/// Which streams this recording is expected to deliver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Expected {
    /// Microphone audio.
    pub mic: bool,
    /// Call audio.
    pub system: bool,
    /// Live transcription (a speech model is installed and the engine came up).
    pub transcription: bool,
}

impl HealthMonitor {
    /// A monitor for a recording that starts (or resumes) at meeting offset `start_ms`.
    pub fn new(expected: Expected, start_ms: u64) -> Self {
        Self::with_thresholds(expected, start_ms, Thresholds::default())
    }

    /// Same, with explicit limits.
    pub fn with_thresholds(expected: Expected, start_ms: u64, t: Thresholds) -> Self {
        let mk = |enabled: bool| SourceState {
            enabled,
            transcribing: expected.transcription,
            since_ms: start_ms,
            text_baseline_ms: start_ms,
            last_nonzero_ms: start_ms,
            ..SourceState::default()
        };
        Self {
            t,
            src: [mk(expected.mic), mk(expected.system)],
            last_tick_ms: None,
            open_gaps: Vec::new(),
            block: HealthBlock::default(),
            notified: BTreeSet::new(),
            helper_restarts: Vec::new(),
            keep_audio_sent: false,
            state: Severity::Green,
            out: Vec::new(),
        }
    }

    /// Continues from the block of a resumed meeting (earlier gaps and findings are kept).
    pub fn resume_from(mut self, earlier: HealthBlock) -> Self {
        self.block = earlier;
        for f in &mut self.block.findings {
            self.notified.insert(f.code);
        }
        self
    }

    /// The state dot right now.
    pub fn state(&self) -> Severity {
        self.state
    }

    /// The line for the menu and the dot's tooltip: the worst open finding, or `None` when all is well.
    pub fn headline(&self) -> Option<&'static str> {
        self.block
            .findings
            .iter()
            .filter(|f| f.cleared_at_ms.is_none() && f.severity > Severity::Green)
            .max_by_key(|f| (f.severity, f.at_ms))
            .map(|f| f.code.line())
    }

    /// The block as it stands (open gaps run to `now_ms`). Written with each `meeting.json` heartbeat, so a
    /// crash still leaves the gaps on disk.
    pub fn snapshot(&self, now_ms: u64) -> HealthBlock {
        let mut b = self.block.clone();
        for s in [AudioSource::Mic, AudioSource::System] {
            let st = &self.src[s.idx()];
            match s {
                AudioSource::Mic => {
                    b.captured_ms.mic = st.captured_ms;
                    b.audible_ms.mic = st.audible_ms;
                }
                AudioSource::System => {
                    b.captured_ms.system = st.captured_ms;
                    b.audible_ms.system = st.audible_ms;
                }
            }
        }
        for g in &self.open_gaps {
            let mut g = g.clone();
            g.to_ms = now_ms.max(g.from_ms);
            if g.len_ms() >= self.t.min_gap_ms {
                b.gaps.push(g);
            }
        }
        b.gaps.sort_by_key(|g| (g.from_ms, g.stream));
        b
    }

    /// Actions queued by the facts fed since the last call.
    pub fn drain(&mut self) -> Vec<HealthAction> {
        self.refresh_state();
        std::mem::take(&mut self.out)
    }

    // ───────────────────────── facts ─────────────────────────

    /// A source started delivering for the first time (or again after it was off): expect it from now on.
    pub fn expect(&mut self, source: AudioSource, now_ms: u64) {
        let st = &mut self.src[source.idx()];
        if !st.enabled {
            st.enabled = true;
            st.since_ms = now_ms;
            st.last_nonzero_ms = now_ms;
            st.text_baseline_ms = st.text_baseline_ms.max(now_ms);
        }
    }

    /// A recogniser stream for `source` is open (`true`) or transcription is not available for it (`false`).
    pub fn set_transcribing(&mut self, source: AudioSource, on: bool, now_ms: u64) {
        let st = &mut self.src[source.idx()];
        if on && !st.transcribing {
            st.text_baseline_ms = now_ms;
        }
        st.transcribing = on;
    }

    /// Whether a source is expected to deliver.
    pub fn expects(&self, source: AudioSource) -> bool {
        self.src[source.idx()].enabled
    }

    /// Records a finding the pipeline observed itself (no speech model, ...). Idempotent while it is open.
    pub fn note(
        &mut self,
        code: FindingCode,
        severity: Severity,
        now_ms: u64,
        detail: Option<&str>,
    ) {
        self.raise(code, severity, now_ms, None, detail);
    }

    /// The Mac slept for `dur_ms` and woke at `now_ms`. The capture clock stands still during sleep, so this is a
    /// finding with the duration, not an offset range.
    pub fn slept(&mut self, now_ms: u64, dur_ms: u64) {
        self.block.findings.push(Finding {
            code: FindingCode::Slept,
            severity: Severity::Green,
            at_ms: now_ms,
            cleared_at_ms: Some(now_ms),
            action: None,
            detail: Some(format!("asleep for {}", fmt_duration(dur_ms))),
        });
        self.last_tick_ms = Some(now_ms);
        self.restart_timers(now_ms);
    }

    /// A PCM chunk of `dur_ms` arrived from `source`.
    pub fn pcm(&mut self, source: AudioSource, now_ms: u64, dur_ms: u64, level: PcmLevel) {
        let window = self.t.stall_window_ms;
        let st = &mut self.src[source.idx()];
        st.last_pcm_ms = Some(now_ms);
        st.captured_ms += dur_ms;
        if level != PcmLevel::Zero {
            st.last_nonzero_ms = now_ms;
        }
        let first_audible = level == PcmLevel::Audible && st.audible_ms == 0;
        if level == PcmLevel::Audible {
            st.audible_ms += dur_ms;
            st.audible_window.push_back((now_ms, dur_ms));
        }
        while st
            .audible_window
            .front()
            .is_some_and(|(t, _)| now_ms.saturating_sub(*t) > window)
        {
            st.audible_window.pop_front();
        }
        if st.lost {
            return;
        }
        let (stopped, silent) = match source {
            AudioSource::Mic => (FindingCode::MicStopped, FindingCode::MicSilent),
            AudioSource::System => (FindingCode::CallAudioStopped, FindingCode::CallAudioSilent),
        };
        self.close_gap(source.audio(), now_ms);
        self.clear(stopped, now_ms);
        match source {
            AudioSource::Mic if level != PcmLevel::Zero => self.clear(silent, now_ms),
            AudioSource::System if first_audible || level == PcmLevel::Audible => {
                self.clear(silent, now_ms)
            }
            _ => {}
        }
    }

    /// The recogniser produced text (a partial or a final segment) for `source`.
    pub fn text(&mut self, source: AudioSource, now_ms: u64) {
        let st = &mut self.src[source.idx()];
        st.last_text_ms = Some(now_ms);
        st.text_baseline_ms = now_ms;
        st.stall_from_ms = None;
        let was_unavailable = std::mem::take(&mut st.unavailable);
        self.clear(FindingCode::RecogniserStalled, now_ms);
        if was_unavailable {
            self.close_gap(source.text(), now_ms);
            if !self.src.iter().any(|s| s.unavailable) {
                self.clear(FindingCode::RecogniserUnavailable, now_ms);
            }
        }
    }

    /// A helper process exited unexpectedly. Returns nothing; the restart (if any) is queued as an action.
    pub fn helper_exited(&mut self, stream: HealthStream, now_ms: u64, detail: &str) {
        match stream {
            HealthStream::Mic => {
                if self.src[0].lost {
                    return;
                }
                self.open_gap(
                    stream,
                    self.gap_start(AudioSource::Mic, now_ms),
                    GapCause::HelperExited,
                );
                let fresh = self.raise(
                    FindingCode::MicStopped,
                    Severity::Amber,
                    now_ms,
                    Some("restarted_helper"),
                    Some(detail),
                );
                if fresh {
                    self.block.repairs.mic += 1;
                    self.out.push(HealthAction::RestartHelper(stream));
                }
            }
            HealthStream::System => {
                self.stream_down(stream, now_ms, GapCause::HelperExited, detail);
            }
            HealthStream::Snapshots | HealthStream::Names => {
                let (down, off) = if stream == HealthStream::Snapshots {
                    (FindingCode::SnapshotsDown, FindingCode::SnapshotsOff)
                } else {
                    (FindingCode::NamesDown, FindingCode::NamesOff)
                };
                if self.block.has_open(off) {
                    return;
                }
                self.open_gap(stream, now_ms, GapCause::HelperExited);
                let window = self.t.helper_window_ms;
                self.helper_restarts
                    .retain(|(_, at)| now_ms.saturating_sub(*at) <= window);
                let used = self
                    .helper_restarts
                    .iter()
                    .filter(|(s, _)| *s == stream)
                    .count() as u32;
                if used >= self.t.helper_max_restarts {
                    self.clear(down, now_ms);
                    self.raise(off, Severity::Amber, now_ms, None, Some(detail));
                } else {
                    self.helper_restarts.push((stream, now_ms));
                    self.raise(
                        down,
                        Severity::Amber,
                        now_ms,
                        Some("restarted_helper"),
                        Some(detail),
                    );
                    if stream == HealthStream::Snapshots {
                        self.block.repairs.snapshots += 1;
                    } else {
                        self.block.repairs.names += 1;
                    }
                    self.out.push(HealthAction::RestartHelper(stream));
                }
            }
            HealthStream::MicText | HealthStream::SystemText | HealthStream::All => {}
        }
    }

    /// A stream stopped delivering and something else (the tap watchdog) is already restarting it.
    pub fn stream_down(
        &mut self,
        stream: HealthStream,
        now_ms: u64,
        cause: GapCause,
        detail: &str,
    ) {
        match stream {
            HealthStream::System => {
                if self.src[1].lost {
                    return;
                }
                self.open_gap(stream, self.gap_start(AudioSource::System, now_ms), cause);
                let fresh = self.raise(
                    FindingCode::CallAudioStopped,
                    Severity::Amber,
                    now_ms,
                    Some("restarted_helper"),
                    Some(detail),
                );
                if fresh {
                    self.block.repairs.audio_helper += 1;
                }
            }
            HealthStream::Mic => self.helper_exited(stream, now_ms, detail),
            HealthStream::Snapshots => {
                self.open_gap(stream, now_ms, cause);
            }
            HealthStream::Names => {
                self.open_gap(stream, now_ms, cause);
            }
            HealthStream::MicText | HealthStream::SystemText | HealthStream::All => {}
        }
    }

    /// A stream delivers again (snapshots and names; audio sources recover through `pcm`).
    pub fn stream_up(&mut self, stream: HealthStream, now_ms: u64) {
        self.close_gap(stream, now_ms);
        match stream {
            HealthStream::Snapshots => {
                self.clear(FindingCode::SnapshotsDown, now_ms);
                self.clear(FindingCode::SnapshotsOff, now_ms);
            }
            HealthStream::Names => {
                self.clear(FindingCode::NamesDown, now_ms);
                self.clear(FindingCode::NamesOff, now_ms);
            }
            HealthStream::Mic => {
                self.src[0].lost = false;
                self.src[0].last_pcm_ms = Some(now_ms);
                self.clear(FindingCode::MicLost, now_ms);
            }
            HealthStream::System => {
                self.src[1].lost = false;
                self.src[1].last_pcm_ms = Some(now_ms);
                self.clear(FindingCode::CallAudioLost, now_ms);
            }
            HealthStream::MicText | HealthStream::SystemText | HealthStream::All => {}
        }
    }

    /// A stream is off for the rest of the meeting (restart budget used up, permission revoked, disk low).
    pub fn stream_lost(
        &mut self,
        stream: HealthStream,
        now_ms: u64,
        cause: GapCause,
        detail: &str,
    ) {
        match stream {
            HealthStream::Mic | HealthStream::System => {
                let source = if stream == HealthStream::Mic {
                    AudioSource::Mic
                } else {
                    AudioSource::System
                };
                let from = self.gap_start(source, now_ms);
                self.src[source.idx()].lost = true;
                self.open_gap(stream, from, cause);
                // The cause of an already open gap is upgraded: "permission revoked" explains more than "no data".
                if let Some(g) = self.open_gaps.iter_mut().find(|g| g.stream == stream) {
                    g.cause = cause;
                }
                let (stopped, lost) = match source {
                    AudioSource::Mic => (FindingCode::MicStopped, FindingCode::MicLost),
                    AudioSource::System => {
                        (FindingCode::CallAudioStopped, FindingCode::CallAudioLost)
                    }
                };
                self.clear_quietly(stopped, now_ms);
                self.raise(lost, Severity::Red, now_ms, None, Some(detail));
            }
            HealthStream::Snapshots => {
                self.open_gap(stream, now_ms, cause);
                self.clear_quietly(FindingCode::SnapshotsDown, now_ms);
                if cause != GapCause::DiskLow {
                    self.raise(
                        FindingCode::SnapshotsOff,
                        Severity::Amber,
                        now_ms,
                        None,
                        Some(detail),
                    );
                }
            }
            HealthStream::Names => {
                self.open_gap(stream, now_ms, cause);
                self.clear_quietly(FindingCode::NamesDown, now_ms);
                self.raise(
                    FindingCode::NamesOff,
                    Severity::Amber,
                    now_ms,
                    None,
                    Some(detail),
                );
            }
            HealthStream::MicText | HealthStream::SystemText | HealthStream::All => {}
        }
    }

    /// The speech engine reported that it cannot be restarted.
    pub fn engine_unavailable(&mut self, now_ms: u64, reason: &str) {
        for source in [AudioSource::Mic, AudioSource::System] {
            if self.src[source.idx()].transcribing {
                self.mark_unavailable(source, now_ms, reason);
            }
        }
    }

    /// Disk state changed. `low`: snapshots are paused; `full`: recording is about to stop.
    pub fn disk(&mut self, now_ms: u64, low: bool, full: bool) {
        if full {
            self.raise(FindingCode::DiskFull, Severity::Red, now_ms, None, None);
        }
        if low {
            self.raise(FindingCode::DiskLow, Severity::Amber, now_ms, None, None);
            self.open_gap(HealthStream::Snapshots, now_ms, GapCause::DiskLow);
        } else if !full {
            self.clear(FindingCode::DiskLow, now_ms);
            if self
                .open_gaps
                .iter()
                .any(|g| g.stream == HealthStream::Snapshots && g.cause == GapCause::DiskLow)
            {
                self.close_gap(HealthStream::Snapshots, now_ms);
            }
        }
    }

    /// A transcript or audio write failed even after one retry.
    pub fn write_failed(&mut self, now_ms: u64, detail: &str) {
        self.raise(
            FindingCode::WriteFailed,
            Severity::Red,
            now_ms,
            None,
            Some(detail),
        );
    }

    // ───────────────────────── tick ─────────────────────────

    /// Evaluates the time-based rules. Call every [`TICK_MS`]; returns everything queued since the last drain.
    pub fn tick(&mut self, now_ms: u64) -> Vec<HealthAction> {
        if let Some(last) = self.last_tick_ms
            && now_ms.saturating_sub(last) > self.t.sleep_gap_ms
        {
            self.on_slept(last, now_ms);
        }
        self.last_tick_ms = Some(now_ms);
        for source in [AudioSource::Mic, AudioSource::System] {
            self.check_delivery(source, now_ms);
            self.check_silence(source, now_ms);
            self.check_stall(source, now_ms);
        }
        self.check_notices(now_ms);
        self.drain()
    }

    fn on_slept(&mut self, from_ms: u64, now_ms: u64) {
        self.block.gaps.push(Gap {
            stream: HealthStream::All,
            from_ms,
            to_ms: now_ms,
            cause: GapCause::Slept,
            recovered: true,
        });
        self.block.findings.push(Finding {
            code: FindingCode::Slept,
            severity: Severity::Green,
            at_ms: from_ms,
            cleared_at_ms: Some(now_ms),
            action: None,
            detail: None,
        });
        self.restart_timers(now_ms);
    }

    /// Nothing was expected while asleep: restart every timer from the wake.
    fn restart_timers(&mut self, now_ms: u64) {
        for st in &mut self.src {
            if st.last_pcm_ms.is_some() {
                st.last_pcm_ms = Some(now_ms);
            }
            st.since_ms = st
                .since_ms
                .max(now_ms.saturating_sub(self.t.system_silent_ms / 2));
            st.text_baseline_ms = now_ms;
            st.last_nonzero_ms = now_ms;
            st.audible_window.clear();
        }
    }

    fn check_delivery(&mut self, source: AudioSource, now_ms: u64) {
        let st = &self.src[source.idx()];
        if !st.enabled || st.lost {
            return;
        }
        let last = st.last_pcm_ms.unwrap_or(st.since_ms);
        let quiet_for = now_ms.saturating_sub(last);
        if quiet_for <= self.t.no_data_ms {
            return;
        }
        match source {
            AudioSource::System => {
                // The tap watchdog owns the restart; the monitor makes sure the gap is on record.
                self.stream_down(
                    HealthStream::System,
                    now_ms,
                    GapCause::NoData,
                    "no audio delivered",
                );
            }
            AudioSource::Mic => {
                self.helper_exited(HealthStream::Mic, now_ms, "no audio delivered");
                let open_for = self
                    .open_gaps
                    .iter()
                    .find(|g| g.stream == HealthStream::Mic)
                    .map_or(0, |g| now_ms.saturating_sub(g.from_ms));
                if open_for > self.t.mic_recover_ms {
                    self.stream_lost(
                        HealthStream::Mic,
                        now_ms,
                        GapCause::NoData,
                        "microphone did not come back",
                    );
                }
            }
        }
    }

    fn check_silence(&mut self, source: AudioSource, now_ms: u64) {
        let st = &self.src[source.idx()];
        if !st.enabled || st.lost || st.last_pcm_ms.is_none() {
            return;
        }
        match source {
            AudioSource::System => {
                if st.audible_ms == 0
                    && now_ms.saturating_sub(st.since_ms) >= self.t.system_silent_ms
                {
                    self.raise(
                        FindingCode::CallAudioSilent,
                        Severity::Amber,
                        now_ms,
                        None,
                        None,
                    );
                }
            }
            AudioSource::Mic => {
                if now_ms.saturating_sub(st.last_nonzero_ms) >= self.t.mic_zero_ms {
                    self.raise(FindingCode::MicSilent, Severity::Amber, now_ms, None, None);
                }
            }
        }
    }

    fn check_stall(&mut self, source: AudioSource, now_ms: u64) {
        let t = self.t;
        let st = &mut self.src[source.idx()];
        if !st.enabled || !st.transcribing || st.unavailable {
            return;
        }
        let audible: u64 = st
            .audible_window
            .iter()
            .filter(|(at, _)| now_ms.saturating_sub(*at) <= t.stall_window_ms)
            .map(|(_, d)| *d)
            .sum();
        if audible < t.stall_min_audible_ms
            || now_ms.saturating_sub(st.text_baseline_ms) < t.stall_window_ms
        {
            return;
        }
        st.stall_from_ms
            .get_or_insert(st.last_text_ms.unwrap_or(st.text_baseline_ms));
        let repeated = st
            .recogniser_restarts
            .iter()
            .any(|at| now_ms.saturating_sub(*at) <= t.stall_repeat_ms);
        if repeated {
            self.mark_unavailable(source, now_ms, "stalled again after a restart");
            return;
        }
        st.recogniser_restarts.push(now_ms);
        st.text_baseline_ms = now_ms;
        self.block.repairs.recogniser += 1;
        self.raise(
            FindingCode::RecogniserStalled,
            Severity::Amber,
            now_ms,
            Some("restarted_recogniser"),
            None,
        );
        self.out.push(HealthAction::RestartRecogniser(source));
    }

    fn mark_unavailable(&mut self, source: AudioSource, now_ms: u64, reason: &str) {
        let st = &mut self.src[source.idx()];
        if st.unavailable {
            return;
        }
        st.unavailable = true;
        let from = st
            .stall_from_ms
            .or(st.last_text_ms)
            .unwrap_or(st.text_baseline_ms)
            .min(now_ms);
        self.open_gap(source.text(), from, GapCause::RecogniserUnavailable);
        self.clear_quietly(FindingCode::RecogniserStalled, now_ms);
        self.raise(
            FindingCode::RecogniserUnavailable,
            Severity::Red,
            now_ms,
            Some("kept_audio"),
            Some(reason),
        );
        if !self.keep_audio_sent {
            self.keep_audio_sent = true;
            self.out.push(HealthAction::KeepAudioForFallback);
        }
    }

    fn check_notices(&mut self, now_ms: u64) {
        let quiet = self.t.quiet_repair_ms;
        let due: Vec<(FindingCode, Severity)> = self
            .block
            .findings
            .iter()
            .filter(|f| f.cleared_at_ms.is_none() && !self.notified.contains(&f.code))
            .filter(|f| !f.code.is_silent())
            .filter(|f| match f.severity {
                Severity::Red => true,
                Severity::Amber => {
                    f.code.notifies_at_once() || now_ms.saturating_sub(f.at_ms) >= quiet
                }
                Severity::Green => false,
            })
            .map(|f| (f.code, f.severity))
            .collect();
        for (code, severity) in due {
            self.notified.insert(code);
            self.out.push(HealthAction::Notify {
                code,
                severity,
                kind: NoticeKind::Raised,
            });
        }
    }

    // ───────────────────────── end of the recording ─────────────────────────

    /// Closes the books at meeting offset `end_ms` and returns the block for `meeting.json`.
    pub fn finish(mut self, end_ms: u64, facts: FinishFacts) -> HealthBlock {
        let mut block = self.snapshot(end_ms);
        self.open_gaps.clear();
        block.verdict = if facts.segments == 0 && facts.frames == 0 {
            Verdict::Nothing
        } else {
            block.derive_verdict()
        };
        block
    }

    // ───────────────────────── internals ─────────────────────────

    /// Where a gap of `source` starts: the last sample that did arrive.
    fn gap_start(&self, source: AudioSource, now_ms: u64) -> u64 {
        let st = &self.src[source.idx()];
        st.last_pcm_ms.unwrap_or(st.since_ms).min(now_ms)
    }

    fn open_gap(&mut self, stream: HealthStream, from_ms: u64, cause: GapCause) {
        if self.open_gaps.iter().any(|g| g.stream == stream) {
            return;
        }
        self.open_gaps.push(Gap {
            stream,
            from_ms,
            to_ms: from_ms,
            cause,
            recovered: false,
        });
    }

    /// Closes the open gap of `stream`; returns its length.
    fn close_gap(&mut self, stream: HealthStream, now_ms: u64) -> u64 {
        let Some(i) = self.open_gaps.iter().position(|g| g.stream == stream) else {
            return 0;
        };
        let mut g = self.open_gaps.remove(i);
        g.to_ms = now_ms.max(g.from_ms);
        g.recovered = true;
        let len = g.len_ms();
        if len >= self.t.min_gap_ms {
            self.block.gaps.push(g);
        }
        len
    }

    /// Raises a finding unless it is already open. Returns whether it is new. Red findings notify at once.
    fn raise(
        &mut self,
        code: FindingCode,
        severity: Severity,
        now_ms: u64,
        action: Option<&str>,
        detail: Option<&str>,
    ) -> bool {
        if self.block.has_open(code) {
            return false;
        }
        self.block.findings.push(Finding {
            code,
            severity,
            at_ms: now_ms,
            cleared_at_ms: None,
            action: action.map(str::to_owned),
            detail: detail.filter(|d| !d.is_empty()).map(str::to_owned),
        });
        let at_once = severity == Severity::Red || code.notifies_at_once();
        if at_once && !code.is_silent() && self.notified.insert(code) {
            self.out.push(HealthAction::Notify {
                code,
                severity,
                kind: NoticeKind::Raised,
            });
        }
        true
    }

    /// Clears an open finding; a finding that was shown gets one "recovered" notice.
    fn clear(&mut self, code: FindingCode, now_ms: u64) {
        if let Some(f) = self.clear_quietly(code, now_ms)
            && self.notified.contains(&code)
        {
            let lost_ms = self.lost_for(code, f.at_ms, now_ms);
            self.out.push(HealthAction::Notify {
                code,
                severity: Severity::Green,
                kind: NoticeKind::Recovered { lost_ms },
            });
        }
    }

    fn clear_quietly(&mut self, code: FindingCode, now_ms: u64) -> Option<Finding> {
        let f = self
            .block
            .findings
            .iter_mut()
            .find(|f| f.code == code && f.cleared_at_ms.is_none())?;
        f.cleared_at_ms = Some(now_ms);
        Some(f.clone())
    }

    /// Length of the gap a just-cleared finding left behind.
    fn lost_for(&self, code: FindingCode, at_ms: u64, now_ms: u64) -> u64 {
        use FindingCode as C;
        let stream = match code {
            C::CallAudioStopped | C::CallAudioLost => HealthStream::System,
            C::MicStopped | C::MicLost => HealthStream::Mic,
            C::SnapshotsDown | C::SnapshotsOff => HealthStream::Snapshots,
            _ => return 0,
        };
        self.block
            .gaps
            .iter()
            .rev()
            .find(|g| g.stream == stream && g.to_ms == now_ms && g.from_ms <= at_ms)
            .map_or(0, Gap::len_ms)
    }

    fn refresh_state(&mut self) {
        let state = self
            .block
            .findings
            .iter()
            .filter(|f| f.cleared_at_ms.is_none())
            .map(|f| f.severity)
            .max()
            .unwrap_or(Severity::Green);
        if state != self.state {
            self.state = state;
            self.out.push(HealthAction::StateChanged(state));
        }
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    const ALL: Expected = Expected {
        mic: true,
        system: true,
        transcription: true,
    };

    /// Feeds `secs` seconds of audio from both sources in 100 ms chunks, ticking every 10 s, and returns every
    /// action. `text` says whether the recogniser keeps producing text for each source.
    fn run(
        m: &mut HealthMonitor,
        from_ms: u64,
        secs: u64,
        mic: Option<PcmLevel>,
        system: Option<PcmLevel>,
        text: bool,
    ) -> Vec<HealthAction> {
        let mut out = Vec::new();
        let mut t = from_ms;
        while t < from_ms + secs * 1_000 {
            t += 100;
            if let Some(l) = mic {
                m.pcm(AudioSource::Mic, t, 100, l);
            }
            if let Some(l) = system {
                m.pcm(AudioSource::System, t, 100, l);
            }
            if text && t.is_multiple_of(2_000) {
                if mic == Some(PcmLevel::Audible) {
                    m.text(AudioSource::Mic, t);
                }
                if system == Some(PcmLevel::Audible) {
                    m.text(AudioSource::System, t);
                }
            }
            if t.is_multiple_of(TICK_MS) {
                out.extend(m.tick(t));
            } else {
                out.extend(m.drain());
            }
        }
        out
    }

    fn notices(actions: &[HealthAction]) -> Vec<(FindingCode, NoticeKind)> {
        actions
            .iter()
            .filter_map(|a| match a {
                HealthAction::Notify { code, kind, .. } => Some((*code, *kind)),
                _ => None,
            })
            .collect()
    }

    const FACTS: FinishFacts = FinishFacts {
        segments: 10,
        frames: 2,
    };

    #[test]
    fn a_healthy_meeting_is_complete_and_quiet() {
        let mut m = HealthMonitor::new(ALL, 0);
        let actions = run(
            &mut m,
            0,
            600,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        assert_eq!(actions, vec![]);
        assert_eq!(m.state(), Severity::Green);
        assert_eq!(m.headline(), None);
        let b = m.finish(600_000, FACTS);
        assert_eq!(b.verdict, Verdict::Complete);
        assert_eq!(b.gaps, vec![]);
        assert_eq!(b.findings, vec![]);
        assert_eq!(b.captured_ms.system, 600_000);
        assert_eq!(b.summary(), None);
    }

    #[test]
    fn a_quiet_call_is_not_a_problem() {
        // Nobody speaks for ten minutes: room noise on the mic, comfort noise on the call.
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            60,
            Some(PcmLevel::Quiet),
            Some(PcmLevel::Audible),
            true,
        );
        let actions = run(
            &mut m,
            60_000,
            600,
            Some(PcmLevel::Quiet),
            Some(PcmLevel::Quiet),
            false,
        );
        assert_eq!(actions, vec![]);
        assert_eq!(m.finish(660_000, FACTS).verdict, Verdict::Complete);
    }

    #[test]
    fn killed_audio_helper_recovers_and_the_gap_is_marked() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            60,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        m.helper_exited(HealthStream::System, 60_050, "exit code 6");
        assert_eq!(m.drain(), vec![HealthAction::StateChanged(Severity::Amber)]);
        assert_eq!(m.headline(), Some("Restarting call audio"));
        // 12 s without call audio, then it is back. Under 15 s: no notice at all.
        let during = run(&mut m, 60_000, 12, Some(PcmLevel::Audible), None, true);
        assert_eq!(notices(&during), vec![]);
        let after = run(
            &mut m,
            72_000,
            60,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        assert_eq!(after, vec![HealthAction::StateChanged(Severity::Green)]);
        let b = m.finish(132_000, FACTS);
        assert_eq!(
            b.gaps,
            vec![Gap {
                stream: HealthStream::System,
                from_ms: 60_000,
                to_ms: 72_100,
                cause: GapCause::HelperExited,
                recovered: true,
            }]
        );
        assert_eq!(b.repairs.audio_helper, 1);
        assert_eq!(b.verdict, Verdict::Partial);
        assert_eq!(
            b.summary().as_deref(),
            Some("Partial capture: 12 s of call audio missing.")
        );
        assert_eq!(
            b.gaps[0].label(),
            "12 s not captured (call audio restarted)"
        );
    }

    #[test]
    fn a_slow_repair_notifies_once_and_announces_the_recovery() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            30,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        m.stream_down(
            HealthStream::System,
            30_000,
            GapCause::HelperExited,
            "exited",
        );
        let during = run(&mut m, 30_000, 40, Some(PcmLevel::Audible), None, true);
        assert_eq!(
            notices(&during),
            vec![(FindingCode::CallAudioStopped, NoticeKind::Raised)]
        );
        let after = run(
            &mut m,
            70_000,
            10,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        assert_eq!(
            notices(&after),
            vec![(
                FindingCode::CallAudioStopped,
                NoticeKind::Recovered { lost_ms: 40_100 }
            )]
        );
        // The same cause later in the meeting does not notify again.
        m.stream_down(
            HealthStream::System,
            80_000,
            GapCause::HelperExited,
            "exited",
        );
        let again = run(&mut m, 80_000, 40, Some(PcmLevel::Audible), None, true);
        assert_eq!(notices(&again), vec![]);
    }

    #[test]
    fn call_audio_that_stops_without_an_exit_is_caught_by_the_tick() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            20,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        run(&mut m, 20_000, 20, Some(PcmLevel::Audible), None, true);
        assert_eq!(m.state(), Severity::Amber);
        m.stream_lost(
            HealthStream::System,
            40_000,
            GapCause::NoData,
            "restart budget used up",
        );
        let actions = m.drain();
        assert_eq!(
            notices(&actions),
            vec![(FindingCode::CallAudioLost, NoticeKind::Raised)]
        );
        assert_eq!(m.state(), Severity::Red);
        let b = m.finish(100_000, FACTS);
        assert_eq!(b.gaps.len(), 1);
        assert_eq!((b.gaps[0].from_ms, b.gaps[0].to_ms), (20_000, 100_000));
        assert!(!b.gaps[0].recovered);
        assert_eq!(
            b.summary().as_deref(),
            Some("Partial capture: 1 min 20 s of call audio missing.")
        );
    }

    #[test]
    fn stalled_recogniser_is_restarted_once_then_declared_unavailable() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            60,
            Some(PcmLevel::Quiet),
            Some(PcmLevel::Audible),
            true,
        );
        // Audio keeps flowing, text stops.
        let stalled = run(
            &mut m,
            60_000,
            60,
            Some(PcmLevel::Quiet),
            Some(PcmLevel::Audible),
            false,
        );
        assert_eq!(
            stalled
                .iter()
                .filter(|a| matches!(a, HealthAction::RestartRecogniser(AudioSource::System)))
                .count(),
            1
        );
        assert_eq!(
            notices(&stalled),
            vec![(FindingCode::RecogniserStalled, NoticeKind::Raised)]
        );
        assert_eq!(m.state(), Severity::Amber);
        // The restart did not help.
        let dead = run(
            &mut m,
            120_000,
            60,
            Some(PcmLevel::Quiet),
            Some(PcmLevel::Audible),
            false,
        );
        assert!(dead.contains(&HealthAction::KeepAudioForFallback));
        assert_eq!(
            notices(&dead),
            vec![(FindingCode::RecogniserUnavailable, NoticeKind::Raised)]
        );
        assert_eq!(m.state(), Severity::Red);
        let mut b = m.finish(180_000, FACTS);
        assert_eq!(b.verdict, Verdict::Partial);
        assert_eq!(b.gaps.len(), 1);
        assert_eq!(b.gaps[0].stream, HealthStream::SystemText);
        assert_eq!(b.gaps[0].from_ms, 60_000);
        assert_eq!(
            b.summary().as_deref(),
            Some("Partial capture: 2 min of transcript missing.")
        );
        // The after-call transcription fills the hole.
        b.transcribed_after_call(AudioSource::System, 180_000);
        assert_eq!(b.gaps, vec![]);
        assert_eq!(b.verdict, Verdict::Complete);
        assert!(b.has(FindingCode::TranscribedAfterCall));
    }

    #[test]
    fn a_restart_that_works_loses_nothing() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(&mut m, 0, 60, None, Some(PcmLevel::Audible), true);
        run(&mut m, 60_000, 50, None, Some(PcmLevel::Audible), false);
        let after = run(&mut m, 110_000, 400, None, Some(PcmLevel::Audible), true);
        assert_eq!(
            notices(&after),
            vec![(
                FindingCode::RecogniserStalled,
                NoticeKind::Recovered { lost_ms: 0 }
            )]
        );
        // The mic was expected and never delivered: that is a separate finding.
        let b = m.finish(510_000, FACTS);
        assert_eq!(b.repairs.recogniser, 1);
        assert!(b.gaps.iter().all(|g| g.stream == HealthStream::Mic));
    }

    #[test]
    fn silence_is_amber_never_red() {
        let mut m = HealthMonitor::new(ALL, 0);
        let actions = run(
            &mut m,
            0,
            180,
            Some(PcmLevel::Zero),
            Some(PcmLevel::Quiet),
            false,
        );
        assert_eq!(
            notices(&actions),
            vec![
                (FindingCode::MicSilent, NoticeKind::Raised),
                (FindingCode::CallAudioSilent, NoticeKind::Raised),
            ]
        );
        assert_eq!(m.state(), Severity::Amber);
        let b = m.finish(180_000, FinishFacts::default());
        assert_eq!(b.verdict, Verdict::Nothing);
        assert_eq!(
            b.summary().as_deref(),
            Some(
                "Nothing was captured. No sound came from the call, your microphone sent silence."
            )
        );
    }

    #[test]
    fn silence_clears_on_the_first_sound() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            130,
            Some(PcmLevel::Quiet),
            Some(PcmLevel::Quiet),
            false,
        );
        assert_eq!(m.headline(), Some("No sound from the call yet"));
        let actions = run(
            &mut m,
            130_000,
            10,
            Some(PcmLevel::Quiet),
            Some(PcmLevel::Audible),
            true,
        );
        assert_eq!(
            notices(&actions),
            vec![(
                FindingCode::CallAudioSilent,
                NoticeKind::Recovered { lost_ms: 0 }
            )]
        );
        assert_eq!(m.finish(140_000, FACTS).verdict, Verdict::Complete);
    }

    #[test]
    fn mic_is_restarted_once_then_lost() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            20,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        m.helper_exited(HealthStream::Mic, 20_000, "exit code 1");
        assert!(
            m.drain()
                .contains(&HealthAction::RestartHelper(HealthStream::Mic))
        );
        let actions = run(&mut m, 20_000, 30, None, Some(PcmLevel::Audible), true);
        assert!(!actions.contains(&HealthAction::RestartHelper(HealthStream::Mic)));
        assert_eq!(
            notices(&actions),
            vec![(FindingCode::MicLost, NoticeKind::Raised)]
        );
        assert_eq!(m.state(), Severity::Red);
    }

    #[test]
    fn revoked_permission_is_red_and_names_the_cause() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            20,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        m.stream_lost(
            HealthStream::System,
            20_000,
            GapCause::PermissionRevoked,
            "screen recording revoked",
        );
        assert_eq!(m.drain().len(), 2);
        // Granted again mid-meeting.
        m.stream_up(HealthStream::System, 50_000);
        run(
            &mut m,
            50_000,
            10,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        assert_eq!(m.state(), Severity::Green);
        let b = m.finish(60_000, FACTS);
        assert_eq!(b.gaps[0].cause, GapCause::PermissionRevoked);
        assert_eq!(
            b.gaps[0].label(),
            "30 s not captured (Screen Recording was off)"
        );
    }

    #[test]
    fn snapshots_helper_has_a_restart_budget() {
        let mut m = HealthMonitor::new(ALL, 0);
        let mut restarts = 0;
        for i in 0..4u64 {
            m.helper_exited(HealthStream::Snapshots, 10_000 + i * 20_000, "crashed");
            restarts += m
                .drain()
                .iter()
                .filter(|a| **a == HealthAction::RestartHelper(HealthStream::Snapshots))
                .count();
            if i < 3 {
                m.stream_up(HealthStream::Snapshots, 15_000 + i * 20_000);
            }
        }
        assert_eq!(restarts, 3);
        assert_eq!(
            m.headline(),
            Some("Snapshots are off for the rest of this meeting")
        );
        let b = m.finish(200_000, FACTS);
        assert_eq!(b.repairs.snapshots, 3);
        assert_eq!(b.verdict, Verdict::Partial);
        assert!(b.summary().unwrap().ends_with("snapshots stopped."));
    }

    #[test]
    fn names_trouble_never_notifies() {
        let mut m = HealthMonitor::new(ALL, 0);
        m.stream_lost(HealthStream::Names, 5_000, GapCause::Other, "ax errors");
        let actions = run(
            &mut m,
            0,
            60,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        assert_eq!(notices(&actions), vec![]);
        assert_eq!(m.state(), Severity::Amber);
    }

    #[test]
    fn sleep_is_recorded_and_does_not_trigger_other_rules() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            60,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        // Lid closed for ten minutes.
        let actions = run(
            &mut m,
            660_000,
            120,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        assert_eq!(notices(&actions), vec![]);
        let b = m.finish(780_000, FACTS);
        assert_eq!(b.gaps.len(), 1);
        assert_eq!(b.gaps[0].stream, HealthStream::All);
        assert_eq!(
            b.gaps[0].label(),
            "10 min 10 s not captured (Mac was asleep)"
        );
        assert_eq!(
            b.summary().as_deref(),
            Some("Partial capture: Mac asleep for 10 min 10 s.")
        );
    }

    #[test]
    fn disk_low_pauses_snapshots_quietly_and_disk_full_is_red() {
        let mut m = HealthMonitor::new(ALL, 0);
        m.disk(10_000, true, false);
        assert_eq!(m.drain(), vec![HealthAction::StateChanged(Severity::Amber)]);
        m.disk(40_000, false, false);
        assert_eq!(m.drain(), vec![HealthAction::StateChanged(Severity::Green)]);
        m.disk(50_000, true, true);
        assert_eq!(m.drain(), vec![HealthAction::StateChanged(Severity::Red)]);
        let b = m.finish(51_000, FACTS);
        assert_eq!(
            b.gaps[0].label(),
            "30 s not captured (snapshots paused, disk nearly full)"
        );
        assert!(b.summary().unwrap().contains("the disk filled up"));
    }

    #[test]
    fn a_meeting_without_transcription_does_not_report_stalls() {
        let mut m = HealthMonitor::new(
            Expected {
                mic: true,
                system: true,
                transcription: false,
            },
            0,
        );
        let actions = run(
            &mut m,
            0,
            300,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            false,
        );
        assert_eq!(actions, vec![]);
    }

    #[test]
    fn after_call_findings_change_the_verdict_and_can_be_retried() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            30,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        let mut b = m.finish(30_000, FACTS);
        b.add_after_call(
            FindingCode::DiarizationFailed,
            30_000,
            Some("exit 2".into()),
        );
        assert_eq!(b.verdict, Verdict::Partial);
        assert_eq!(
            b.summary().as_deref(),
            Some("Partial capture: speakers not separated.")
        );
        b.clear_after_call(FindingCode::DiarizationFailed);
        assert_eq!(b.verdict, Verdict::Complete);
        b.add_after_call(FindingCode::RecoveredAfterCrash, 30_000, None);
        assert_eq!(b.verdict, Verdict::Complete);
    }

    #[test]
    fn old_meetings_read_as_not_checked() {
        let b: HealthBlock = serde_json::from_str("{}").unwrap();
        assert_eq!(b.verdict, Verdict::NotChecked);
        assert_eq!(b.summary(), None);
        let json = serde_json::to_value(Gap {
            stream: HealthStream::System,
            from_ms: 1,
            to_ms: 2,
            cause: GapCause::HelperExited,
            recovered: true,
        })
        .unwrap();
        assert_eq!(json["stream"], "system");
        assert_eq!(json["cause"], "helper_exited");
    }

    #[test]
    fn snapshot_shows_open_gaps_for_the_heartbeat() {
        let mut m = HealthMonitor::new(ALL, 0);
        run(
            &mut m,
            0,
            10,
            Some(PcmLevel::Audible),
            Some(PcmLevel::Audible),
            true,
        );
        m.stream_down(
            HealthStream::System,
            10_000,
            GapCause::HelperExited,
            "exited",
        );
        let b = m.snapshot(25_000);
        assert_eq!((b.gaps[0].from_ms, b.gaps[0].to_ms), (10_000, 25_000));
        assert!(!b.gaps[0].recovered);
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(fmt_duration(400), "0 s");
        assert_eq!(fmt_duration(40_000), "40 s");
        assert_eq!(fmt_duration(120_000), "2 min");
        assert_eq!(fmt_duration(130_000), "2 min 10 s");
        assert_eq!(fmt_duration(3_600_000), "1 h");
        assert_eq!(fmt_duration(3_900_000), "1 h 5 min");
    }
}
