//! Kept meeting audio: the compressed files, how long they stay, and the sweep that removes them.
//!
//! A meeting records to `audio/system.wav` and `audio/mic.wav`. When processing ends, each WAV is encoded to a small
//! `.m4a` beside it ([`compress_stream`]) and the WAV is deleted. [`AudioRetention`] says how long the `.m4a` files
//! stay; [`plan_sweep`] and [`purge_meeting_audio`] remove the ones that are too old. A pinned meeting is never
//! swept. Everything here is file handling and arithmetic; the encoder itself is behind [`AudioEncoder`], so the
//! order of the steps is tested without one.

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Duration, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::store::atomic::io_err;
use crate::store::layout::{AUDIO_DIR, MIC_WAV, SYSTEM_WAV, TMP_FILE_PREFIX};
use crate::store::meeting_json::MeetingJson;
use crate::{MeetingId, Result};

/// `audio/system.m4a`: everyone else, as the meeting app played it.
pub const SYSTEM_M4A: &str = "system.m4a";
/// `audio/mic.m4a`: the local microphone.
pub const MIC_M4A: &str = "mic.m4a";
/// Codec name written to `meeting.json`.
pub const CODEC_AAC: &str = "aac";
/// Target bitrate per stream, bits per second (about 11 MB per hour).
pub const BITRATE_BPS: u32 = 24_000;
/// An encoded file may differ from its WAV by this much (encoder priming and padding) and still pass.
pub const DURATION_TOLERANCE_MS: u64 = 250;
/// How often the app runs the retention sweep while it is open.
pub const SWEEP_INTERVAL_SECS: u64 = 6 * 60 * 60;

/// One side of the meeting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AudioStream {
    System,
    Mic,
}

impl AudioStream {
    /// Both streams, system first (the one speaker detection needs).
    pub const ALL: [AudioStream; 2] = [AudioStream::System, AudioStream::Mic];

    /// File name of the working WAV in `audio/`.
    pub fn wav_name(self) -> &'static str {
        match self {
            AudioStream::System => SYSTEM_WAV,
            AudioStream::Mic => MIC_WAV,
        }
    }

    /// File name of the kept file in `audio/`.
    pub fn m4a_name(self) -> &'static str {
        match self {
            AudioStream::System => SYSTEM_M4A,
            AudioStream::Mic => MIC_M4A,
        }
    }
}

/// The "Keep audio for" setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AudioRetention {
    /// Delete audio when processing finishes (the behaviour before this setting existed).
    Off,
    #[serde(rename = "7d")]
    Days7,
    #[default]
    #[serde(rename = "30d")]
    Days30,
    #[serde(rename = "90d")]
    Days90,
    Forever,
}

impl AudioRetention {
    /// Every choice in menu order.
    pub const ALL: [AudioRetention; 5] = [
        AudioRetention::Off,
        AudioRetention::Days7,
        AudioRetention::Days30,
        AudioRetention::Days90,
        AudioRetention::Forever,
    ];

    /// The value for a settings file written before `audio_retention` existed: someone who switched "Keep audio
    /// recordings" on keeps everything; everyone else gets the new default.
    pub fn from_legacy_keep_audio(keep_audio: Option<bool>) -> Self {
        match keep_audio {
            Some(true) => AudioRetention::Forever,
            Some(false) | None => AudioRetention::default(),
        }
    }

    /// Whether audio is kept at all once processing ends.
    pub fn keeps_audio(self) -> bool {
        self != AudioRetention::Off
    }

    /// Days the audio stays; `None` for `Forever`, `Some(0)` for `Off`.
    pub fn days(self) -> Option<u32> {
        match self {
            AudioRetention::Off => Some(0),
            AudioRetention::Days7 => Some(7),
            AudioRetention::Days30 => Some(30),
            AudioRetention::Days90 => Some(90),
            AudioRetention::Forever => None,
        }
    }

    /// Meetings that ended before this instant are past retention. `None` when nothing expires.
    pub fn cutoff(self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.days().map(|d| now - Duration::days(i64::from(d)))
    }
}

/// One kept file, as recorded in `meeting.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AudioFileInfo {
    pub stream: AudioStream,
    /// Name inside `audio/`.
    pub file: String,
    pub duration_ms: u64,
    pub bytes: u64,
}

