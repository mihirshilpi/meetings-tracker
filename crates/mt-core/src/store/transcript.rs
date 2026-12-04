//! `transcript.jsonl` (BACKEND-SPEC 1.1.9, 5.2).

use std::io::Write;

use camino::Utf8Path;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::atomic::{AppendLog, atomic_write, io_err, json_err, parse_jsonl_tolerant};
use super::layout::TRANSCRIPT_JSONL;
use crate::ids::{SegmentId, SpeakerKey};
use crate::ipc::{self, Source, SpeakerSource};
use crate::{Error, Result};

/// One line of transcript.jsonl. Superset of `ipc::Segment`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptLine {
    pub id: SegmentId,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub source: Source,
    pub speaker_key: SpeakerKey,
    /// Display name at write time (denormalised for humans/jq); may be stale, UI uses speaker_key.
    pub speaker: Option<String>,
    pub speaker_source: SpeakerSource,
    pub text: String,
    /// From tokens+timestamps; may be empty.
    pub words: Vec<Word>,
    /// "orukeet/online_ws"
    pub engine: String,
    /// This segment was emitted by the idle-timeout path.
    pub truncated: bool,
    /// The recogniser's wording, kept the first time `text` is changed (by the vocabulary pass or by hand).
    /// Absent while `text` is still what the recogniser produced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr_text: Option<String>,
}

/// One recognised token with meeting-relative timing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Word {
    pub t: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl TranscriptLine {
    /// The IPC view (drops speaker name, words, engine and truncation; keeps the recogniser's wording of an
    /// edited line).
    pub fn to_ipc(&self) -> ipc::Segment {
        ipc::Segment {
            asr_text: self.asr_text.clone(),
            ..ipc::Segment::new(
                self.id.clone(),
                self.offset_ms,
                self.duration_ms,
                self.source,
                self.speaker_key.clone(),
                self.text.clone(),
            )
        }
    }

    /// Replaces `text`, remembering the recogniser's wording the first time. Setting the text back to the
    /// recogniser's wording clears the memory. Word timings describe the old text, so they are dropped on a change.
    /// Returns whether anything changed.
    pub fn set_text(&mut self, text: &str) -> bool {
        if self.text == text {
            return false;
        }
        match &self.asr_text {
            Some(orig) if orig == text => self.asr_text = None,
            Some(_) => {}
            None => self.asr_text = Some(std::mem::take(&mut self.text)),
        }
        self.text = text.to_owned();
        self.words.clear();
        true
    }

    /// Restores the recogniser's wording. Returns whether there was anything to restore.
    pub fn revert_text(&mut self) -> bool {
        match self.asr_text.take() {
            Some(orig) => {
                self.text = orig;
                true
            }
            None => false,
        }
    }

    /// `text` differs from what the recogniser produced.
    pub fn is_edited(&self) -> bool {
        self.asr_text.is_some()
    }

    /// `offset_ms + duration_ms` (saturating: lines come from disk and from sidecars, and an overflow here would
    /// panic recovery or the live pipeline in a debug build and wrap to a tiny value in a release one).
    pub fn end_ms(&self) -> u64 {
        self.offset_ms.saturating_add(self.duration_ms)
    }
}

/// Append-only writer; one `serde_json::to_string` line + fsync per segment.
pub struct TranscriptWriter {
    log: AppendLog,
    count: u64,
}

impl TranscriptWriter {
    /// Appends to an existing file (resume/recovery).
    ///
    /// A torn final line left by a crash (no trailing newline) is cut off first, so the next record starts on its
    /// own line; `count` starts at the number of complete lines already in the file.
    pub fn open(meeting_dir: &Utf8Path) -> Result<Self> {
        let path = meeting_dir.join(TRANSCRIPT_JSONL);
        let existing = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(io_err(&path, e)),
        };
        let mut keep = existing
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |p| p + 1);
        if keep < existing.len() {
            let tail = &existing[keep..];
            let f = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .map_err(|e| io_err(&path, e))?;
            if serde_json::from_slice::<TranscriptLine>(tail.trim_ascii()).is_ok() {
                // A complete record that only lacks its newline: terminate it instead of dropping it.
                (&f).write_all(b"\n")
                    .and_then(|()| f.sync_all())
                    .map_err(|e| io_err(&path, e))?;
                keep = existing.len();
            } else {
                tracing::warn!(
                    %path,
                    dropped_bytes = tail.len(),
                    "transcript: truncating torn tail before appending"
                );
                f.set_len(keep as u64)
                    .and_then(|()| f.sync_all())
                    .map_err(|e| io_err(&path, e))?;
            }
        }
        let count = existing[..keep]
            .split(|b| *b == b'\n')
            .filter(|l| !l.trim_ascii().is_empty())
            .count() as u64;
        let log = AppendLog::open(&path)?;
        Ok(Self { log, count })
    }

    /// Appends one line and fsyncs. A line still carrying the unresolved speaker sentinel (`s?`) is refused with
    /// `Error::SpeakerNotFound`: that key must never reach disk (BACKEND-SPEC 1.3.1).
    pub fn append(&mut self, line: &TranscriptLine) -> Result<()> {
        if line.speaker_key.is_unresolved() {
            tracing::error!(segment = %line.id, "transcript: refusing to persist an unresolved speaker key");
            return Err(Error::SpeakerNotFound(line.speaker_key.clone()));
        }
        let json = serde_json::to_string(line).map_err(|e| json_err(self.log.path(), e))?;
        self.log.append_line(&json)?;
        self.count += 1;
        Ok(())
    }

    /// Number of complete lines in the file (existing plus appended).
    pub fn count(&self) -> u64 {
        self.count
    }
}

