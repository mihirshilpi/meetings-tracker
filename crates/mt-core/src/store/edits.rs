//! `transcript.edits.jsonl`: the append-only log of what the user (and the vocabulary pass) changed in a transcript.
//!
//! `transcript.jsonl` stays the one effective transcript every reader uses; each change is applied to it *and*
//! recorded here. The log has two jobs: it keeps a history of hand-made corrections (the speakers work reads the
//! speaker assignments from it), and it lets a re-processed meeting get the same corrections again
//! ([`replay`]). A deleted range is recorded by id and time only, never by its words.

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::atomic::{AppendLog, io_err, json_err, parse_jsonl_tolerant};
use super::layout::TRANSCRIPT_EDITS_JSONL;
use super::speakers::SpeakerTable;
use super::transcript::TranscriptLine;
use crate::Result;
use crate::ids::SegmentId;
use crate::ipc::{Source, SpeakerSource};

/// Who made a text change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditBy {
    /// Typed by the user.
    User,
    /// Made by the vocabulary correction pass.
    Vocabulary,
}

/// Where a segment sat when it was edited. Ids survive re-diarization; the time range finds the line again after
/// a re-transcription that renumbers segments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SegmentRef {
    pub id: SegmentId,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub source: Source,
}

impl SegmentRef {
    /// The reference for `line` as it stands now.
    pub fn of(line: &TranscriptLine) -> Self {
        Self {
            id: line.id.clone(),
            offset_ms: line.offset_ms,
            duration_ms: line.duration_ms,
            source: line.source,
        }
    }

    fn end_ms(&self) -> u64 {
        self.offset_ms.saturating_add(self.duration_ms)
    }

    /// Milliseconds of overlap with `line`.
    fn overlap_ms(&self, line: &TranscriptLine) -> u64 {
        let start = self.offset_ms.max(line.offset_ms);
        let end = self.end_ms().min(line.end_ms());
        end.saturating_sub(start)
    }

    /// Index of the line this reference points at: the same id when that line still overlaps the recorded range
    /// (or either is zero-length and they start together), else the same-source line that covers at least half of
    /// the recorded range.
    pub fn find(&self, lines: &[TranscriptLine]) -> Option<usize> {
        if let Some(i) = lines.iter().position(|l| l.id == self.id) {
            let l = &lines[i];
            if self.overlap_ms(l) > 0 || l.offset_ms == self.offset_ms {
                return Some(i);
            }
        }
        let need = self.duration_ms.div_ceil(2).max(1);
        lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.source == self.source)
            .map(|(i, l)| (i, self.overlap_ms(l)))
            .filter(|(_, o)| *o >= need)
            .max_by_key(|(_, o)| *o)
            .map(|(i, _)| i)
    }
}

/// One change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    /// The text of one line was replaced.
    SetText {
        segment: SegmentRef,
        text: String,
        by: EditBy,
    },
    /// One line went back to the recogniser's wording.
    RevertText { segment: SegmentRef },
    /// These lines were given to the speaker called `name`. `whole_speaker` says the user renamed or merged a
    /// whole speaker rather than picking lines.
    SetSpeaker {
        segments: Vec<SegmentRef>,
        name: String,
        #[serde(default)]
        whole_speaker: bool,
    },
    /// These lines were removed. Their words are not recorded.
    Delete { segments: Vec<SegmentRef> },
}

/// One line of `transcript.edits.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EditRecord {
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub op: EditOp,
}

impl EditRecord {
    /// `op`, stamped now.
    pub fn now(op: EditOp) -> Self {
        Self { at: Utc::now(), op }
    }
}

/// Appends `records` to the meeting's edit log (one fsync per record; the log is small).
pub fn append_edits(meeting_dir: &Utf8Path, records: &[EditRecord]) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let path = meeting_dir.join(TRANSCRIPT_EDITS_JSONL);
    let mut log = AppendLog::open(&path)?;
    for r in records {
        let json = serde_json::to_string(r).map_err(|e| json_err(&path, e))?;
        log.append_line(&json)?;
    }
    Ok(())
}

/// Every record in the meeting's edit log, oldest first. A missing file is an empty log; a torn last line is
/// dropped.
pub fn read_edits(meeting_dir: &Utf8Path) -> Result<Vec<EditRecord>> {
    let path = meeting_dir.join(TRANSCRIPT_EDITS_JSONL);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(parse_jsonl_tolerant(&path, &bytes).0),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(io_err(&path, e)),
    }
}

/// What [`replay`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayStats {
    /// Lines whose text was set or reverted.
    pub texts: usize,
    /// Lines moved to another speaker.
    pub speakers: usize,
    /// Lines removed.
    pub deleted: usize,
    /// Segment references that matched no line any more.
    pub unmatched: usize,
}