/// The `audio` block of `meeting.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AudioBlock {
    /// The kept files; empty once purged.
    pub files: Vec<AudioFileInfo>,
    /// `"aac"` for files this module wrote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    /// Keep past the retention period.
    pub pinned: bool,
    /// When the audio was removed, by the sweep or by hand.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purged_at: Option<DateTime<Utc>>,
    /// Why it was removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purge_reason: Option<PurgeReason>,
}

/// Why a meeting's audio is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PurgeReason {
    /// Older than the retention setting.
    Retention,
    /// "Delete Audio" on the meeting.
    User,
}

impl AudioBlock {
    /// Longest kept stream, 0 when there is none.
    pub fn duration_ms(&self) -> u64 {
        self.files.iter().map(|f| f.duration_ms).max().unwrap_or(0)
    }

    /// The kept file of one stream.
    pub fn file(&self, stream: AudioStream) -> Option<&AudioFileInfo> {
        self.files.iter().find(|f| f.stream == stream)
    }

    /// Records a newly encoded file, replacing an earlier one for the same stream, and clears any purge mark.
    pub fn record(&mut self, info: AudioFileInfo) {
        self.files.retain(|f| f.stream != info.stream);
        self.files.push(info);
        self.files.sort_by_key(|f| match f.stream {
            AudioStream::System => 0,
            AudioStream::Mic => 1,
        });
        self.codec = Some(CODEC_AAC.to_owned());
        self.purged_at = None;
        self.purge_reason = None;
    }
}

/// Turns a 16 kHz mono WAV into the kept format. The app's implementation runs the macOS encoder; tests use a
/// stand-in.
pub trait AudioEncoder {
    /// Writes `dst` from `wav`. `dst` does not exist yet; a failed run may leave a partial file behind.
    fn encode(&self, wav: &Utf8Path, dst: &Utf8Path) -> std::io::Result<()>;

    /// Length of an encoded file in milliseconds, by decoding it; `None` when it cannot be read.
    fn duration_ms(&self, encoded: &Utf8Path) -> Option<u64>;
}

/// What [`compress_stream`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompressOutcome {
    /// Encoded, checked, in place; the WAV is gone.
    Compressed(AudioFileInfo),
    /// A finished file was already there (an earlier run crashed before deleting the WAV); the WAV is gone now.
    AlreadyCompressed(AudioFileInfo),
    /// Nothing to do: no WAV and no kept file for this stream.
    NoAudio,
    /// The encoder failed or its output did not check out. The WAV is untouched and the meeting still plays from it.
    Failed(String),
}

fn file_len(path: &Utf8Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn remove_if_present(path: &Utf8Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_err(path, e)),
    }
}

fn within_tolerance(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= DURATION_TOLERANCE_MS
}

/// Temporary name the encoder writes to; swept as a temp file if a crash leaves it behind. Keeps the `.m4a`
/// extension because the macOS encoder picks its container from it.
fn tmp_name(stream: AudioStream) -> String {
    format!("{TMP_FILE_PREFIX}{}", stream.m4a_name())
}