/// `(lines, torn_tail)`. A missing file is an empty transcript.
pub fn read_transcript(meeting_dir: &Utf8Path) -> Result<(Vec<TranscriptLine>, bool)> {
    let path = meeting_dir.join(TRANSCRIPT_JSONL);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(parse_jsonl_tolerant(&path, &bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), false)),
        Err(e) => Err(io_err(&path, e)),
    }
}

/// Sort key of a line: `(offset_ms, source)` with mic before system.
fn sort_key(l: &TranscriptLine) -> (u64, u8) {
    let source = match l.source {
        Source::Mic => 0,
        Source::System => 1,
    };
    (l.offset_ms, source)
}

/// Sorts lines in place by `(offset_ms, source)` (stable).
pub fn sort_lines(lines: &mut [TranscriptLine]) {
    lines.sort_by_key(sort_key);
}

/// Atomic rewrite used by diarization/rename. Sorted by (offset_ms, source).
pub fn rewrite_transcript(meeting_dir: &Utf8Path, lines: &[TranscriptLine]) -> Result<()> {
    let path = meeting_dir.join(TRANSCRIPT_JSONL);
    let mut sorted: Vec<&TranscriptLine> = lines.iter().collect();
    sorted.sort_by_key(|l| sort_key(l));
    let mut buf = Vec::with_capacity(lines.len() * 256);
    for l in sorted {
        if l.speaker_key.is_unresolved() {
            return Err(Error::SpeakerNotFound(l.speaker_key.clone()));
        }
        serde_json::to_writer(&mut buf, l).map_err(|e| json_err(&path, e))?;
        buf.push(b'\n');
    }
    atomic_write(&path, &buf)
}

/// Lines overlapping `[from_ms, to_ms)`; `None` bounds are open.
///
/// A line overlaps when it ends after `from_ms` (or, for a zero-length line, starts at or after it) and starts
/// before `to_ms`.
pub fn filter_range(
    lines: &[TranscriptLine],
    from_ms: Option<u64>,
    to_ms: Option<u64>,
) -> Vec<&TranscriptLine> {
    lines
        .iter()
        .filter(|l| {
            let after_from = from_ms.is_none_or(|f| l.end_ms() > f || l.offset_ms >= f);
            let before_to = to_ms.is_none_or(|t| l.offset_ms < t);
            after_from && before_to
        })
        .collect()
}