impl ReplayStats {
    /// Something in `lines` or `speakers` changed.
    pub fn changed(&self) -> bool {
        self.texts + self.speakers + self.deleted > 0
    }
}

/// Which kinds of record [`replay`] applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayOptions {
    /// Text set by hand (and reverts).
    pub user_text: bool,
    /// Text set by the vocabulary pass. Off after a re-transcription: the pass runs again on the new text.
    pub vocabulary_text: bool,
    /// Speaker assignments.
    pub speakers: bool,
    /// Deletions.
    pub deletes: bool,
}

impl ReplayOptions {
    /// After re-diarization: the text on disk is still the edited text, only speaker keys were recomputed.
    pub const AFTER_DIARIZATION: Self = Self {
        user_text: false,
        vocabulary_text: false,
        speakers: true,
        deletes: true,
    };
    /// After re-transcription: everything the user did, on fresh recogniser output.
    pub const AFTER_TRANSCRIPTION: Self = Self {
        user_text: true,
        vocabulary_text: false,
        speakers: true,
        deletes: true,
    };
}

/// Applies `records`, oldest first, to a freshly processed transcript. A hand-made speaker assignment always wins
/// over what processing decided. Speaker records left without lines are dropped (except "me"), and the
/// denormalised `speaker` names are refreshed.
pub fn replay(
    lines: &mut Vec<TranscriptLine>,
    speakers: &mut SpeakerTable,
    records: &[EditRecord],
    opts: ReplayOptions,
) -> Result<ReplayStats> {
    let mut stats = ReplayStats::default();
    let mut vacated = Vec::new();
    for r in records {
        match &r.op {
            EditOp::SetText { segment, text, by } => {
                let wanted = match by {
                    EditBy::User => opts.user_text,
                    EditBy::Vocabulary => opts.vocabulary_text,
                };
                if !wanted {
                    continue;
                }
                match segment.find(lines) {
                    Some(i) => stats.texts += usize::from(lines[i].set_text(text)),
                    None => stats.unmatched += 1,
                }
            }
            EditOp::RevertText { segment } => {
                if !opts.user_text {
                    continue;
                }
                match segment.find(lines) {
                    Some(i) => stats.texts += usize::from(lines[i].revert_text()),
                    None => stats.unmatched += 1,
                }
            }
            EditOp::SetSpeaker { segments, name, .. } => {
                if !opts.speakers {
                    continue;
                }
                let target = speakers.key_for_user_name(name)?;
                for s in segments {
                    let Some(i) = s.find(lines) else {
                        stats.unmatched += 1;
                        continue;
                    };
                    let l = &mut lines[i];
                    if l.speaker_key != target {
                        vacated.push(std::mem::replace(&mut l.speaker_key, target.clone()));
                        stats.speakers += 1;
                    }
                    l.speaker_source = SpeakerSource::User;
                }
            }
            EditOp::Delete { segments } => {
                if !opts.deletes {
                    continue;
                }
                for s in segments {
                    match s.find(lines) {
                        Some(i) => {
                            vacated.push(lines.remove(i).speaker_key);
                            stats.deleted += 1;
                        }
                        None => stats.unmatched += 1,
                    }
                }
            }
        }
    }
    let line_stats = super::speakers::SpeakerStats::from_lines(lines);
    for k in vacated {
        speakers.remove_unused(&k, &line_stats);
    }
    for l in lines.iter_mut() {
        l.speaker = Some(speakers.display_name(&l.speaker_key));
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::SpeakerKey;

    fn line(seq: u32, offset: u64, key: &SpeakerKey, text: &str) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(Source::System, seq),
            offset_ms: offset,
            duration_ms: 2_000,
            source: Source::System,
            speaker_key: key.clone(),
            speaker: None,
            speaker_source: SpeakerSource::Diarization,
            text: text.to_owned(),
            words: Vec::new(),
            engine: "test".to_owned(),
            truncated: false,
            asr_text: None,
        }
    }

    fn fixture() -> (Vec<TranscriptLine>, SpeakerTable) {
        let mut speakers = SpeakerTable::new();
        let a = speakers.key_for_cluster("0");
        let b = speakers.key_for_cluster("1");
        let lines = vec![
            line(0, 0, &a, "hello risk span"),
            line(1, 3_000, &b, "the secret number"),
            line(2, 6_000, &a, "goodbye"),
        ];
        (lines, speakers)
    }

    #[test]
    fn log_round_trips_and_tolerates_a_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = Utf8Path::from_path(tmp.path()).unwrap();
        assert!(read_edits(dir).unwrap().is_empty());
        let (lines, _) = fixture();
        let recs = vec![
            EditRecord::now(EditOp::SetText {
                segment: SegmentRef::of(&lines[0]),
                text: "hello RiskSpan".into(),
                by: EditBy::User,
            }),
            EditRecord::now(EditOp::Delete {
                segments: vec![SegmentRef::of(&lines[1])],
            }),
        ];
        append_edits(dir, &recs).unwrap();
        append_edits(dir, &[]).unwrap();
        assert_eq!(read_edits(dir).unwrap(), recs);
        let raw = std::fs::read_to_string(dir.join(TRANSCRIPT_EDITS_JSONL)).unwrap();
        assert!(raw.contains(r#""op":"delete""#));
        assert!(!raw.contains("secret"), "a deletion must not log the words");
    }

    #[test]
    fn replay_reapplies_text_speakers_and_deletes() {
        let (orig, _) = fixture();
        let recs = vec![
            EditRecord::now(EditOp::SetText {
                segment: SegmentRef::of(&orig[0]),
                text: "hello RiskSpan".into(),
                by: EditBy::User,
            }),
            EditRecord::now(EditOp::SetText {
                segment: SegmentRef::of(&orig[2]),
                text: "good bye".into(),
                by: EditBy::Vocabulary,
            }),
            EditRecord::now(EditOp::SetSpeaker {
                segments: vec![SegmentRef::of(&orig[0]), SegmentRef::of(&orig[2])],
                name: "Priya".into(),
                whole_speaker: true,
            }),
            EditRecord::now(EditOp::Delete {
                segments: vec![SegmentRef::of(&orig[1])],
            }),
        ];
        let (mut lines, mut speakers) = fixture();
        let stats = replay(
            &mut lines,
            &mut speakers,
            &recs,
            ReplayOptions::AFTER_TRANSCRIPTION,
        )
        .unwrap();
        assert_eq!(
            stats,
            ReplayStats {
                texts: 1,
                speakers: 2,
                deleted: 1,
                unmatched: 0
            }
        );
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "hello RiskSpan");
        assert_eq!(lines[0].asr_text.as_deref(), Some("hello risk span"));
        assert_eq!(
            lines[1].text, "goodbye",
            "vocabulary edits are not replayed"
        );
        assert!(lines.iter().all(|l| l.speaker.as_deref() == Some("Priya")));
        assert!(
            lines
                .iter()
                .all(|l| l.speaker_source == SpeakerSource::User)
        );
        // Both diarization clusters lost all their lines: only "me" and Priya remain.
        assert_eq!(speakers.records().len(), 2);
    }

    #[test]
    fn replay_after_diarization_leaves_text_alone() {
        let (orig, _) = fixture();
        let recs = vec![EditRecord::now(EditOp::SetText {
            segment: SegmentRef::of(&orig[0]),
            text: "changed".into(),
            by: EditBy::User,
        })];
        let (mut lines, mut speakers) = fixture();
        let stats = replay(
            &mut lines,
            &mut speakers,
            &recs,
            ReplayOptions::AFTER_DIARIZATION,
        )
        .unwrap();
        assert!(!stats.changed());
        assert_eq!(lines[0].text, "hello risk span");
    }

    #[test]
    fn references_fall_back_to_time_overlap_when_ids_change() {
        let (orig, _) = fixture();
        let target = SegmentRef::of(&orig[1]); // 3 000..5 000
        let (mut lines, _) = fixture();
        // A re-transcription renumbered everything and shifted boundaries a little.
        for (i, l) in lines.iter_mut().enumerate() {
            l.id = SegmentId::new(Source::System, 10 + i as u32);
            l.offset_ms += 300;
        }
        assert_eq!(target.find(&lines), Some(1));
        // The old id now belongs to a line elsewhere in the meeting: it must not match.
        lines[2].id = orig[1].id.clone();
        assert_eq!(target.find(&lines), Some(1));
        // Nothing covers half of the range any more.
        lines.remove(1);
        assert_eq!(target.find(&lines), None);
    }

    #[test]
    fn revert_and_set_text_memory() {
        let (mut lines, _) = fixture();
        let l = &mut lines[0];
        assert!(!l.set_text("hello risk span"));
        assert!(l.set_text("one"));
        assert!(l.set_text("two"));
        assert_eq!(l.asr_text.as_deref(), Some("hello risk span"));
        assert!(l.set_text("hello risk span"));
        assert!(!l.is_edited(), "typing the original back clears the memory");
        assert!(l.set_text("three"));
        assert!(l.revert_text());
        assert_eq!(l.text, "hello risk span");
        assert!(!l.revert_text());
    }
}