/// Compresses one stream of a processed meeting: encode to a temporary file, check that it decodes to the WAV's
/// length, rename it into place, and only then delete the WAV.
///
/// Safe to call again after a crash at any point: there is always either the WAV or a checked `.m4a`.
pub fn compress_stream(
    meeting_dir: &Utf8Path,
    stream: AudioStream,
    encoder: &dyn AudioEncoder,
) -> Result<CompressOutcome> {
    let audio = meeting_dir.join(AUDIO_DIR);
    let wav = audio.join(stream.wav_name());
    let m4a = audio.join(stream.m4a_name());
    let tmp = audio.join(tmp_name(stream));
    remove_if_present(&tmp)?;

    let wav_ms = crate::audio::wav_duration_ms(&wav);
    let info = |ms: u64| AudioFileInfo {
        stream,
        file: stream.m4a_name().to_owned(),
        duration_ms: ms,
        bytes: file_len(&m4a),
    };

    if m4a.is_file() {
        let kept_ms = encoder.duration_ms(&m4a);
        match (kept_ms, wav_ms) {
            // A checked file and no WAV: a finished earlier run.
            (Some(ms), None) => return Ok(CompressOutcome::AlreadyCompressed(info(ms))),
            // Both, and they agree: the earlier run stopped just before deleting the WAV.
            (Some(ms), Some(w)) if within_tolerance(ms, w) => {
                remove_if_present(&wav)?;
                return Ok(CompressOutcome::AlreadyCompressed(info(ms)));
            }
            // The kept file is unreadable or stale (the meeting was resumed and the WAV grew): encode again.
            (_, Some(_)) => remove_if_present(&m4a)?,
            (None, None) => {
                return Ok(CompressOutcome::Failed(format!(
                    "{} cannot be read and there is no WAV to encode again",
                    stream.m4a_name()
                )));
            }
        }
    }

    let Some(wav_ms) = wav_ms else {
        return Ok(CompressOutcome::NoAudio);
    };
    if wav_ms == 0 {
        remove_if_present(&wav)?;
        return Ok(CompressOutcome::NoAudio);
    }

    if let Err(e) = encoder.encode(&wav, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Ok(CompressOutcome::Failed(format!("encoder failed: {e}")));
    }
    match encoder.duration_ms(&tmp) {
        Some(ms) if within_tolerance(ms, wav_ms) => {
            std::fs::rename(&tmp, &m4a).map_err(|e| io_err(&m4a, e))?;
            // Make the rename durable before the only other copy goes.
            let _ = crate::store::atomic::fsync_dir(&audio);
            remove_if_present(&wav)?;
            Ok(CompressOutcome::Compressed(info(ms)))
        }
        got => {
            let _ = std::fs::remove_file(&tmp);
            Ok(CompressOutcome::Failed(match got {
                Some(ms) => format!("encoded file is {ms} ms but the recording is {wav_ms} ms"),
                None => "encoded file cannot be read back".to_owned(),
            }))
        }
    }
}

/// What the sweep needs to know about one meeting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SweepCandidate {
    pub id: MeetingId,
    /// `None` while the meeting is still recording.
    pub ended_at: Option<DateTime<Utc>>,
    pub pinned: bool,
    /// Recording, or processing not finished.
    pub busy: bool,
    /// Bytes under `audio/`; 0 when there is nothing to remove.
    pub audio_bytes: u64,
}

/// The meetings whose audio a sweep would remove, and how much that frees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepPlan {
    pub meetings: Vec<MeetingId>,
    pub bytes: u64,
}

impl SweepPlan {
    pub fn is_empty(&self) -> bool {
        self.meetings.is_empty()
    }
}

/// Picks the meetings past retention: ended before the cutoff, with audio, not pinned, not busy. `Forever` plans
/// nothing; `Off` takes every ended meeting. The app asks before the first sweep after the setting is shortened.
pub fn plan_sweep(
    candidates: &[SweepCandidate],
    retention: AudioRetention,
    now: DateTime<Utc>,
) -> SweepPlan {
    let mut plan = SweepPlan::default();
    let Some(cutoff) = retention.cutoff(now) else {
        return plan;
    };
    for c in candidates {
        let expired = c.ended_at.is_some_and(|t| t < cutoff);
        if expired && !c.pinned && !c.busy && c.audio_bytes > 0 {
            plan.meetings.push(c.id.clone());
            plan.bytes += c.audio_bytes;
        }
    }
    plan
}

/// Deletes every file in the meeting's `audio/` folder and marks `meeting.json`. The transcript, snapshots and the
/// meeting itself are untouched. Returns the bytes freed.
pub fn purge_meeting_audio(
    meeting_dir: &Utf8Path,
    reason: PurgeReason,
    now: DateTime<Utc>,
) -> Result<u64> {
    let audio = meeting_dir.join(AUDIO_DIR);
    let mut freed = 0u64;
    if let Ok(rd) = audio.read_dir_utf8() {
        for entry in rd.flatten() {
            let path: Utf8PathBuf = entry.path().to_owned();
            if entry.metadata().map(|m| m.is_file()).unwrap_or(false) {
                let len = file_len(&path);
                remove_if_present(&path)?;
                freed += len;
            }
        }
    }
    let mut meeting = MeetingJson::read(meeting_dir)?;
    let mut block = meeting.audio.take().unwrap_or_default();
    block.files.clear();
    block.purged_at = Some(now);
    block.purge_reason = Some(reason);
    meeting.audio = Some(block);
    meeting.write(meeting_dir)?;
    Ok(freed)
}