/// Next free sequence number per source (`(mic, system)`), continuing after the highest id in `lines`.
pub fn next_seqs(lines: &[TranscriptLine]) -> (u32, u32) {
    let next = |src: Source| {
        lines
            .iter()
            .filter(|l| l.id.source() == src)
            .map(|l| l.id.seq().saturating_add(1))
            .max()
            .unwrap_or(0)
    };
    (next(Source::Mic), next(Source::System))
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;

    fn dir() -> (tempfile::TempDir, Utf8PathBuf) {
        let d = tempfile::tempdir().expect("tempdir");
        let p = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, p)
    }

    #[test]
    fn end_ms_saturates_on_corrupt_offsets() {
        let mut l = line(Source::System, 0, 0, 500);
        l.offset_ms = u64::MAX - 10;
        assert_eq!(l.end_ms(), u64::MAX);
    }

    fn line(source: Source, seq: u32, offset: u64, dur: u64) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(source, seq),
            offset_ms: offset,
            duration_ms: dur,
            source,
            speaker_key: if source == Source::Mic {
                SpeakerKey::me()
            } else {
                SpeakerKey::numbered(1)
            },
            speaker: None,
            speaker_source: if source == Source::Mic {
                SpeakerSource::Mic
            } else {
                SpeakerSource::Ax
            },
            text: format!("line {seq}"),
            words: vec![Word {
                t: "line".into(),
                start_ms: offset,
                end_ms: offset + dur,
            }],
            engine: "orukeet/online_ws".into(),
            truncated: false,
            asr_text: None,
        }
    }

    #[test]
    fn serialises_as_spec_line() {
        let l = line(Source::System, 123, 1_234_500, 4_120);
        let v = serde_json::to_value(&l).expect("ser");
        assert_eq!(v["id"], "s-000123");
        assert_eq!(v["source"], "system");
        assert_eq!(v["speaker_source"], "ax");
        assert_eq!(v["words"][0]["t"], "line");
        assert!(l.to_ipc().is_final);
    }

    #[test]
    fn append_read_rewrite_order() {
        let (_d, dir) = dir();
        let mut w = TranscriptWriter::open(&dir).expect("open");
        let a = line(Source::System, 0, 5_000, 1_000);
        let b = line(Source::Mic, 0, 1_000, 1_000);
        let c = line(Source::Mic, 1, 5_000, 500);
        for l in [&a, &b, &c] {
            w.append(l).expect("append");
        }
        assert_eq!(w.count(), 3);
        let (read, torn) = read_transcript(&dir).expect("read");
        assert!(!torn);
        assert_eq!(read, vec![a.clone(), b.clone(), c.clone()]);

        rewrite_transcript(&dir, &read).expect("rewrite");
        let (sorted, _) = read_transcript(&dir).expect("read");
        assert_eq!(sorted, vec![b, c, a]);
        assert_eq!(next_seqs(&sorted), (2, 1));
    }

    #[test]
    fn writer_refuses_unresolved_key() {
        let (_d, dir) = dir();
        let mut w = TranscriptWriter::open(&dir).expect("open");
        let mut l = line(Source::System, 0, 0, 10);
        l.speaker_key = SpeakerKey::unresolved();
        assert!(w.append(&l).is_err());
        assert_eq!(w.count(), 0);
        assert!(rewrite_transcript(&dir, &[l]).is_err());
    }

    #[test]
    fn reopen_after_torn_tail_appends_cleanly() {
        let (_d, dir) = dir();
        let mut w = TranscriptWriter::open(&dir).expect("open");
        w.append(&line(Source::Mic, 0, 0, 10)).expect("append");
        drop(w);
        let path = dir.join(TRANSCRIPT_JSONL);
        let mut bytes = std::fs::read(&path).expect("read");
        bytes.extend_from_slice(b"{\"id\":\"m-000001\",\"offs");
        std::fs::write(&path, &bytes).expect("tear");
        let (lines, torn) = read_transcript(&dir).expect("read torn");
        assert_eq!(lines.len(), 1);
        assert!(torn);

        let mut w = TranscriptWriter::open(&dir).expect("reopen");
        assert_eq!(w.count(), 1);
        w.append(&line(Source::Mic, 1, 100, 10)).expect("append");
        let (lines, torn) = read_transcript(&dir).expect("read");
        assert_eq!(lines.len(), 2);
        assert!(!torn);
    }

    #[test]
    fn missing_file_is_empty() {
        let (_d, dir) = dir();
        assert_eq!(read_transcript(&dir).expect("read"), (vec![], false));
    }

    #[test]
    fn filter_range_overlap() {
        let lines = vec![
            line(Source::Mic, 0, 0, 1_000),
            line(Source::Mic, 1, 1_000, 1_000),
            line(Source::Mic, 2, 2_000, 0),
            line(Source::Mic, 3, 3_000, 1_000),
        ];
        let ids = |v: Vec<&TranscriptLine>| v.iter().map(|l| l.id.seq()).collect::<Vec<_>>();
        assert_eq!(ids(filter_range(&lines, None, None)), vec![0, 1, 2, 3]);
        assert_eq!(
            ids(filter_range(&lines, Some(1_000), Some(3_000))),
            vec![1, 2]
        );
        assert_eq!(ids(filter_range(&lines, Some(500), Some(1_000))), vec![0]);
        assert_eq!(ids(filter_range(&lines, Some(2_000), None)), vec![2, 3]);
        assert_eq!(ids(filter_range(&lines, None, Some(0))), Vec::<u32>::new());
    }
}