/// Sets or clears the pin and writes `meeting.json`.
pub fn set_audio_pinned(meeting_dir: &Utf8Path, pinned: bool) -> Result<MeetingJson> {
    let mut meeting = MeetingJson::read(meeting_dir)?;
    let mut block = meeting.audio.take().unwrap_or_default();
    block.pinned = pinned;
    meeting.audio = Some(block);
    meeting.write(meeting_dir)?;
    Ok(meeting)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::audio::WavWriter16k;
    use crate::ipc::{App, EngineKind};

    /// Stand-in encoder: the "encoded" file is the WAV's length in ms as text, optionally skewed or broken.
    #[derive(Default)]
    struct FakeEncoder {
        fail: bool,
        skew_ms: i64,
        unreadable: bool,
        runs: Cell<u32>,
    }

    impl AudioEncoder for FakeEncoder {
        fn encode(&self, wav: &Utf8Path, dst: &Utf8Path) -> std::io::Result<()> {
            self.runs.set(self.runs.get() + 1);
            if self.fail {
                std::fs::write(dst, b"partial")?;
                return Err(std::io::Error::other("boom"));
            }
            let ms = crate::audio::wav_duration_ms(wav).unwrap_or(0) as i64 + self.skew_ms;
            std::fs::write(dst, ms.to_string())
        }

        fn duration_ms(&self, encoded: &Utf8Path) -> Option<u64> {
            if self.unreadable {
                return None;
            }
            std::fs::read_to_string(encoded).ok()?.parse().ok()
        }
    }

    fn meeting_dir(tmp: &tempfile::TempDir) -> Utf8PathBuf {
        let dir = Utf8PathBuf::from_path_buf(tmp.path().join("m")).expect("utf8");
        std::fs::create_dir_all(dir.join(AUDIO_DIR)).expect("mkdir");
        let started = DateTime::from_timestamp(1_796_000_000, 0).expect("ts");
        MeetingJson::new(
            MeetingId::parse("m1").expect("id"),
            App::Teams,
            started,
            None,
            EngineKind::Orukeet,
        )
        .write(&dir)
        .expect("meeting.json");
        dir
    }

    fn write_wav(dir: &Utf8Path, stream: AudioStream, seconds: usize) {
        let mut w =
            WavWriter16k::create(&dir.join(AUDIO_DIR).join(stream.wav_name())).expect("wav");
        w.write(&vec![0i16; 16_000 * seconds]).expect("samples");
        w.finalize().expect("finalize");
    }

    fn names(dir: &Utf8Path) -> Vec<String> {
        let mut v: Vec<String> = dir
            .join(AUDIO_DIR)
            .read_dir_utf8()
            .expect("dir")
            .flatten()
            .map(|e| e.file_name().to_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn retention_serializes_as_the_settings_values() {
        let json: Vec<String> = AudioRetention::ALL
            .iter()
            .map(|r| serde_json::to_string(r).expect("ser"))
            .collect();
        assert_eq!(
            json,
            [
                r#""off""#,
                r#""7d""#,
                r#""30d""#,
                r#""90d""#,
                r#""forever""#
            ]
        );
        assert_eq!(AudioRetention::default(), AudioRetention::Days30);
    }

    #[test]
    fn legacy_keep_audio_maps_to_forever_or_the_default() {
        assert_eq!(
            AudioRetention::from_legacy_keep_audio(Some(true)),
            AudioRetention::Forever
        );
        assert_eq!(
            AudioRetention::from_legacy_keep_audio(Some(false)),
            AudioRetention::Days30
        );
        assert_eq!(
            AudioRetention::from_legacy_keep_audio(None),
            AudioRetention::Days30
        );
    }

    #[test]
    fn compress_encodes_checks_renames_then_deletes_the_wav() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = meeting_dir(&tmp);
        write_wav(&dir, AudioStream::System, 3);
        let enc = FakeEncoder::default();
        let out = compress_stream(&dir, AudioStream::System, &enc).expect("ok");
        let CompressOutcome::Compressed(info) = out else {
            panic!("expected Compressed, got {out:?}")
        };
        assert_eq!(info.duration_ms, 3000);
        assert_eq!(info.file, SYSTEM_M4A);
        assert!(info.bytes > 0);
        assert_eq!(names(&dir), [SYSTEM_M4A]);
    }

    #[test]
    fn a_failed_or_wrong_length_encode_keeps_the_wav() {
        for enc in [
            FakeEncoder {
                fail: true,
                ..Default::default()
            },
            FakeEncoder {
                skew_ms: -900,
                ..Default::default()
            },
            FakeEncoder {
                unreadable: true,
                ..Default::default()
            },
        ] {
            let tmp = tempfile::tempdir().expect("tmp");
            let dir = meeting_dir(&tmp);
            write_wav(&dir, AudioStream::Mic, 2);
            let out = compress_stream(&dir, AudioStream::Mic, &enc).expect("ok");
            assert!(matches!(out, CompressOutcome::Failed(_)), "{out:?}");
            assert_eq!(
                names(&dir),
                [MIC_WAV],
                "the WAV stays and no partial file is left"
            );
        }
    }

    #[test]
    fn small_length_differences_pass() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = meeting_dir(&tmp);
        write_wav(&dir, AudioStream::Mic, 2);
        let enc = FakeEncoder {
            skew_ms: 120,
            ..Default::default()
        };
        let out = compress_stream(&dir, AudioStream::Mic, &enc).expect("ok");
        assert!(matches!(out, CompressOutcome::Compressed(_)), "{out:?}");
    }

    #[test]
    fn rerun_after_a_crash_before_the_wav_was_deleted_does_not_encode_again() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = meeting_dir(&tmp);
        write_wav(&dir, AudioStream::System, 4);
        std::fs::write(dir.join(AUDIO_DIR).join(SYSTEM_M4A), "4000").expect("kept");
        std::fs::write(
            dir.join(AUDIO_DIR).join(tmp_name(AudioStream::System)),
            "junk",
        )
        .expect("tmp");
        let enc = FakeEncoder::default();
        let out = compress_stream(&dir, AudioStream::System, &enc).expect("ok");
        assert!(
            matches!(out, CompressOutcome::AlreadyCompressed(_)),
            "{out:?}"
        );
        assert_eq!(enc.runs.get(), 0);
        assert_eq!(names(&dir), [SYSTEM_M4A]);
    }

    #[test]
    fn a_stale_kept_file_is_replaced_when_the_wav_grew() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = meeting_dir(&tmp);
        write_wav(&dir, AudioStream::System, 10);
        std::fs::write(dir.join(AUDIO_DIR).join(SYSTEM_M4A), "4000").expect("kept");
        let enc = FakeEncoder::default();
        let out = compress_stream(&dir, AudioStream::System, &enc).expect("ok");
        let CompressOutcome::Compressed(info) = out else {
            panic!("expected Compressed, got {out:?}")
        };
        assert_eq!(info.duration_ms, 10_000);
        assert_eq!(names(&dir), [SYSTEM_M4A]);
    }

    #[test]
    fn no_wav_and_an_empty_wav_are_no_audio() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = meeting_dir(&tmp);
        let enc = FakeEncoder::default();
        assert_eq!(
            compress_stream(&dir, AudioStream::Mic, &enc).expect("ok"),
            CompressOutcome::NoAudio
        );
        write_wav(&dir, AudioStream::Mic, 0);
        assert_eq!(
            compress_stream(&dir, AudioStream::Mic, &enc).expect("ok"),
            CompressOutcome::NoAudio
        );
        assert!(names(&dir).is_empty());
        // A finished file with no WAV is reported as it is.
        std::fs::write(dir.join(AUDIO_DIR).join(MIC_M4A), "1500").expect("kept");
        let out = compress_stream(&dir, AudioStream::Mic, &enc).expect("ok");
        assert!(matches!(out, CompressOutcome::AlreadyCompressed(i) if i.duration_ms == 1500));
    }

    fn candidate(id: &str, ended_days_ago: Option<i64>, now: DateTime<Utc>) -> SweepCandidate {
        SweepCandidate {
            id: MeetingId::parse(id).expect("id"),
            ended_at: ended_days_ago.map(|d| now - Duration::days(d) - Duration::minutes(1)),
            pinned: false,
            busy: false,
            audio_bytes: 1000,
        }
    }

    #[test]
    fn sweep_takes_only_expired_unpinned_idle_meetings_with_audio() {
        let now = DateTime::from_timestamp(1_796_000_000, 0).expect("ts");
        let old = candidate("old", Some(31), now);
        let recent = candidate("recent", Some(29), now);
        let pinned = SweepCandidate {
            pinned: true,
            ..candidate("pinned", Some(400), now)
        };
        let busy = SweepCandidate {
            busy: true,
            ..candidate("busy", Some(40), now)
        };
        let live = candidate("live", None, now);
        let empty = SweepCandidate {
            audio_bytes: 0,
            ..candidate("empty", Some(60), now)
        };
        let all = [old, recent, pinned, busy, live, empty];

        let plan = plan_sweep(&all, AudioRetention::Days30, now);
        assert_eq!(plan.meetings, [MeetingId::parse("old").expect("id")]);
        assert_eq!(plan.bytes, 1000);

        assert_eq!(
            plan_sweep(&all, AudioRetention::Days7, now).meetings.len(),
            2
        );
        assert!(plan_sweep(&all, AudioRetention::Days90, now).is_empty());
        assert!(plan_sweep(&all, AudioRetention::Forever, now).is_empty());
        // Off removes everything that has ended and is neither pinned nor busy.
        assert_eq!(plan_sweep(&all, AudioRetention::Off, now).meetings.len(), 2);
    }

    #[test]
    fn purge_removes_audio_only_and_marks_the_meeting() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = meeting_dir(&tmp);
        std::fs::write(dir.join(AUDIO_DIR).join(SYSTEM_M4A), vec![0u8; 700]).expect("w");
        std::fs::write(dir.join(AUDIO_DIR).join(MIC_M4A), vec![0u8; 300]).expect("w");
        std::fs::write(dir.join("transcript.jsonl"), "{}\n").expect("w");
        let mut m = MeetingJson::read(&dir).expect("read");
        let mut block = AudioBlock::default();
        block.record(AudioFileInfo {
            stream: AudioStream::Mic,
            file: MIC_M4A.into(),
            duration_ms: 5,
            bytes: 300,
        });
        block.record(AudioFileInfo {
            stream: AudioStream::System,
            file: SYSTEM_M4A.into(),
            duration_ms: 9,
            bytes: 700,
        });
        assert_eq!(
            block.files[0].stream,
            AudioStream::System,
            "system is listed first"
        );
        assert_eq!(block.duration_ms(), 9);
        m.audio = Some(block);
        m.write(&dir).expect("write");

        let now = DateTime::from_timestamp(1_796_000_000, 0).expect("ts");
        let freed = purge_meeting_audio(&dir, PurgeReason::Retention, now).expect("purge");
        assert_eq!(freed, 1000);
        assert!(names(&dir).is_empty());
        assert!(dir.join("transcript.jsonl").is_file());
        let after = MeetingJson::read(&dir).expect("read").audio.expect("block");
        assert!(after.files.is_empty());
        assert_eq!(after.purged_at, Some(now));
        assert_eq!(after.purge_reason, Some(PurgeReason::Retention));
        assert_eq!(after.codec.as_deref(), Some(CODEC_AAC));
    }

    #[test]
    fn pin_round_trips_and_old_meeting_json_has_no_block() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = meeting_dir(&tmp);
        let raw = std::fs::read_to_string(dir.join("meeting.json")).expect("read");
        assert!(
            !raw.contains("\"audio\""),
            "no block is written until there is something to say"
        );
        assert!(
            set_audio_pinned(&dir, true)
                .expect("pin")
                .audio
                .expect("block")
                .pinned
        );
        assert!(
            !set_audio_pinned(&dir, false)
                .expect("unpin")
                .audio
                .expect("block")
                .pinned
        );
    }
}
